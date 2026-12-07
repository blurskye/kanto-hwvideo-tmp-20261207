//! This machine's own network addresses, for WebRTC host candidates.
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Loopback first, then every address of an interface that is up. These host
/// candidates work on loopback or a directly reachable network.
pub fn local_addresses() -> Vec<IpAddr> {
    let mut addresses = vec![
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
    ];
    let mut interfaces: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills a list this function frees with freeifaddrs below, and
    // each entry is read only while that list is alive.
    unsafe {
        if libc::getifaddrs(&mut interfaces) != 0 {
            return addresses;
        }
        let mut entry = interfaces;
        while !entry.is_null() {
            let interface = &*entry;
            let up = interface.ifa_flags & libc::IFF_UP as u32 != 0;
            let local = interface.ifa_flags & libc::IFF_LOOPBACK as u32 != 0;
            if up && !local && !interface.ifa_addr.is_null() {
                match i32::from((*interface.ifa_addr).sa_family) {
                    libc::AF_INET => {
                        let address = &*(interface.ifa_addr as *const libc::sockaddr_in);
                        let ip = IpAddr::V4(Ipv4Addr::from(u32::from_be(address.sin_addr.s_addr)));
                        if !addresses.contains(&ip) {
                            addresses.push(ip);
                        }
                    }
                    libc::AF_INET6 => {
                        let address = &*(interface.ifa_addr as *const libc::sockaddr_in6);
                        let ip = Ipv6Addr::from(address.sin6_addr.s6_addr);
                        // A remote peer cannot use this host's interface scope ID.
                        if !ip.is_unicast_link_local() && !addresses.contains(&IpAddr::V6(ip)) {
                            addresses.push(IpAddr::V6(ip));
                        }
                    }
                    _ => {}
                }
            }
            entry = interface.ifa_next;
        }
        libc::freeifaddrs(interfaces);
    }
    addresses
}
