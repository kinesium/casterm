//! The addresses this computer has, which of them others reach it at, and hearing of it when they change.

use std::ffi::CStr;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, UdpSocket};

pub(crate) struct Address {
    pub ip: IpAddr,
    interface: String,
    /// Whether it is the end of a tunnel, as a VPN's is, rather than in the network the computer is in.
    is_tunnel: bool,
}

pub(crate) fn addresses() -> Vec<Address> {
    let mut first = std::ptr::null_mut();
    // SAFETY: the call makes a list, which is freed below.
    if unsafe { libc::getifaddrs(&mut first) } != 0 {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut next = first;
    // SAFETY: each entry points at the next one or at nothing, until the list is freed.
    while let Some(entry) = unsafe { next.as_ref() } {
        next = entry.ifa_next;
        if let Some(ip) = ip_of(entry.ifa_addr) {
            // SAFETY: an entry's name ends with a zero.
            let interface = unsafe { CStr::from_ptr(entry.ifa_name) }.to_string_lossy().into_owned();
            let is_tunnel = entry.ifa_flags & libc::IFF_POINTOPOINT as u32 != 0;
            found.push(Address { ip, interface, is_tunnel });
        }
    }
    // SAFETY: the list is the one from above, and nothing borrows from it any more.
    unsafe { libc::freeifaddrs(first) };
    found
}

fn ip_of(address: *const libc::sockaddr) -> Option<IpAddr> {
    // SAFETY: an address is null or as large as its family says.
    unsafe {
        match i32::from(address.as_ref()?.sa_family) {
            libc::AF_INET => {
                let address = address.cast::<libc::sockaddr_in>().read_unaligned();
                Some(Ipv4Addr::from(u32::from_be(address.sin_addr.s_addr)).into())
            }
            libc::AF_INET6 => {
                let address = address.cast::<libc::sockaddr_in6>().read_unaligned();
                Some(Ipv6Addr::from(address.sin6_addr.s6_addr).into())
            }
            _ => None,
        }
    }
}

/// Whether an address is one of those Tailscale gives to devices.
pub(crate) fn is_tailscales(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.octets()[0] == 100 && ip.octets()[1] & 0b1100_0000 == 64,
        IpAddr::V6(ip) => ip.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
    }
}

/// This computer's address in Tailscale's network, while it is in that.
///
/// Mobile networks and other VPNs give addresses out of the same range, so only a tunnel counts that also has one out of
/// the range which is Tailscale's alone.
pub(crate) fn tailscale(addresses: &[Address]) -> Option<IpAddr> {
    let tunnels = || addresses.iter().filter(|it| it.is_tunnel && is_tailscales(it.ip));
    let is_sure = |own: &&Address| tunnels().any(|other| other.ip.is_ipv6() && other.interface == own.interface);
    tunnels().filter(|it| it.ip.is_ipv4()).find(is_sure).map(|it| it.ip)
}

/// The address others in the same network reach this computer at, if it is in one.
pub(crate) fn local(addresses: &[Address]) -> Option<IpAddr> {
    local_of(addresses, toward_internet())
}

/// Of several it is the one toward the internet, but never one of a VPN's, in whose network others are.
fn local_of(addresses: &[Address], toward_internet: Option<IpAddr>) -> Option<IpAddr> {
    let is_local = |ip: &IpAddr| matches!(ip, IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_link_local());
    let mut local = addresses.iter().filter(|it| !it.is_tunnel).map(|it| it.ip).filter(is_local).peekable();
    let first = local.peek().copied();
    local.find(|ip| Some(*ip) == toward_internet).or(first)
}

fn toward_internet() -> Option<IpAddr> {
    // Nothing is sent; the system only says which of its addresses it would send from.
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("1.1.1.1:53").ok()?;
    socket.local_addr().ok().map(|address| address.ip())
}

/// Tells of each change to the addresses, for as long as whoever is told wants to hear of the next one.
#[cfg(target_os = "macos")]
pub(crate) fn watch(changed: impl Fn() -> bool + Send + 'static) -> std::io::Result<()> {
    use std::fs::File;
    use std::io::{Error, Read};
    use std::os::fd::FromRawFd;

    // The system writes what becomes of its interfaces and routes to whoever opens one of these.
    // SAFETY: a plain call, whose descriptor is owned below.
    let socket = unsafe { libc::socket(libc::PF_ROUTE, libc::SOCK_RAW, 0) };
    if socket == -1 {
        return Err(Error::last_os_error());
    }
    // SAFETY: the call above just returned it.
    let mut socket = unsafe { File::from_raw_fd(socket) };
    std::thread::Builder::new().name("network".into()).spawn(move || {
        let mut message = [0; 2048];
        while let Ok(length) = socket.read(&mut message) {
            // Each begins with its length, its version and its kind.
            let kind = message[..length].get(3).copied().map(i32::from);
            if matches!(kind, Some(libc::RTM_NEWADDR | libc::RTM_DELADDR | libc::RTM_IFINFO)) && !changed() {
                break;
            }
        }
    })?;
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn watch(_: impl Fn() -> bool + Send + 'static) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(interface: &str, ip: &str) -> Address {
        Address { ip: ip.parse().unwrap(), interface: interface.into(), is_tunnel: interface.starts_with("utun") }
    }

    fn ip(ip: &str) -> Option<IpAddr> {
        Some(ip.parse().unwrap())
    }

    #[test]
    fn only_tailscales_own_tunnel_is_tailscale() {
        let of_a_mac = || vec![at("lo0", "127.0.0.1"), at("en0", "192.168.1.5"), at("utun3", "fe80::1")];
        let with = |more: &[(&str, &str)]| {
            let more = more.iter().map(|(interface, ip)| at(interface, ip));
            tailscale(&of_a_mac().into_iter().chain(more).collect::<Vec<_>>())
        };
        assert_eq!(with(&[("utun4", "100.101.102.103"), ("utun4", "fd7a:115c:a1e0::1")]), ip("100.101.102.103"));
        assert_eq!(with(&[]), None);
        assert_eq!(with(&[("en5", "100.101.102.103")]), None, "a phone's hotspot");
        assert_eq!(with(&[("utun4", "100.101.102.103")]), None, "another VPN");
        let both = [("utun4", "100.96.0.1"), ("utun5", "100.101.102.103"), ("utun5", "fd7a:115c:a1e0::1")];
        assert_eq!(with(&both), ip("100.101.102.103"));
        assert!(!is_tailscales("100.128.0.1".parse().unwrap()) && !is_tailscales("100.63.0.1".parse().unwrap()));
    }

    #[test]
    fn a_vpns_address_is_not_the_local_networks() {
        let addresses =
            [at("lo0", "127.0.0.1"), at("en0", "192.168.1.5"), at("en7", "10.0.0.2"), at("utun4", "10.8.0.2")];
        assert_eq!(local_of(&addresses, ip("10.0.0.2")), ip("10.0.0.2"));
        assert_eq!(local_of(&addresses, ip("10.8.0.2")), ip("192.168.1.5"));
        assert_eq!(local_of(&addresses, None), ip("192.168.1.5"));
        assert_eq!(local_of(&[at("lo0", "127.0.0.1"), at("en0", "169.254.3.4")], None), None);
    }

    #[test]
    fn the_systems_own_addresses_are_read() {
        let addresses = addresses();
        let own = addresses.iter().find(|it| it.ip == IpAddr::from(Ipv4Addr::LOCALHOST)).expect("a loopback address");
        assert!(!own.is_tunnel && own.interface.starts_with("lo"));
    }
}
