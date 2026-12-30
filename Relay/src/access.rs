//! 접근 규칙. 토큰이 없으므로 주소로 막는다.
//!
//! - 서버는 루프백이나 Tailscale 주소에만 묶는다(`check_bind`).
//! - 연결한 상대도 루프백이나 Tailscale 주소여야 한다(`allowed_address`).
//! - 브라우저가 보낸 요청(Origin, Sec-Fetch-Site가 `none`이 아닌 것, 엉뚱한 Host, JSON이 아닌 본문)은
//!   받지 않는다(`browser_refusal`). DNS 재결합 공격도 Host 검사로 막는다.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use axum::http::{HeaderMap, HeaderName, header};

const SEC_FETCH_SITE: HeaderName = HeaderName::from_static("sec-fetch-site");
/// Tailscale IPv6 전용 프리픽스 `fd7a:115c:a1e0::/48`의 앞 세 조각.
const TAILSCALE_V6: [u16; 3] = [0xfd7a, 0x115c, 0xa1e0];

/// 루프백이나 Tailscale 주소인가. `::ffff:100.64.0.1` 같은 IPv4가 씌워진 주소는 IPv4로 본다.
pub fn allowed_address(ip: IpAddr) -> bool {
    let ip = match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        v4 => v4,
    };
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || tailscale_v4(v4),
        IpAddr::V6(v6) => {
            let s = v6.segments();
            v6.is_loopback() || [s[0], s[1], s[2]] == TAILSCALE_V6
        }
    }
}

/// Tailscale IPv4 대역 `100.64.0.0/10`.
fn tailscale_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 100 && (o[1] & 0xc0) == 64
}

/// 서버를 묶을 주소를 확인한다. 루프백이나 Tailscale 주소가 아니면 켜지 않는다.
pub fn check_bind(address: SocketAddr) -> Result<(), String> {
    if allowed_address(address.ip()) {
        Ok(())
    } else {
        Err(format!(
            "AIRIS_RELAY_BIND는 루프백(127.0.0.1, ::1)이나 Tailscale 주소(100.64.0.0/10, fd7a:115c:a1e0::/48)만 쓸 수 있습니다. 받은 값: {address}"
        ))
    }
}

/// Host 헤더가 묶은 주소와 같은가. 포트가 80이면 주소만 적은 것도 같다고 본다.
pub fn host_matches(host: &str, bind: SocketAddr) -> bool {
    let bare = match bind.ip() {
        IpAddr::V4(ip) => ip.to_string(),
        IpAddr::V6(ip) => format!("[{ip}]"),
    };
    host == bind.to_string() || (bind.port() == 80 && host == bare)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Origin 헤더가 있다(브라우저의 교차 출처 요청).
    Origin,
    /// Sec-Fetch-Site가 `none`이 아니다.
    FetchSite,
    /// Host가 묶은 주소와 다르다.
    Host,
    /// 본문이 있는데 `application/json`이 아니다.
    Media,
    /// 파일 올리기 주소의 본문이 `application/octet-stream`이 아니다.
    Octet,
}

/// 본문이 있는 요청인가. 빈 본문(Content-Length 0)의 POST는 본문이 없는 것으로 본다.
fn has_body(headers: &HeaderMap) -> bool {
    headers.contains_key(header::TRANSFER_ENCODING)
        || headers.get_all(header::CONTENT_LENGTH).iter().any(|v| v.as_bytes() != b"0")
}

/// Content-Type이 하나뿐이고 그 종류(매개변수 앞부분)가 `media`인가.
fn is_media(headers: &HeaderMap, media: &str) -> bool {
    let mut values = headers.get_all(header::CONTENT_TYPE).iter();
    match (values.next(), values.next()) {
        (Some(value), None) => value
            .to_str()
            .ok()
            .and_then(|v| v.split(';').next())
            .is_some_and(|found| found.trim().eq_ignore_ascii_case(media)),
        _ => false,
    }
}

/// 브라우저에서 왔거나 주소가 맞지 않는 요청이면 이유를 준다. 아니면 `None`.
/// 사용자가 휴대폰 브라우저에 주소를 직접 쓴 요청은 Origin도 없고 Sec-Fetch-Site가 `none`이라 통과한다.
/// `binary`는 파일 올리기 주소다. 그 주소의 본문은 JSON이 아니라 `application/octet-stream`이다.
pub fn browser_refusal(headers: &HeaderMap, bind: SocketAddr, binary: bool) -> Option<Refusal> {
    if headers.contains_key(header::ORIGIN) {
        return Some(Refusal::Origin);
    }
    if headers.get_all(SEC_FETCH_SITE).iter().any(|v| v.as_bytes() != b"none") {
        return Some(Refusal::FetchSite);
    }
    let mut hosts = headers.get_all(header::HOST).iter();
    let host_ok = match (hosts.next(), hosts.next()) {
        (Some(host), None) => host.to_str().is_ok_and(|h| host_matches(h, bind)),
        _ => false,
    };
    if !host_ok {
        return Some(Refusal::Host);
    }
    if has_body(headers) {
        if binary && !is_media(headers, "application/octet-stream") {
            return Some(Refusal::Octet);
        }
        if !binary && !is_media(headers, "application/json") {
            return Some(Refusal::Media);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bind_accepts_only_loopback_and_tailscale() {
        for ok in [
            "127.0.0.1:8788",
            "127.1.2.3:8788",
            "[::1]:8788",
            "100.64.0.1:8788",
            "100.127.255.255:8788",
            "[fd7a:115c:a1e0::1]:8788",
            "[fd7a:115c:a1e0:ffff::1]:8788",
            "[::ffff:100.64.0.1]:8788",
        ] {
            let address: SocketAddr = ok.parse().unwrap();
            assert!(check_bind(address).is_ok(), "{ok}");
        }
        for bad in [
            "0.0.0.0:8788",
            "[::]:8788",
            "192.168.0.10:8788",
            "10.0.0.1:8788",
            "100.128.0.1:8788",
            "100.63.255.255:8788",
            "8.8.8.8:8788",
            "[fd7a:115c:a1e1::1]:8788",
            "[2001:db8::1]:8788",
            "[::ffff:0.0.0.0]:8788",
        ] {
            let address: SocketAddr = bad.parse().unwrap();
            let message = check_bind(address).unwrap_err();
            assert!(message.contains("AIRIS_RELAY_BIND"), "{bad}: {message}");
        }
    }

    #[test]
    fn peers_must_be_loopback_or_tailscale() {
        let peer = |s: &str| s.parse::<IpAddr>().unwrap();
        for ok in [
            "127.0.0.1",
            "127.0.0.53",
            "::1",
            "100.64.0.1",
            "100.100.100.100",
            "100.127.255.254",
            "fd7a:115c:a1e0::5",
            "::ffff:127.0.0.1",
            "::ffff:100.64.0.7",
        ] {
            assert!(allowed_address(peer(ok)), "{ok}");
        }
        for bad in [
            "0.0.0.0",
            "::",
            "10.0.0.2",
            "192.168.1.5",
            "100.63.0.1",
            "100.128.0.1",
            "8.8.8.8",
            "fe80::1",
            "2001:db8::1",
            "fd7a:115c:a1e1::1",
            "::ffff:10.0.0.2",
            "::ffff:8.8.8.8",
        ] {
            assert!(!allowed_address(peer(bad)), "{bad}");
        }
    }

    #[test]
    fn host_must_be_the_bound_address() {
        let v4: SocketAddr = "100.64.0.1:8788".parse().unwrap();
        assert!(host_matches("100.64.0.1:8788", v4));
        assert!(!host_matches("100.64.0.1", v4));
        assert!(!host_matches("100.64.0.1:80", v4));
        assert!(!host_matches("evil.example:8788", v4));
        assert!(!host_matches("100.64.0.2:8788", v4));
        let v6: SocketAddr = "[fd7a:115c:a1e0::1]:8788".parse().unwrap();
        assert!(host_matches("[fd7a:115c:a1e0::1]:8788", v6));
        assert!(!host_matches("fd7a:115c:a1e0::1:8788", v6));
        let port80: SocketAddr = "127.0.0.1:80".parse().unwrap();
        assert!(host_matches("127.0.0.1", port80));
        assert!(host_matches("127.0.0.1:80", port80));
        let port80_v6: SocketAddr = "[::1]:80".parse().unwrap();
        assert!(host_matches("[::1]", port80_v6));
    }
}
