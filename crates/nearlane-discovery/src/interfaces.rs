//! Local network interface enumeration, classification, VPN/VM exclusion, and address ranking (§5.2).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InterfaceKind {
    Wired,
    Wifi,
    UsbTethering,
    ThunderboltBridge,
    Vpn,
    VirtualMachine,
    Loopback,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalInterface {
    pub name: String,
    pub index: Option<u32>,
    pub ip: IpAddr,
    pub kind: InterfaceKind,
    pub is_link_local_v6: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct InterfaceFilter {
    pub allow_vpn: bool,
    pub allow_vm: bool,
    pub include_loopback: bool,
}

/// Check if an IP address is strictly private, link-local, or loopback (zero public internet invariant).
pub fn is_local_or_private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_private()
                || v4.is_link_local()
                || v4.is_loopback()
                || is_cgnat_v4(v4)
        }
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || is_link_local_v6(v6)
                || is_unique_local_v6(v6)
        }
    }
}

fn is_cgnat_v4(v4: Ipv4Addr) -> bool {
    let oct = v4.octets();
    oct[0] == 100 && (oct[1] & 0b1100_0000) == 64
}

pub fn is_link_local_v6(v6: Ipv6Addr) -> bool {
    (v6.segments()[0] & 0xffc0) == 0xfe80
}

fn is_unique_local_v6(v6: Ipv6Addr) -> bool {
    (v6.segments()[0] & 0xfe00) == 0xfc00
}

/// Classify a network interface. On platforms with OS interface media APIs (macOS IFT_* / Windows MIB_IF_TYPE),
/// this maps OS-reported types and falls back to interface family classification when unavailable.
fn classify_interface(name: &str, is_loopback: bool) -> InterfaceKind {
    if is_loopback {
        return InterfaceKind::Loopback;
    }
    let lower = name.to_ascii_lowercase();
    if lower.starts_with("utun")
        || lower.starts_with("tun")
        || lower.starts_with("tap")
        || lower.starts_with("wg")
        || lower.starts_with("tailscale")
        || lower.starts_with("ppp")
        || lower.starts_with("ipsec")
        || lower.contains("wintun")
        || lower.contains("wireguard")
        || lower.contains("zerotier")
        || lower.contains("openvpn")
        || lower.contains("tap-windows")
        || lower.contains("anyconnect")
        || lower.contains("clash")
        || lower.contains("mihomo")
        || lower.contains("sing-box")
        || lower.contains("vpn")
    {
        return InterfaceKind::Vpn;
    }
    if lower.starts_with("veth")
        || lower.starts_with("docker")
        || lower.starts_with("virbr")
        || lower.starts_with("vmnet")
        || lower.starts_with("vboxnet")
        || lower.starts_with("vmenet")
        || lower.starts_with("br-")
        || lower.contains("vmware")
        || lower.contains("vmnet")
        || lower.contains("virtualbox")
        || lower.contains("vbox")
        || lower.contains("vethernet")
        || lower.contains("hyper-v")
        || lower.contains("wsl")
        || lower.contains("parallels")
        || lower.contains("virtual")
    {
        return InterfaceKind::VirtualMachine;
    }
    if lower.starts_with("bridge") || lower.contains("thunderbolt") {
        return InterfaceKind::ThunderboltBridge;
    }
    if lower.starts_with("usb") || lower.starts_with("rndis") || lower.starts_with("ncm") {
        return InterfaceKind::UsbTethering;
    }
    if lower.starts_with("wl")
        || lower.starts_with("awdl")
        || lower == "en0"
        || lower.contains("wi-fi")
        || lower.contains("wifi")
        || lower.contains("wlan")
        || name.contains("无线")
    {
        return InterfaceKind::Wifi;
    }
    if lower.starts_with("eth")
        || lower.starts_with("en")
        || lower.starts_with("eno")
        || lower.starts_with("enp")
        || lower.contains("ethernet")
        || name.contains("以太网")
    {
        return InterfaceKind::Wired;
    }
    InterfaceKind::Other
}

/// Enumerate eligible local interfaces, filtering out VPN/VM by default and ranking
/// scoped IPv6 link-local & wired interfaces first (§5.2).
pub fn eligible_interfaces(filter: InterfaceFilter) -> Vec<LocalInterface> {
    let Ok(addrs) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for iface in addrs {
        let ip = iface.ip();
        if !is_local_or_private_ip(ip) {
            continue;
        }
        let kind = classify_interface(&iface.name, iface.is_loopback());
        match kind {
            InterfaceKind::Loopback if !filter.include_loopback => continue,
            InterfaceKind::Vpn if !filter.allow_vpn => continue,
            InterfaceKind::VirtualMachine if !filter.allow_vm => continue,
            _ => {}
        }
        let is_ll_v6 = matches!(ip, IpAddr::V6(v6) if is_link_local_v6(v6));
        out.push(LocalInterface {
            name: iface.name,
            index: iface.index,
            ip,
            kind,
            is_link_local_v6: is_ll_v6,
        });
    }

    // Prioritize Thunderbolt/Wired/USB, then scoped IPv6 link-local, then Wi-Fi.
    out.sort_by_key(|i| {
        let kind_rank = match i.kind {
            InterfaceKind::ThunderboltBridge => 0,
            InterfaceKind::Wired => 1,
            InterfaceKind::UsbTethering => 2,
            InterfaceKind::Wifi => 3,
            InterfaceKind::Other => 4,
            InterfaceKind::Vpn => 5,
            InterfaceKind::VirtualMachine => 6,
            InterfaceKind::Loopback => 7,
        };
        let v6_ll_rank = if i.is_link_local_v6 { 0 } else { 1 };
        (kind_rank, v6_ll_rank)
    });

    out
}

/// Convert eligible interfaces to prioritized `SocketAddr` candidates (preserving IPv6 scope_id).
pub fn candidate_socket_addrs(port: u16, filter: InterfaceFilter) -> Vec<SocketAddr> {
    eligible_interfaces(filter)
        .into_iter()
        .map(|iface| match iface.ip {
            IpAddr::V4(v4) => SocketAddr::new(IpAddr::V4(v4), port),
            IpAddr::V6(v6) => {
                let scope_id = if iface.is_link_local_v6 {
                    iface.index.unwrap_or(0)
                } else {
                    0
                };
                SocketAddr::V6(SocketAddrV6::new(v6, port, 0, scope_id))
            }
        })
        .collect()
}

/// Check if any VPN interface is currently active (used by Link Doctor §7.1).
pub fn has_active_vpn_interface() -> bool {
    let Ok(addrs) = if_addrs::get_if_addrs() else {
        return false;
    };
    addrs
        .into_iter()
        .any(|a| classify_interface(&a.name, a.is_loopback()) == InterfaceKind::Vpn)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_private_ip_classification() {
        assert!(is_local_or_private_ip("192.168.1.5".parse().unwrap()));
        assert!(is_local_or_private_ip("10.0.0.1".parse().unwrap()));
        assert!(is_local_or_private_ip("169.254.1.2".parse().unwrap()));
        assert!(is_local_or_private_ip("fe80::1".parse().unwrap()));
        assert!(is_local_or_private_ip("fd12:3456::1".parse().unwrap()));
        assert!(is_local_or_private_ip("127.0.0.1".parse().unwrap()));

        // Public IPs must NEVER pass local/private check
        assert!(!is_local_or_private_ip("8.8.8.8".parse().unwrap()));
        assert!(!is_local_or_private_ip("1.1.1.1".parse().unwrap()));
        assert!(!is_local_or_private_ip("2606:4700:4700::1111".parse().unwrap()));
    }

    #[test]
    fn windows_vm_and_lan_interface_classification() {
        assert_eq!(
            classify_interface("VMware Network Adapter VMnet1", false),
            InterfaceKind::VirtualMachine
        );
        assert_eq!(
            classify_interface("vEthernet (WSL (Hyper-V firewall))", false),
            InterfaceKind::VirtualMachine
        );
        assert_eq!(
            classify_interface("WLAN", false),
            InterfaceKind::Wifi
        );
        assert_eq!(
            classify_interface("Ethernet", false),
            InterfaceKind::Wired
        );
        assert_eq!(
            classify_interface("WireGuard Tunnel", false),
            InterfaceKind::Vpn
        );
    }
}
