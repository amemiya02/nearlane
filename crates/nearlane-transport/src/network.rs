//! Which addresses are on the local network. Nearlane never talks to any other.

use std::net::{IpAddr, Ipv4Addr};

use if_addrs::{IfAddr, get_if_addrs};
use serde::{Deserialize, Serialize};

/// An address at which nearby devices can reach this one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalAddress {
    pub interface: String,
    pub ip: Ipv4Addr,
}

/// This device's addresses on local networks, leaving out loopback and VPN tunnels.
pub fn local_addresses() -> Vec<LocalAddress> {
    let interfaces = get_if_addrs().unwrap_or_default().into_iter();
    let shared = interfaces.filter(|interface| !interface.is_loopback() && !interface.is_p2p());
    shared
        .filter_map(|interface| match interface.addr {
            IfAddr::V4(v4) => Some(LocalAddress { interface: interface.name, ip: v4.ip }),
            IfAddr::V6(_) => None,
        })
        .collect()
}

/// Whether a VPN tunnel is up. Some send even local traffic into it.
pub fn vpn_is_active() -> bool {
    get_if_addrs().unwrap_or_default().iter().any(|i| i.is_p2p() && matches!(i.addr, IfAddr::V4(_)))
}

/// Whether `ip` is in a private range, or in the subnet of one of this device's networks. Some
/// campuses hand out public addresses on their own network.
pub fn is_local(ip: IpAddr) -> bool {
    let IpAddr::V4(ip) = ip.to_canonical() else { return false };
    let shared_address_space = ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64;
    if ip.is_private() || ip.is_link_local() || ip.is_loopback() || shared_address_space {
        return true;
    }
    get_if_addrs().unwrap_or_default().iter().any(|interface| match &interface.addr {
        IfAddr::V4(v4) => !interface.is_p2p() && same_subnet(v4.ip, ip, v4.netmask),
        IfAddr::V6(_) => false,
    })
}

fn same_subnet(a: Ipv4Addr, b: Ipv4Addr, mask: Ipv4Addr) -> bool {
    !mask.is_unspecified() && a & mask == b & mask
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_addresses_are_local() {
        for ip in ["192.168.1.5", "10.0.0.1", "172.16.9.9", "169.254.1.2", "100.64.0.1", "127.0.0.1", "::ffff:10.0.0.1"]
        {
            assert!(is_local(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["8.8.8.8", "1.1.1.1", "100.128.0.1", "2606:4700:4700::1111"] {
            assert!(!is_local(ip.parse().unwrap()), "{ip}");
        }
        assert!(local_addresses().iter().all(|a| is_local(a.ip.into())));
    }

    #[test]
    fn public_addresses_count_only_within_our_own_subnet() {
        let ip = |s: &str| s.parse::<Ipv4Addr>().unwrap();
        let (ours, mask) = (ip("166.111.4.20"), ip("255.255.252.0"));
        assert!(same_subnet(ours, ip("166.111.7.250"), mask));
        assert!(!same_subnet(ours, ip("166.111.8.1"), mask));
        assert!(!same_subnet(ours, ip("8.8.8.8"), ip("0.0.0.0")));
    }
}
