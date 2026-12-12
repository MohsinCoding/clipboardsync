//! Tailscale address helpers. Tailscale uses 100.64.0.0/10 and fd7a:115c:a1e0::/48.

use std::net::{IpAddr, Ipv4Addr, UdpSocket};

pub fn is_tailscale(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_tailscale_v4(v4),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => is_tailscale_v4(v4),
            None => matches!(v6.segments(), [0xfd7a, 0x115c, 0xa1e0, ..]),
        },
    }
}

fn is_tailscale_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 100 && (b & 0xC0) == 64
}

/// This PC's Tailscale IPv4, or None if Tailscale isn't connected.
///
/// "Connecting" a UDP socket sends nothing; it just asks Windows which local address would be
/// used to reach Tailscale's service IP. That's the Tailscale address when it's up.
pub fn local_ipv4() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("100.100.100.100:53").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if is_tailscale_v4(ip) => Some(ip),
        _ => None,
    }
}
