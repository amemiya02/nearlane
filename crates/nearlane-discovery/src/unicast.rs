//! L2 Unicast Probe Cache bound to `NetworkFingerprint` (§5.2).
//!
//! Only returns cached Fleet peer addresses when the current network fingerprint matches,
//! keeping completely silent on unfamiliar networks to avoid probing unrelated hosts.

use std::collections::HashMap;
use std::net::SocketAddr;

use nearlane_identity::SpkiHash;
use serde::{Deserialize, Serialize};

/// Network fingerprint binding cached peer addresses to a specific LAN (§5.2).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct NetworkFingerprint {
    pub gateway_mac: Option<String>,
    pub ssid: Option<String>,
}

impl NetworkFingerprint {
    pub fn is_identified(&self) -> bool {
        self.gateway_mac.is_some() || self.ssid.is_some()
    }

    pub fn cache_key(&self) -> String {
        format!(
            "{}|{}",
            self.gateway_mac.as_deref().unwrap_or(""),
            self.ssid.as_deref().unwrap_or("")
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedFleetEndpoint {
    pub spki_hash: SpkiHash,
    pub addresses: Vec<SocketAddr>,
    pub last_verified_ms: i64,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct UnicastProbeCache {
    entries: HashMap<String, HashMap<SpkiHash, CachedFleetEndpoint>>,
}

impl UnicastProbeCache {
    pub fn record(
        &mut self,
        fingerprint: NetworkFingerprint,
        spki_hash: SpkiHash,
        addresses: Vec<SocketAddr>,
        now_ms: i64,
    ) {
        if !fingerprint.is_identified() {
            return;
        }
        let local_addrs: Vec<SocketAddr> = addresses
            .into_iter()
            .filter(|a| crate::is_local_or_private_ip(a.ip()))
            .collect();
        if local_addrs.is_empty() {
            return;
        }
        self.entries.entry(fingerprint.cache_key()).or_default().insert(
            spki_hash,
            CachedFleetEndpoint {
                spki_hash,
                addresses: local_addrs,
                last_verified_ms: now_ms,
            },
        );
    }

    /// Return Fleet peers eligible for L2 unicast probing ONLY if `current_network` matches.
    pub fn probe_candidates(&self, current_network: &NetworkFingerprint) -> Vec<CachedFleetEndpoint> {
        if !current_network.is_identified() {
            return Vec::new();
        }
        self.entries
            .get(&current_network.cache_key())
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default()
    }

    pub fn remove_peer(&mut self, spki_hash: &SpkiHash) {
        for map in self.entries.values_mut() {
            map.remove(spki_hash);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silent_on_unfamiliar_network() {
        let mut cache = UnicastProbeCache::default();
        let home = NetworkFingerprint {
            gateway_mac: Some("aa:bb:cc:dd:ee:ff".into()),
            ssid: Some("HomeWiFi".into()),
        };
        let cafe = NetworkFingerprint {
            gateway_mac: Some("11:22:33:44:55:66".into()),
            ssid: Some("CafeGuest".into()),
        };
        let peer = SpkiHash([9u8; 32]);
        cache.record(
            home.clone(),
            peer,
            vec![
                "192.168.1.20:53318".parse().unwrap(),
                "8.8.8.8:53318".parse().unwrap(), // public IP filtered out!
            ],
            1000,
        );

        let home_candidates = cache.probe_candidates(&home);
        assert_eq!(home_candidates.len(), 1);
        assert_eq!(home_candidates[0].addresses.len(), 1);
        assert_eq!(
            home_candidates[0].addresses[0],
            "192.168.1.20:53318".parse().unwrap()
        );

        // On cafe network: zero probes!
        assert!(cache.probe_candidates(&cafe).is_empty());
    }
}
