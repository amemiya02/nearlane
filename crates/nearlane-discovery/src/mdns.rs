//! Built-in RFC 6762 / 6763 DNS-SD / mDNS responder and browser for `_nearlane._udp.local.` (§5.2).
//!
//! Coexists safely with OS mDNS daemons via `SO_REUSEADDR` + `SO_REUSEPORT` (and serves as
//! the cross-platform fallback alongside Apple `NWBrowser`/`NWListener`, Android `NsdManager`,
//! Windows `DnsService*`, and Linux Avahi).

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nearlane_identity::{FleetRoster, GuestIdentityManager};
use parking_lot::RwLock;
use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;
use tokio::sync::watch;
use tracing::{debug, trace, warn};

use crate::{DiscoveredPeer, DiscoveryConfig, DiscoveryError, VisibilityMode};

pub const MDNS_V4_ADDR: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
pub const MDNS_PORT: u16 = 5353;
const SERVICE_FULL_NAME: &str = "_nearlane._udp.local";

const TYPE_A: u16 = 1;
const TYPE_PTR: u16 = 12;
const TYPE_TXT: u16 = 16;
const TYPE_AAAA: u16 = 28;
const TYPE_SRV: u16 = 33;
const CLASS_IN: u16 = 1;

/// Build TXT record key=value entries adhering strictly to §5.2 visibility privacy rules.
pub fn build_txt_records(
    cfg: &DiscoveryConfig,
    roster: &FleetRoster,
    guest_mgr: &GuestIdentityManager,
    now_unix_secs: u64,
) -> Option<Vec<String>> {
    match cfg.visibility {
        VisibilityMode::Stealth => None,
        VisibilityMode::Everyone => {
            let gid = guest_mgr.current().device_id().short_display();
            Some(vec![
                "v=1".into(),
                "mode=e".into(),
                format!("name={}", cfg.device_name),
                format!("gid={gid}"),
            ])
        }
        VisibilityMode::FleetOnly => {
            // §5.2: FleetOnly MUST NOT leak device_name; only 8-byte rotating HMAC tag.
            let tag = FleetRoster::compute_fleet_discovery_tag(
                &roster.presence_keys.current.key,
                now_unix_secs / 900,
            );
            Some(vec![
                "v=1".into(),
                "mode=f".into(),
                format!("tag={}", hex::encode(tag)),
            ])
        }
    }
}

/// Encode a DNS name into label wire format (uncompressed).
fn write_dns_name(name: &str, out: &mut Vec<u8>) {
    for label in name.trim_end_matches('.').split('.') {
        if label.is_empty() {
            continue;
        }
        let bytes = label.as_bytes();
        let len = bytes.len().min(63);
        out.push(len as u8);
        out.extend_from_slice(&bytes[..len]);
    }
    out.push(0);
}

/// Read a DNS name supporting RFC 1035 compression pointers, bounded against pointer loops.
fn read_dns_name(pkt: &[u8], mut offset: usize) -> Result<(String, usize), DiscoveryError> {
    let mut labels = Vec::new();
    let mut jumped = false;
    let mut end_offset = offset;
    let mut jumps = 0;

    loop {
        if offset >= pkt.len() {
            return Err(DiscoveryError::Dns("truncated DNS name".into()));
        }
        let len = pkt[offset];
        if len == 0 {
            if !jumped {
                end_offset = offset + 1;
            }
            break;
        }
        if (len & 0xC0) == 0xC0 {
            if offset + 1 >= pkt.len() {
                return Err(DiscoveryError::Dns("truncated compression pointer".into()));
            }
            let ptr = (((len & 0x3F) as usize) << 8) | (pkt[offset + 1] as usize);
            if !jumped {
                end_offset = offset + 2;
                jumped = true;
            }
            jumps += 1;
            if jumps > 16 || ptr >= pkt.len() {
                return Err(DiscoveryError::Dns("invalid DNS pointer loop".into()));
            }
            offset = ptr;
            continue;
        }
        let l = len as usize;
        offset += 1;
        if offset + l > pkt.len() {
            return Err(DiscoveryError::Dns("truncated DNS label".into()));
        }
        labels.push(String::from_utf8_lossy(&pkt[offset..offset + l]).into_owned());
        offset += l;
    }

    Ok((labels.join("."), end_offset))
}

/// Build an mDNS PTR query packet for `_nearlane._udp.local.`.
pub fn encode_mdns_query() -> Vec<u8> {
    let mut pkt = Vec::with_capacity(64);
    pkt.extend_from_slice(&[
        0, 0, // ID = 0
        0, 0, // Flags = standard query
        0, 1, // QDCOUNT = 1
        0, 0, // ANCOUNT = 0
        0, 0, // NSCOUNT = 0
        0, 0, // ARCOUNT = 0
    ]);
    write_dns_name(SERVICE_FULL_NAME, &mut pkt);
    pkt.extend_from_slice(&TYPE_PTR.to_be_bytes());
    pkt.extend_from_slice(&CLASS_IN.to_be_bytes());
    pkt
}

/// Build an mDNS response packet advertising PTR + SRV + TXT + A/AAAA records.
pub fn encode_mdns_announcement(
    instance_label: &str,
    port: u16,
    txt_entries: &[String],
    ips: &[IpAddr],
    ttl_secs: u32,
) -> Vec<u8> {
    let instance_fqdn = format!("{instance_label}.{SERVICE_FULL_NAME}");
    let host_fqdn = format!("{instance_label}.local");

    let answer_count = 3u16 + ips.len().min(8) as u16;
    let mut pkt = Vec::with_capacity(256);
    pkt.extend_from_slice(&[
        0, 0, // ID = 0
        0x84, 0x00, // QR=1, AA=1 (authoritative response)
        0, 0, // QDCOUNT = 0
    ]);
    pkt.extend_from_slice(&answer_count.to_be_bytes());
    pkt.extend_from_slice(&[0, 0, 0, 0]);

    // 1. PTR: _nearlane._udp.local -> <instance>._nearlane._udp.local
    write_dns_name(SERVICE_FULL_NAME, &mut pkt);
    pkt.extend_from_slice(&TYPE_PTR.to_be_bytes());
    pkt.extend_from_slice(&CLASS_IN.to_be_bytes());
    pkt.extend_from_slice(&ttl_secs.to_be_bytes());
    let mut rdata = Vec::new();
    write_dns_name(&instance_fqdn, &mut rdata);
    pkt.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
    pkt.extend_from_slice(&rdata);

    // 2. SRV: <instance>._nearlane._udp.local -> priority=0, weight=0, port, target=<host>.local
    write_dns_name(&instance_fqdn, &mut pkt);
    pkt.extend_from_slice(&TYPE_SRV.to_be_bytes());
    pkt.extend_from_slice(&CLASS_IN.to_be_bytes());
    pkt.extend_from_slice(&ttl_secs.to_be_bytes());
    let mut srv_rdata = Vec::new();
    srv_rdata.extend_from_slice(&0u16.to_be_bytes());
    srv_rdata.extend_from_slice(&0u16.to_be_bytes());
    srv_rdata.extend_from_slice(&port.to_be_bytes());
    write_dns_name(&host_fqdn, &mut srv_rdata);
    pkt.extend_from_slice(&(srv_rdata.len() as u16).to_be_bytes());
    pkt.extend_from_slice(&srv_rdata);

    // 3. TXT: <instance>._nearlane._udp.local
    write_dns_name(&instance_fqdn, &mut pkt);
    pkt.extend_from_slice(&TYPE_TXT.to_be_bytes());
    pkt.extend_from_slice(&CLASS_IN.to_be_bytes());
    pkt.extend_from_slice(&ttl_secs.to_be_bytes());
    let mut txt_rdata = Vec::new();
    for entry in txt_entries {
        let bytes = entry.as_bytes();
        let len = bytes.len().min(255);
        txt_rdata.push(len as u8);
        txt_rdata.extend_from_slice(&bytes[..len]);
    }
    pkt.extend_from_slice(&(txt_rdata.len() as u16).to_be_bytes());
    pkt.extend_from_slice(&txt_rdata);

    // 4. A / AAAA records for <host>.local
    for ip in ips.iter().take(8) {
        write_dns_name(&host_fqdn, &mut pkt);
        match ip {
            IpAddr::V4(v4) => {
                pkt.extend_from_slice(&TYPE_A.to_be_bytes());
                pkt.extend_from_slice(&CLASS_IN.to_be_bytes());
                pkt.extend_from_slice(&ttl_secs.to_be_bytes());
                pkt.extend_from_slice(&4u16.to_be_bytes());
                pkt.extend_from_slice(&v4.octets());
            }
            IpAddr::V6(v6) => {
                pkt.extend_from_slice(&TYPE_AAAA.to_be_bytes());
                pkt.extend_from_slice(&CLASS_IN.to_be_bytes());
                pkt.extend_from_slice(&ttl_secs.to_be_bytes());
                pkt.extend_from_slice(&16u16.to_be_bytes());
                pkt.extend_from_slice(&v6.octets());
            }
        }
    }

    pkt
}

/// Parse an mDNS response packet and extract a `DiscoveredPeer` if it advertises `_nearlane._udp.local`.
pub fn parse_mdns_response(
    pkt: &[u8],
    src_ip: IpAddr,
    roster: &FleetRoster,
    now_unix_secs: u64,
) -> Result<Option<DiscoveredPeer>, DiscoveryError> {
    if pkt.len() < 12 {
        return Ok(None);
    }
    let flags = u16::from_be_bytes([pkt[2], pkt[3]]);
    let is_response = (flags & 0x8000) != 0;
    if !is_response {
        return Ok(None);
    }
    let qdcount = u16::from_be_bytes([pkt[4], pkt[5]]) as usize;
    let ancount = u16::from_be_bytes([pkt[6], pkt[7]]) as usize;
    let nscount = u16::from_be_bytes([pkt[8], pkt[9]]) as usize;
    let arcount = u16::from_be_bytes([pkt[10], pkt[11]]) as usize;

    let mut off = 12;
    for _ in 0..qdcount {
        let (_, next) = read_dns_name(pkt, off)?;
        if next + 4 > pkt.len() {
            return Err(DiscoveryError::Dns("truncated question".into()));
        }
        off = next + 4;
    }

    let mut instance_name: Option<String> = None;
    let mut port: Option<u16> = None;
    let mut txt_map: HashMap<String, String> = HashMap::new();
    let mut ips: Vec<IpAddr> = Vec::new();

    let total_rrs = ancount + nscount + arcount;
    for _ in 0..total_rrs {
        if off >= pkt.len() {
            break;
        }
        let (rr_name, next) = read_dns_name(pkt, off)?;
        if next + 10 > pkt.len() {
            return Err(DiscoveryError::Dns("truncated RR header".into()));
        }
        let rr_type = u16::from_be_bytes([pkt[next], pkt[next + 1]]);
        let rdlen = u16::from_be_bytes([pkt[next + 8], pkt[next + 9]]) as usize;
        let rdata_start = next + 10;
        let rdata_end = rdata_start + rdlen;
        if rdata_end > pkt.len() {
            return Err(DiscoveryError::Dns("truncated RR rdata".into()));
        }

        match rr_type {
            TYPE_PTR if rr_name.eq_ignore_ascii_case(SERVICE_FULL_NAME) => {
                let (ptr_target, _) = read_dns_name(pkt, rdata_start)?;
                instance_name = Some(ptr_target);
            }
            TYPE_SRV if rr_name.to_ascii_lowercase().ends_with(SERVICE_FULL_NAME) => {
                if rdlen >= 6 {
                    port = Some(u16::from_be_bytes([
                        pkt[rdata_start + 4],
                        pkt[rdata_start + 5],
                    ]));
                    if instance_name.is_none() {
                        instance_name = Some(rr_name);
                    }
                }
            }
            TYPE_TXT if rr_name.to_ascii_lowercase().ends_with(SERVICE_FULL_NAME) => {
                let mut t = rdata_start;
                while t < rdata_end {
                    let l = pkt[t] as usize;
                    t += 1;
                    if t + l > rdata_end {
                        break;
                    }
                    let kv = String::from_utf8_lossy(&pkt[t..t + l]);
                    if let Some((k, v)) = kv.split_once('=') {
                        txt_map.insert(k.to_string(), v.to_string());
                    }
                    t += l;
                }
            }
            TYPE_A if rdlen == 4 => {
                let ip = Ipv4Addr::new(
                    pkt[rdata_start],
                    pkt[rdata_start + 1],
                    pkt[rdata_start + 2],
                    pkt[rdata_start + 3],
                );
                if crate::is_local_or_private_ip(IpAddr::V4(ip)) {
                    ips.push(IpAddr::V4(ip));
                }
            }
            TYPE_AAAA if rdlen == 16 => {
                let mut oct = [0u8; 16];
                oct.copy_from_slice(&pkt[rdata_start..rdata_end]);
                let ip = IpAddr::V6(std::net::Ipv6Addr::from(oct));
                if crate::is_local_or_private_ip(ip) {
                    ips.push(ip);
                }
            }
            _ => {}
        }
        off = rdata_end;
    }

    let (Some(inst), Some(port)) = (instance_name, port) else {
        return Ok(None);
    };

    if ips.is_empty() && crate::is_local_or_private_ip(src_ip) {
        ips.push(src_ip);
    }
    // Prefer IPv4 over global/ULA IPv6, and deprioritize unscoped fe80:: link-local IPv6
    ips.sort_by_key(|ip| match ip {
        IpAddr::V4(_) => 0u8,
        IpAddr::V6(v6) if (v6.segments()[0] & 0xffc0) == 0xfe80 => 2u8,
        IpAddr::V6(_) => 1u8,
    });
    ips.dedup();
    // Drop unscoped fe80:: link-local IPv6 when a directly dialable IPv4/ULA address is present
    let has_non_link_local = ips.iter().any(|ip| match ip {
        IpAddr::V4(_) => true,
        IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) != 0xfe80,
    });
    if has_non_link_local {
        ips.retain(|ip| match ip {
            IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) != 0xfe80,
            IpAddr::V4(_) => true,
        });
    }
    let addresses: Vec<SocketAddr> = ips.into_iter().map(|ip| SocketAddr::new(ip, port)).collect();
    if addresses.is_empty() {
        return Ok(None);
    }

    let mode = txt_map.get("mode").map(String::as_str).unwrap_or("e");
    let (device_name, is_fleet_hint, guest_id_hex) = match mode {
        "f" => {
            // Fleet-only mode: accept ONLY if rotating HMAC tag matches our Fleet presence key!
            let Some(tag_hex) = txt_map.get("tag") else {
                return Ok(None);
            };
            let Ok(bytes) = hex::decode(tag_hex) else {
                return Ok(None);
            };
            if bytes.len() != 8 {
                return Ok(None);
            }
            let mut tag = [0u8; 8];
            tag.copy_from_slice(&bytes);
            if !roster.matches_fleet_discovery_tag(&tag, now_unix_secs) {
                return Ok(None);
            }
            (None, true, None)
        }
        _ => (
            txt_map.get("name").cloned(),
            false,
            txt_map.get("gid").cloned(),
        ),
    };

    Ok(Some(DiscoveredPeer {
        instance_id: inst,
        device_name,
        is_fleet_hint,
        known_spki_hash: None,
        guest_id_hex,
        addresses,
        last_seen_ms: (now_unix_secs as i64) * 1000,
    }))
}

/// Return true if `pkt` is an mDNS standard query (QR=0) asking for `_nearlane._udp.local`.
fn is_nearlane_mdns_query(pkt: &[u8]) -> bool {
    if pkt.len() < 12 {
        return false;
    }
    let flags = u16::from_be_bytes([pkt[2], pkt[3]]);
    if (flags & 0x8000) != 0 {
        return false;
    }
    let qdcount = u16::from_be_bytes([pkt[4], pkt[5]]) as usize;
    let mut off = 12;
    for _ in 0..qdcount.min(8) {
        let Ok((qname, next)) = read_dns_name(pkt, off) else {
            return false;
        };
        if next + 4 > pkt.len() {
            return false;
        }
        let low = qname.to_ascii_lowercase();
        if low == SERVICE_FULL_NAME || low.ends_with(SERVICE_FULL_NAME) || low == "_services._dns-sd._udp.local" {
            return true;
        }
        off = next + 4;
    }
    false
}

/// Send an mDNS datagram out every eligible local IPv4 interface so active VPN/utun default
/// routes never swallow LAN multicast packets.
fn send_multicast_all_ifaces(pkt: &[u8], fallback_sock: &UdpSocket, allow_vpn: bool, allow_vm: bool) {
    let mcast_dest = SocketAddr::V4(SocketAddrV4::new(MDNS_V4_ADDR, MDNS_PORT));
    let ifaces = crate::eligible_interfaces(crate::InterfaceFilter {
        allow_vpn,
        allow_vm,
        include_loopback: false,
    });
    let mut sent_any = false;
    for iface in &ifaces {
        if let IpAddr::V4(v4) = iface.ip {
            if let Ok(s) = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)) {
                let _ = s.set_reuse_address(true);
                let _ = s.set_multicast_ttl_v4(255);
                let _ = s.set_multicast_loop_v4(true);
                if s.set_multicast_if_v4(&v4).is_ok() {
                    let _ = s.bind(&SocketAddrV4::new(v4, 0).into());
                    if s.send_to(pkt, &mcast_dest.into()).is_ok() {
                        sent_any = true;
                    }
                }
            }
        }
    }
    if !sent_any {
        let _ = fallback_sock.try_send_to(pkt, mcast_dest);
    }
}

/// Live mDNS service handle that runs in the background and maintains a peer table.
pub struct MdnsService {
    peers: Arc<RwLock<HashMap<String, DiscoveredPeer>>>,
    shutdown_tx: watch::Sender<bool>,
}

impl MdnsService {
    /// Start the mDNS responder & browser on `224.0.0.251:5353`.
    pub fn start(
        instance_label: String,
        config: Arc<RwLock<DiscoveryConfig>>,
        roster: Arc<RwLock<FleetRoster>>,
        guest_mgr: Arc<GuestIdentityManager>,
    ) -> Result<Self, DiscoveryError> {
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        socket.set_reuse_address(true)?;
        #[cfg(unix)]
        {
            let _ = socket.set_reuse_port(true);
        }
        socket.set_nonblocking(true)?;
        socket.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, MDNS_PORT).into())?;
        // Join local multicast group on every eligible IPv4 interface + default (zero public egress)
        let init_cfg = config.read().clone();
        let mut joined_any = false;
        for iface in crate::eligible_interfaces(crate::InterfaceFilter {
            allow_vpn: init_cfg.allow_vpn,
            allow_vm: init_cfg.allow_vm,
            include_loopback: false,
        }) {
            if let IpAddr::V4(v4) = iface.ip {
                if socket.join_multicast_v4(&MDNS_V4_ADDR, &v4).is_ok() {
                    joined_any = true;
                }
            }
        }
        if !joined_any {
            let _ = socket.join_multicast_v4(&MDNS_V4_ADDR, &Ipv4Addr::UNSPECIFIED);
        }
        let _ = socket.set_multicast_ttl_v4(255);
        let _ = socket.set_multicast_loop_v4(true);

        let std_sock: std::net::UdpSocket = socket.into();
        let udp = Arc::new(UdpSocket::from_std(std_sock)?);

        let peers: Arc<RwLock<HashMap<String, DiscoveredPeer>>> =
            Arc::new(RwLock::new(HashMap::new()));
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);

        let peers_bg = Arc::clone(&peers);
        let udp_bg = Arc::clone(&udp);
        let self_instance_fqdn = format!("{instance_label}.{SERVICE_FULL_NAME}");

        tokio::spawn(async move {
            let query = encode_mdns_query();

            let build_and_send_announce = |udp_ref: &UdpSocket| {
                let now_secs = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                let cfg = config.read().clone();
                let txt_opt = {
                    let r = roster.read();
                    build_txt_records(&cfg, &r, &guest_mgr, now_secs)
                };
                if let Some(txt) = txt_opt {
                    let ips: Vec<IpAddr> = crate::eligible_interfaces(crate::InterfaceFilter {
                        allow_vpn: cfg.allow_vpn,
                        allow_vm: cfg.allow_vm,
                        include_loopback: false,
                    })
                    .into_iter()
                    .map(|i| i.ip)
                    .collect();
                    let pkt = encode_mdns_announcement(&instance_label, cfg.quic_port, &txt, &ips, 120);
                    send_multicast_all_ifaces(&pkt, udp_ref, cfg.allow_vpn, cfg.allow_vm);
                }
                send_multicast_all_ifaces(&query, udp_ref, cfg.allow_vpn, cfg.allow_vm);
            };

            // Fast startup burst so macOS/Android/iOS see each other within 1 second
            build_and_send_announce(&udp_bg);

            let mut announce_interval = tokio::time::interval(Duration::from_secs(5));
            announce_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut buf = vec![0u8; 4096];

            loop {
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    _ = announce_interval.tick() => {
                        let now_secs = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs();
                        build_and_send_announce(&udp_bg);

                        // Evict stale peers (> 90s unseen)
                        let cutoff = ((now_secs as i64) - 90) * 1000;
                        peers_bg.write().retain(|_, p| p.last_seen_ms >= cutoff);
                    }
                    recv = udp_bg.recv_from(&mut buf) => {
                        match recv {
                            Ok((n, src)) => {
                                if is_nearlane_mdns_query(&buf[..n]) {
                                    // Immediately reply to incoming PTR discovery queries
                                    let now_secs = SystemTime::now()
                                        .duration_since(UNIX_EPOCH)
                                        .unwrap_or_default()
                                        .as_secs();
                                    let cfg = config.read().clone();
                                    let txt_opt = {
                                        let r = roster.read();
                                        build_txt_records(&cfg, &r, &guest_mgr, now_secs)
                                    };
                                    if let Some(txt) = txt_opt {
                                        let ips: Vec<IpAddr> = crate::eligible_interfaces(crate::InterfaceFilter {
                                            allow_vpn: cfg.allow_vpn,
                                            allow_vm: cfg.allow_vm,
                                            include_loopback: false,
                                        })
                                        .into_iter()
                                        .map(|i| i.ip)
                                        .collect();
                                        let pkt = encode_mdns_announcement(&instance_label, cfg.quic_port, &txt, &ips, 120);
                                        send_multicast_all_ifaces(&pkt, &udp_bg, cfg.allow_vpn, cfg.allow_vm);
                                    }
                                    continue;
                                }

                                let now_secs = SystemTime::now()
                                    .duration_since(UNIX_EPOCH)
                                    .unwrap_or_default()
                                    .as_secs();
                                let parsed = {
                                    let r = roster.read();
                                    parse_mdns_response(&buf[..n], src.ip(), &r, now_secs)
                                };
                                match parsed {
                                    Ok(Some(peer)) => {
                                        // 1) Never discover ourselves (even if OS NsdManager/Bonjour advertises a secondary alias)
                                        let cfg_now = config.read().clone();
                                        let local_ips: Vec<IpAddr> = crate::eligible_interfaces(crate::InterfaceFilter {
                                            allow_vpn: true,
                                            allow_vm: true,
                                            include_loopback: true,
                                        })
                                        .into_iter()
                                        .map(|i| i.ip)
                                        .collect();
                                        let my_gid = guest_mgr.current().device_id().short_display();
                                        let is_self_instance = peer.instance_id.eq_ignore_ascii_case(&self_instance_fqdn);
                                        let is_self_gid = peer.guest_id_hex.as_deref() == Some(my_gid.as_str());
                                        let is_self_addr = peer.addresses.iter().any(|a| {
                                            a.port() == cfg_now.quic_port
                                                && (local_ips.contains(&a.ip()) || a.ip().is_loopback())
                                        });
                                        if is_self_instance || is_self_gid || is_self_addr {
                                            continue;
                                        }

                                        // 2) Deduplicate same physical device advertised via both Rust mDNS & OS NsdManager/Bonjour
                                        let peer_port = peer.addresses.first().map(|a| a.port()).unwrap_or(0);
                                        let dedup_key = if let Some(ref name) = peer.device_name {
                                            format!("name:{}:{peer_port}", name.to_ascii_lowercase())
                                        } else if let Some(ref gid) = peer.guest_id_hex {
                                            format!("gid:{gid}")
                                        } else {
                                            peer.instance_id.to_ascii_lowercase()
                                        };

                                        debug!(instance = %peer.instance_id, key = %dedup_key, fleet = peer.is_fleet_hint, "discovered peer via mDNS");
                                        let mut map = peers_bg.write();
                                        let matched_key = if map.contains_key(&dedup_key) {
                                            Some(dedup_key.clone())
                                        } else {
                                            map.iter()
                                                .find(|(_, ex)| {
                                                    let same_gid = peer.guest_id_hex.is_some()
                                                        && ex.guest_id_hex == peer.guest_id_hex;
                                                    let same_name_port = peer.device_name.is_some()
                                                        && ex.device_name.as_deref().map(str::to_ascii_lowercase)
                                                            == peer.device_name.as_deref().map(str::to_ascii_lowercase)
                                                        && ex.addresses.first().map(|a| a.port()) == Some(peer_port);
                                                    same_gid || same_name_port
                                                })
                                                .map(|(k, _)| k.clone())
                                        };
                                        if let Some(existing) = matched_key.and_then(|k| map.get_mut(&k)) {
                                            existing.last_seen_ms = peer.last_seen_ms;
                                            if existing.device_name.is_none() {
                                                existing.device_name = peer.device_name;
                                            }
                                            if peer.is_fleet_hint {
                                                existing.is_fleet_hint = true;
                                            }
                                            for addr in peer.addresses {
                                                if !existing.addresses.contains(&addr) {
                                                    existing.addresses.push(addr);
                                                }
                                            }
                                            // Always keep dialable IPv4 first and strip unscoped fe80:: when IPv4 exists
                                            existing.addresses.sort_by_key(|a| match a.ip() {
                                                IpAddr::V4(_) => 0u8,
                                                IpAddr::V6(v6) if (v6.segments()[0] & 0xffc0) == 0xfe80 => 2u8,
                                                IpAddr::V6(_) => 1u8,
                                            });
                                            let has_v4_or_ula = existing.addresses.iter().any(|a| match a.ip() {
                                                IpAddr::V4(_) => true,
                                                IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) != 0xfe80,
                                            });
                                            if has_v4_or_ula {
                                                existing.addresses.retain(|a| match a.ip() {
                                                    IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) != 0xfe80,
                                                    IpAddr::V4(_) => true,
                                                });
                                            }
                                        } else {
                                            map.insert(dedup_key, peer);
                                        }
                                    }
                                    Err(e) => trace!("ignoring malformed mDNS packet: {e}"),
                                    _ => {}
                                }
                            }
                            Err(e) => {
                                warn!("mDNS recv error: {e}");
                                tokio::time::sleep(Duration::from_millis(200)).await;
                            }
                        }
                    }
                }
            }
        });

        Ok(Self { peers, shutdown_tx })
    }

    pub fn snapshot(&self) -> Vec<DiscoveredPeer> {
        self.peers.read().values().cloned().collect()
    }

    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }
}

impl Drop for MdnsService {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nearlane_identity::{KeyStorageKind, SoftwareIdentityKey};

    #[test]
    fn fleet_only_hides_device_name_and_matches_only_same_fleet() {
        let alice = SoftwareIdentityKey::generate(KeyStorageKind::EphemeralMemory);
        let stranger = SoftwareIdentityKey::generate(KeyStorageKind::EphemeralMemory);
        let alice_roster = FleetRoster::init_new(&alice, "Alice Secret Laptop".into()).unwrap();
        let stranger_roster = FleetRoster::init_new(&stranger, "Stranger".into()).unwrap();
        let guest = GuestIdentityManager::new();

        let cfg = DiscoveryConfig {
            visibility: VisibilityMode::FleetOnly,
            device_name: "Alice Secret Laptop".into(),
            quic_port: 53318,
            ..Default::default()
        };

        let now = 1_765_000_000u64;
        let txt = build_txt_records(&cfg, &alice_roster, &guest, now).unwrap();
        // Device name MUST NOT appear anywhere in TXT records!
        assert!(txt.iter().all(|s| !s.contains("Alice")));

        let pkt = encode_mdns_announcement(
            "nl-test",
            53318,
            &txt,
            &["192.168.1.42".parse().unwrap()],
            120,
        );

        // Same Fleet recognizes it
        let peer = parse_mdns_response(&pkt, "192.168.1.42".parse().unwrap(), &alice_roster, now)
            .unwrap()
            .expect("fleet peer recognized");
        assert!(peer.is_fleet_hint);
        assert!(peer.device_name.is_none());
        assert_eq!(peer.addresses[0], "192.168.1.42:53318".parse().unwrap());

        // Stranger does NOT recognize it
        let unknown =
            parse_mdns_response(&pkt, "192.168.1.42".parse().unwrap(), &stranger_roster, now)
                .unwrap();
        assert!(unknown.is_none());
    }

    #[test]
    fn stealth_mode_emits_nothing() {
        let alice = SoftwareIdentityKey::generate(KeyStorageKind::EphemeralMemory);
        let roster = FleetRoster::init_new(&alice, "Stealth".into()).unwrap();
        let guest = GuestIdentityManager::new();
        let cfg = DiscoveryConfig {
            visibility: VisibilityMode::Stealth,
            ..Default::default()
        };
        assert!(build_txt_records(&cfg, &roster, &guest, 1_765_000_000).is_none());
    }
}
