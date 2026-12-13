//! Receiver-Side Delivery Root Whitelist, Type Routing Rules, Quarantine Exemption Policy,
//! and Guest Rate Limiting / Blocklist (§6.3, §6.7).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use nearlane_identity::SpkiHash;
use nearlane_storage::{ConflictPolicy, SecurityMetadataPolicy, StorageTargetMode};
use serde::{Deserialize, Serialize};

/// Max pending Guest requests per peer (§6.7).
pub const MAX_PENDING_GUEST_PER_PEER: usize = 3;
/// Auto-decline timeout for unhandled Guest requests: 60 seconds (§6.7).
pub const GUEST_OFFER_TIMEOUT: Duration = Duration::from_secs(60);

/// A whitelisted receiver delivery root folder (§6.7 A3 mitigation).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeliveryRoot {
    pub id: String,
    pub path: PathBuf,
    /// Opt-in Drop-Folder Overwrite Mode (desktop only; replaces via system Trash §6.7).
    pub allow_overwrite_via_trash: bool,
    pub target_mode: StorageTargetMode,
}

/// Receiver-side routing rule evaluated strictly on the receiving device (§6.7).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TypeRoutingRule {
    /// Lowercase extensions without dot (e.g. `["jpg", "png", "heic"]`).
    pub extensions: Vec<String>,
    /// ID of one of the whitelisted `DeliveryRoot` entries.
    pub target_root_id: String,
}

/// Per-Fleet-device security overrides (§6.7).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetPeerOverride {
    /// Whether quarantine can be omitted for NON-executable files (executables ALWAYS quarantined!).
    pub exempt_non_exec_quarantine: bool,
    /// Linux-specific: whether to preserve user executable bit from this Fleet device (default false on Linux).
    pub preserve_exec_bit: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReceiverPolicyConfig {
    pub default_root: PathBuf,
    pub delivery_roots: Vec<DeliveryRoot>,
    pub type_routing_rules: Vec<TypeRoutingRule>,
    pub fleet_overrides: HashMap<String, FleetPeerOverride>,
}

impl Default for ReceiverPolicyConfig {
    fn default() -> Self {
        let default_root = default_platform_download_dir();
        let default_entry = DeliveryRoot {
            id: "default".into(),
            path: default_root.clone(),
            allow_overwrite_via_trash: false,
            target_mode: StorageTargetMode::NativeAtomic,
        };
        Self {
            default_root,
            delivery_roots: vec![default_entry],
            type_routing_rules: Vec::new(),
            fleet_overrides: HashMap::new(),
        }
    }
}

/// Default platform destination directory (`<Downloads>/Nearlane/` on desktop per §6.3).
/// Folder name `Nearlane` is NEVER localized (§10.6 #4).
pub fn default_platform_download_dir() -> PathBuf {
    dirs::download_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Nearlane")
}

impl ReceiverPolicyConfig {
    /// Resolve destination root & conflict policy for an incoming transfer.
    ///
    /// - Guest transfers ALWAYS land in `default_root` with `AutoRename` (§1.4, §6.3).
    /// - Fleet transfers evaluate receiver-side `type_routing_rules` against whitelisted `delivery_roots` (§6.7).
    pub fn resolve_destination(
        &self,
        is_fleet: bool,
        top_level_names: &[String],
    ) -> (PathBuf, ConflictPolicy, StorageTargetMode) {
        if !is_fleet {
            return (
                self.default_root.clone(),
                ConflictPolicy::AutoRename,
                StorageTargetMode::NativeAtomic,
            );
        }

        // Check receiver-side type routing rules if top-level files match a configured rule
        if let Some(first_name) = top_level_names.first() {
            if let Some(ext) = Path::new(first_name)
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
            {
                for rule in &self.type_routing_rules {
                    if rule.extensions.iter().any(|r| r.eq_ignore_ascii_case(&ext)) {
                        if let Some(root) = self
                            .delivery_roots
                            .iter()
                            .find(|d| d.id == rule.target_root_id)
                        {
                            let conflict = if root.allow_overwrite_via_trash {
                                ConflictPolicy::OverwriteViaTrash
                            } else {
                                ConflictPolicy::AutoRename
                            };
                            return (root.path.clone(), conflict, root.target_mode);
                        }
                    }
                }
            }
        }

        if let Some(first_root) = self.delivery_roots.first() {
            let conflict = if first_root.allow_overwrite_via_trash {
                ConflictPolicy::OverwriteViaTrash
            } else {
                ConflictPolicy::AutoRename
            };
            (first_root.path.clone(), conflict, first_root.target_mode)
        } else {
            (
                self.default_root.clone(),
                ConflictPolicy::AutoRename,
                StorageTargetMode::NativeAtomic,
            )
        }
    }

    /// Build `SecurityMetadataPolicy` for a given peer (§6.5, §6.7).
    pub fn security_policy_for_peer(&self, is_fleet: bool, peer_spki: &SpkiHash) -> SecurityMetadataPolicy {
        if !is_fleet {
            return SecurityMetadataPolicy::guest();
        }
        let mut pol = SecurityMetadataPolicy::fleet_default();
        if let Some(ov) = self.fleet_overrides.get(&peer_spki.to_hex()) {
            pol.attach_quarantine = !ov.exempt_non_exec_quarantine;
            pol.preserve_fleet_exec_bit = ov.preserve_exec_bit;
        }
        pol
    }
}

/// Guest rate limiter & blocklist enforcing §6.7:
/// - Max 3 pending offers per peer
/// - 60-second expiry
/// - Permanent peer blocklist
#[derive(Debug, Default)]
pub struct GuestGatekeeper {
    blocked: HashSet<SpkiHash>,
    pending_by_peer: HashMap<SpkiHash, Vec<Instant>>,
}

impl GuestGatekeeper {
    pub fn new(blocked: impl IntoIterator<Item = SpkiHash>) -> Self {
        Self {
            blocked: blocked.into_iter().collect(),
            pending_by_peer: HashMap::new(),
        }
    }

    pub fn block_peer(&mut self, peer: SpkiHash) {
        self.blocked.insert(peer);
    }

    pub fn unblock_peer(&mut self, peer: &SpkiHash) {
        self.blocked.remove(peer);
    }

    pub fn is_blocked(&self, peer: &SpkiHash) -> bool {
        self.blocked.contains(peer)
    }

    pub fn blocked_list(&self) -> Vec<SpkiHash> {
        self.blocked.iter().copied().collect()
    }

    /// Attempt to admit a new Guest offer; returns verdict code error if blocked or rate-limited.
    pub fn try_admit_offer(&mut self, peer: SpkiHash) -> Result<(), u16> {
        if self.blocked.contains(&peer) {
            return Err(nearlane_proto::verdict_code::BLOCKED);
        }
        let now = Instant::now();
        let entry = self.pending_by_peer.entry(peer).or_default();
        entry.retain(|t| now.duration_since(*t) < GUEST_OFFER_TIMEOUT);
        if entry.len() >= MAX_PENDING_GUEST_PER_PEER {
            return Err(nearlane_proto::verdict_code::RATE_LIMITED);
        }
        entry.push(now);
        Ok(())
    }

    /// Release one pending slot after an offer is accepted, declined, or timed out.
    pub fn release_offer(&mut self, peer: &SpkiHash) {
        if let Some(list) = self.pending_by_peer.get_mut(peer) {
            if !list.is_empty() {
                list.remove(0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guest_rate_limit_max_three_and_blocklist() {
        let mut gate = GuestGatekeeper::default();
        let p = SpkiHash([7u8; 32]);
        assert!(gate.try_admit_offer(p).is_ok());
        assert!(gate.try_admit_offer(p).is_ok());
        assert!(gate.try_admit_offer(p).is_ok());
        assert_eq!(
            gate.try_admit_offer(p),
            Err(nearlane_proto::verdict_code::RATE_LIMITED)
        );
        gate.release_offer(&p);
        assert!(gate.try_admit_offer(p).is_ok());

        gate.block_peer(p);
        assert_eq!(
            gate.try_admit_offer(p),
            Err(nearlane_proto::verdict_code::BLOCKED)
        );
    }
}
