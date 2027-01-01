//! Access rules. There is no token, so it is guarded by address.
//!
//! - The server binds only to loopback or Tailscale addresses (`check_bind`).
//! - The connecting peer must also be a loopback or Tailscale address (`allowed_address`).
//! - Requests sent by a browser (an Origin, a Sec-Fetch-Site other than `none`, a wrong Host, or a non-JSON body)
//!   are not accepted (`browser_refusal`). DNS rebinding attacks are also blocked by the Host check.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use axum::http::{HeaderMap, HeaderName, header};

const SEC_FETCH_SITE: HeaderName = HeaderName::from_static("sec-fetch-site");
/// The first three segments of the Tailscale IPv6-only prefix `fd7a:115c:a1e0::/48`.
const TAILSCALE_V6: [u16; 3] = [0xfd7a, 0x115c, 0xa1e0];

/// Is it a loopback or Tailscale address? An address with IPv4 embedded, such as `::ffff:100.64.0.1`, is treated as IPv4.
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

/// The Tailscale IPv4 range `100.64.0.0/10`.
fn tailscale_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 100 && (o[1] & 0xc0) == 64
}

/// Checks the address to bind the server to. Does not start unless it is a loopback or Tailscale address.
pub fn check_bind(address: SocketAddr) -> Result<(), String> {
    if allowed_address(address.ip()) {
        Ok(())
    } else {
        Err(format!(
            "AIRIS_RELAY_BIND는 루프백(127.0.0.1, ::1)이나 Tailscale 주소(100.64.0.0/10, fd7a:115c:a1e0::/48)만 쓸 수 있습니다. 받은 값: {address}"
        ))
    }
}

/// Is the Host header the same as the bound address? If the port is 80, an address written without a port also counts as the same.
pub fn host_matches(host: &str, bind: SocketAddr) -> bool {
    let bare = match bind.ip() {
        IpAddr::V4(ip) => ip.to_string(),
        IpAddr::V6(ip) => format!("[{ip}]"),
    };
    host == bind.to_string() || (bind.port() == 80 && host == bare)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// An Origin header is present (a cross-origin request from a browser).
    Origin,
    /// Sec-Fetch-Site is not `none`.
    FetchSite,
    /// Host differs from the bound address.
    Host,
    /// There is a body, but it is not `application/json`.
    Media,
    /// The body of the file-upload address is not `application/octet-stream`.
    Octet,
}

/// Is this a request with a body? A POST with an empty body (Content-Length 0) is treated as having no body.
fn has_body(headers: &HeaderMap) -> bool {
    headers.contains_key(header::TRANSFER_ENCODING)
        || headers.get_all(header::CONTENT_LENGTH).iter().any(|v| v.as_bytes() != b"0")
}

/// Is there exactly one Content-Type and is its type (the part before the parameters) `media`?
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

/// If the request came from a browser or has a mismatched address, gives the reason. Otherwise `None`.
/// A request in which the user typed the address directly into a phone browser passes, since it has no Origin and Sec-Fetch-Site is `none`.
/// `binary` is the file-upload address. The body at that address is `application/octet-stream`, not JSON.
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
