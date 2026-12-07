//! This machine's own network addresses, for WebRTC host candidates.
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Loopback first, then every address of an interface that is up. These host
/// candidates work on loopback or a directly reachable network.
pub fn local_addresses() -> Vec<IpAddr> {
    let mut addresses = vec![
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
    ];
    interface_addresses(&mut addresses);
    addresses
}

/// Adds an interface address once. A remote peer cannot use this host's IPv6
/// link-local scope ID, so those are left out.
fn add(addresses: &mut Vec<IpAddr>, ip: IpAddr) {
    if let IpAddr::V6(v6) = ip {
        if v6.is_unicast_link_local() {
            return;
        }
    }
    if !addresses.contains(&ip) {
        addresses.push(ip);
    }
}

#[cfg(unix)]
fn interface_addresses(addresses: &mut Vec<IpAddr>) {
    let mut interfaces: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills a list this function frees with freeifaddrs below, and
    // each entry is read only while that list is alive.
    unsafe {
        if libc::getifaddrs(&mut interfaces) != 0 {
            return;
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
                        let ip = Ipv4Addr::from(u32::from_be(address.sin_addr.s_addr));
                        add(addresses, IpAddr::V4(ip));
                    }
                    libc::AF_INET6 => {
                        let address = &*(interface.ifa_addr as *const libc::sockaddr_in6);
                        add(
                            addresses,
                            IpAddr::V6(Ipv6Addr::from(address.sin6_addr.s6_addr)),
                        );
                    }
                    _ => {}
                }
            }
            entry = interface.ifa_next;
        }
        libc::freeifaddrs(interfaces);
    }
}

#[cfg(windows)]
fn interface_addresses(addresses: &mut Vec<IpAddr>) {
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
        GAA_FLAG_SKIP_FRIENDLY_NAME, GAA_FLAG_SKIP_MULTICAST, IF_TYPE_SOFTWARE_LOOPBACK,
        IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows_sys::Win32::Networking::WinSock::AF_UNSPEC;

    let flags = GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER
        | GAA_FLAG_SKIP_FRIENDLY_NAME;
    // Microsoft's suggested first size; the list can grow between calls, so a few tries.
    let mut size: u32 = 15 * 1024;
    for _ in 0..4 {
        // u64 cells keep the adapter records 8-byte aligned.
        let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
        let first = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        // SAFETY: the buffer holds `size` writable bytes.
        match unsafe {
            GetAdaptersAddresses(
                u32::from(AF_UNSPEC),
                flags,
                std::ptr::null(),
                first,
                &mut size,
            )
        } {
            NO_ERROR => {}
            ERROR_BUFFER_OVERFLOW => continue,
            _ => return,
        }
        let mut adapter = first.cast_const();
        while !adapter.is_null() {
            // SAFETY: the adapter records and their address lists live in the buffer,
            // which outlives these reads.
            let record = unsafe { &*adapter };
            if record.OperStatus == IfOperStatusUp && record.IfType != IF_TYPE_SOFTWARE_LOOPBACK {
                let mut unicast = record.FirstUnicastAddress.cast_const();
                while !unicast.is_null() {
                    // SAFETY: as above.
                    let entry = unsafe { &*unicast };
                    // SAFETY: as above; the address is null or a whole socket address.
                    if let Some(ip) = unsafe { socket_address(entry.Address.lpSockaddr) } {
                        add(addresses, ip);
                    }
                    unicast = entry.Next.cast_const();
                }
            }
            adapter = record.Next.cast_const();
        }
        return;
    }
}

/// The IP address in a Windows socket address, when it is IPv4 or IPv6.
///
/// # Safety
/// `address` is null or points to a socket address of the size its family says.
#[cfg(windows)]
unsafe fn socket_address(
    address: *const windows_sys::Win32::Networking::WinSock::SOCKADDR,
) -> Option<IpAddr> {
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6, SOCKADDR_IN, SOCKADDR_IN6};

    if address.is_null() {
        return None;
    }
    // SAFETY: the caller's promise; each family's fields are read through its own type.
    unsafe {
        match (*address).sa_family {
            AF_INET => {
                let v4 = &*address.cast::<SOCKADDR_IN>();
                Some(IpAddr::V4(Ipv4Addr::from(u32::from_be(
                    v4.sin_addr.S_un.S_addr,
                ))))
            }
            AF_INET6 => {
                let v6 = &*address.cast::<SOCKADDR_IN6>();
                Some(IpAddr::V6(Ipv6Addr::from(v6.sin6_addr.u.Byte)))
            }
            _ => None,
        }
    }
}
