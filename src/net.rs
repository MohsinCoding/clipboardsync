//! Where can the phone reach this PC? On the local network (same Wi-Fi), and/or over Tailscale.

use crate::tailnet;
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use windows::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS};
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

const IF_TYPE_SOFTWARE_LOOPBACK: u32 = 24;

/// This PC's address on the local network, and the size of that network.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Lan {
    pub ip: Ipv4Addr,
    pub prefix_len: u8,
}

impl Lan {
    /// The whole-octet start of the network, e.g. "192.168.1." for 192.168.1.20/24.
    /// The shortcut uses it to tell whether the phone is on this network.
    pub fn subnet_prefix(&self) -> String {
        let octets = (self.prefix_len / 8).clamp(1, 3) as usize;
        let parts: Vec<String> = self.ip.octets()[..octets].iter().map(u8::to_string).collect();
        parts.join(".") + "."
    }
}

#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub struct Addresses {
    pub lan: Option<Lan>,
    pub tailscale: Option<Ipv4Addr>,
}

pub fn current() -> Addresses {
    Addresses { lan: lan(), tailscale: tailnet::local_ipv4() }
}

fn lan() -> Option<Lan> {
    let candidates = unsafe { adapter_ipv4s() };
    // Prefer the adapter Windows would use for internet traffic…
    if let Some(primary) = default_route_ipv4() {
        if let Some(&(ip, prefix_len, _)) = candidates.iter().find(|c| c.0 == primary) {
            return Some(Lan { ip, prefix_len });
        }
    }
    // …otherwise (e.g. a Tailscale exit node owns the default route) any private address on an
    // adapter with a gateway. Virtual adapters (Hyper-V/WSL) have no gateway, so they're skipped.
    candidates
        .iter()
        .find(|(ip, _, has_gateway)| *has_gateway && ip.is_private())
        .map(|&(ip, prefix_len, _)| Lan { ip, prefix_len })
}

/// The local address of the default route. "Connecting" a UDP socket sends nothing.
fn default_route_ipv4() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("8.8.8.8:53").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_unspecified() && !tailnet::is_tailscale(IpAddr::V4(ip)) => Some(ip),
        _ => None,
    }
}

/// (address, prefix length, adapter has a gateway) for every IPv4 address on an adapter that's up.
unsafe fn adapter_ipv4s() -> Vec<(Ipv4Addr, u8, bool)> {
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size: u32 = 16 * 1024;
    let mut buf: Vec<u64> = Vec::new(); // u64 for alignment
    let mut ok = false;
    for _ in 0..3 {
        buf.resize((size as usize).div_ceil(8), 0);
        let result = GetAdaptersAddresses(AF_INET.0 as u32, flags, None, Some(buf.as_mut_ptr().cast()), &mut size);
        if result == ERROR_SUCCESS.0 {
            ok = true;
            break;
        }
        if result != ERROR_BUFFER_OVERFLOW.0 {
            break;
        }
    }
    let mut out = Vec::new();
    if !ok {
        return out;
    }

    let mut adapter = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    while let Some(a) = adapter.as_ref() {
        if a.OperStatus == IfOperStatusUp && a.IfType != IF_TYPE_SOFTWARE_LOOPBACK {
            let has_gateway = !a.FirstGatewayAddress.is_null();
            let mut unicast = a.FirstUnicastAddress;
            while let Some(u) = unicast.as_ref() {
                let sa = u.Address.lpSockaddr;
                if !sa.is_null() && (*sa).sa_family == AF_INET {
                    let sin = &*(sa as *const SOCKADDR_IN);
                    let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.S_un.S_addr));
                    if !tailnet::is_tailscale(IpAddr::V4(ip)) && !ip.is_loopback() && !ip.is_link_local() {
                        out.push((ip, u.OnLinkPrefixLength, has_gateway));
                    }
                }
                unicast = u.Next;
            }
        }
        adapter = a.Next;
    }
    out
}
