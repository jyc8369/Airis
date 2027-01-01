//! Address rules. The server binds only to loopback or Tailscale, and only serves peers that
//! are loopback (plus the bind IP itself for `/mcp`). Browser requests (any `Origin` header) are refused.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use axum::http::HeaderMap;

/// Tailscale IPv6 prefix `fd7a:115c:a1e0::/48`, first three segments.
const TAILSCALE_V6: [u16; 3] = [0xfd7a, 0x115c, 0xa1e0];

/// Loopback or Tailscale address. IPv4-mapped IPv6 addresses are judged as IPv4.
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

fn tailscale_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 100 && (o[1] & 0xc0) == 64
}

/// Refuse to start unless the bind address is loopback or Tailscale.
pub fn check_bind(address: SocketAddr) -> Result<(), String> {
    if allowed_address(address.ip()) {
        Ok(())
    } else {
        Err(format!(
            "AIRIS_BROWSER_BIND must be loopback (127.0.0.0/8, ::1) or Tailscale (100.64.0.0/10, fd7a:115c:a1e0::/48). Got: {address}"
        ))
    }
}

/// True when the request carries an `Origin` header, which means a browser made it.
pub fn has_origin(headers: &HeaderMap) -> bool {
    headers.contains_key(axum::http::header::ORIGIN)
}
