//! Local network interface enumeration for the address picker.
//!
//! The host shows the user a short list of private IPv4 addresses and lets them
//! pick the one the phone should use. Nothing here opens a port: enumeration
//! only reads the interfaces the OS already configured.
//!
//! IPv4 only in this release. IPv6 link-local needs a scope id in the URL, so
//! it is documented as future work instead of half-implemented.

use std::net::{IpAddr, Ipv4Addr};

use serde::Serialize;

/// One candidate address for the sharing session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LanAddress {
    pub ip: Ipv4Addr,
    /// Interface name, e.g. `wlan0` or `en0`.
    pub interface: String,
    /// True for RFC 1918 ranges and CGNAT space.
    pub is_private: bool,
    /// Suggested bind address (`ip:port` with the default port).
    pub display: String,
}

/// Default port for a sharing session.
pub const DEFAULT_PORT: u16 = 47823;

/// True when `ip` is in a private (or CGNAT) IPv4 range.
pub fn is_private_ipv4(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_loopback() || {
        // 100.64.0.0/10 (CGNAT, used by some home routers and Tailscale).
        let octets = ip.octets();
        octets[0] == 100 && (64..128).contains(&octets[1])
    }
}

/// All usable IPv4 addresses, best candidates first.
pub fn list_lan_addresses() -> Vec<LanAddress> {
    let mut addresses = platform_addresses();
    addresses.sort_by(|a, b| {
        b.is_private
            .cmp(&a.is_private)
            .then_with(|| a.interface.cmp(&b.interface))
            .then_with(|| a.ip.octets().cmp(&b.ip.octets()))
    });
    addresses.dedup_by(|a, b| a.ip == b.ip);
    addresses
}

/// The address the OS would use to reach the internet, if any.
///
/// This connects a UDP socket (which sends no packets) and reads the local
/// address the kernel picked. Used as a fallback on platforms where interface
/// enumeration is not implemented.
pub fn default_route_address() -> Option<Ipv4Addr> {
    let socket = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    // 192.0.2.1 is TEST-NET-1: reserved, never routed, and no packet is sent.
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

fn make_address(ip: Ipv4Addr, interface: String) -> LanAddress {
    LanAddress {
        ip,
        interface,
        is_private: is_private_ipv4(ip),
        display: format!("{ip}:{DEFAULT_PORT}"),
    }
}

#[cfg(unix)]
fn platform_addresses() -> Vec<LanAddress> {
    // `getifaddrs` is the portable Unix way to list interfaces. Kept in one
    // small unsafe block; all pointers are validated before dereferencing and
    // the list is always freed.
    unsafe {
        let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut head) != 0 {
            return fallback_addresses();
        }

        let mut found = Vec::new();
        let mut cursor = head;
        while !cursor.is_null() {
            let entry = &*cursor;
            if !entry.ifa_addr.is_null() && !entry.ifa_name.is_null() {
                let family = (*entry.ifa_addr).sa_family as i32;
                if family == libc::AF_INET {
                    let sockaddr = &*(entry.ifa_addr as *const libc::sockaddr_in);
                    let ip = Ipv4Addr::from(u32::from_be(sockaddr.sin_addr.s_addr));
                    let interface = std::ffi::CStr::from_ptr(entry.ifa_name)
                        .to_string_lossy()
                        .to_string();
                    if ip.is_loopback()
                        || ip.is_unspecified()
                        || ip.is_link_local()
                        || ip.is_broadcast()
                    {
                        // Loopback is offered separately as a last resort.
                    } else {
                        found.push(make_address(ip, interface));
                    }
                }
            }
            cursor = entry.ifa_next;
        }
        libc::freeifaddrs(head);

        if found.is_empty() {
            fallback_addresses()
        } else {
            found
        }
    }
}

#[cfg(not(unix))]
fn platform_addresses() -> Vec<LanAddress> {
    fallback_addresses()
}

fn fallback_addresses() -> Vec<LanAddress> {
    match default_route_address() {
        Some(ip) => vec![make_address(ip, "default route".to_string())],
        // Last resort: loopback. The user can still pick it, and the UI warns
        // that the phone will not be able to connect.
        None => vec![LanAddress {
            ip: Ipv4Addr::LOCALHOST,
            interface: "loopback".to_string(),
            is_private: true,
            display: format!("{}:{DEFAULT_PORT}", Ipv4Addr::LOCALHOST),
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_ranges_are_recognised() {
        assert!(is_private_ipv4(Ipv4Addr::new(192, 168, 1, 20)));
        assert!(is_private_ipv4(Ipv4Addr::new(10, 0, 0, 5)));
        assert!(is_private_ipv4(Ipv4Addr::new(172, 16, 4, 9)));
        assert!(is_private_ipv4(Ipv4Addr::new(100, 101, 2, 3)));
        assert!(!is_private_ipv4(Ipv4Addr::new(8, 8, 8, 8)));
    }

    #[test]
    fn listing_never_returns_an_empty_set() {
        // Enumeration is environment dependent, but the picker always needs at
        // least one entry so the session can start.
        let addresses = list_lan_addresses();
        assert!(!addresses.is_empty());
        for address in &addresses {
            assert!(!address.display.is_empty());
        }
    }

    #[test]
    fn addresses_are_unique() {
        let addresses = list_lan_addresses();
        let mut seen = std::collections::HashSet::new();
        for address in addresses {
            assert!(seen.insert(address.ip));
        }
    }
}
