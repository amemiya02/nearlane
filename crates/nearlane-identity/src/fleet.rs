//! Signed Fleet Roster, Revocation Tombstones, and Rotating Presence Key (§5.1).

use std::collections::{HashMap, HashSet};

use nearlane_proto::{PresenceKeyUpdate, RosterEntryWire, RosterUpdate, TombstoneWire};
use rand::RngCore;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};

use crate::keys::{
    IdentityError, IdentitySigner, SpkiHash, now_unix_ms, verify_ecdsa_sha256,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetMember {
    pub spki_der: Vec<u8>,
    pub spki_hash: SpkiHash,
    pub device_name: String,
    pub introducer_spki_hash: SpkiHash,
    pub signature: Vec<u8>,
    pub added_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevocationTombstone {
    pub target_spki_hash: SpkiHash,
    pub revoker_spki_hash: SpkiHash,
    pub signature: Vec<u8>,
    pub revoked_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresenceKey {
    pub version: u64,
    pub key: [u8; 32],
    pub issuer_spki_hash: SpkiHash,
    pub signature: Vec<u8>,
}

/// Transition-safe Fleet presence key state: broadcast `current`, recognize `current` and `previous` (§5.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresenceKeyState {
    pub current: PresenceKey,
    pub previous: Option<PresenceKey>,
}

/// Events produced when merging a peer's `RosterUpdate` — surfaced as visible notifications (§5.1 A3).
#[derive(Debug, Clone, Default)]
pub struct RosterMergeDiff {
    pub added_members: Vec<FleetMember>,
    pub revoked_hashes: Vec<SpkiHash>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetRoster {
    pub local_spki_hash: SpkiHash,
    pub members: HashMap<SpkiHash, FleetMember>,
    pub tombstones: HashMap<SpkiHash, RevocationTombstone>,
    pub presence_keys: PresenceKeyState,
}

fn roster_entry_sign_payload(
    spki_der: &[u8],
    device_name: &str,
    introducer: &SpkiHash,
    added_at_ms: i64,
) -> Vec<u8> {
    let mut buf = Vec::with_capacity(64 + spki_der.len() + device_name.len());
    buf.extend_from_slice(b"nearlane-roster-add-v1\0");
    buf.extend_from_slice(&(spki_der.len() as u32).to_le_bytes());
    buf.extend_from_slice(spki_der);
    buf.extend_from_slice(&(device_name.len() as u32).to_le_bytes());
    buf.extend_from_slice(device_name.as_bytes());
    buf.extend_from_slice(&introducer.0);
    buf.extend_from_slice(&added_at_ms.to_le_bytes());
    buf
}

fn tombstone_sign_payload(
    target: &SpkiHash,
    revoker: &SpkiHash,
    revoked_at_ms: i64,
) -> Vec<u8> {
    let mut buf = Vec::with_capacity(96);
    buf.extend_from_slice(b"nearlane-roster-revoke-v1\0");
    buf.extend_from_slice(&target.0);
    buf.extend_from_slice(&revoker.0);
    buf.extend_from_slice(&revoked_at_ms.to_le_bytes());
    buf
}

fn presence_key_sign_payload(version: u64, key: &[u8; 32], issuer: &SpkiHash) -> Vec<u8> {
    let mut buf = Vec::with_capacity(96);
    buf.extend_from_slice(b"nearlane-presence-key-v1\0");
    buf.extend_from_slice(&version.to_le_bytes());
    buf.extend_from_slice(key);
    buf.extend_from_slice(&issuer.0);
    buf
}

impl FleetRoster {
    /// Initialize a brand-new single-device Fleet with a freshly generated presence key (version 1).
    pub fn init_new(local_key: &dyn IdentitySigner, device_name: String) -> Result<Self, IdentityError> {
        let local_hash = local_key.spki_hash();
        let now = now_unix_ms();
        let entry_payload =
            roster_entry_sign_payload(local_key.spki_der(), &device_name, &local_hash, now);
        let entry_sig = local_key.sign_ecdsa_sha256(&entry_payload)?;

        let self_member = FleetMember {
            spki_der: local_key.spki_der().to_vec(),
            spki_hash: local_hash,
            device_name,
            introducer_spki_hash: local_hash,
            signature: entry_sig,
            added_at_ms: now,
        };

        let mut raw_key = [0u8; 32];
        OsRng.fill_bytes(&mut raw_key);
        let pk_payload = presence_key_sign_payload(1, &raw_key, &local_hash);
        let pk_sig = local_key.sign_ecdsa_sha256(&pk_payload)?;

        let mut members = HashMap::new();
        members.insert(local_hash, self_member);

        Ok(Self {
            local_spki_hash: local_hash,
            members,
            tombstones: HashMap::new(),
            presence_keys: PresenceKeyState {
                current: PresenceKey {
                    version: 1,
                    key: raw_key,
                    issuer_spki_hash: local_hash,
                    signature: pk_sig,
                },
                previous: None,
            },
        })
    }

    /// Check if `spki_hash` is a trusted, non-revoked Fleet member.
    pub fn is_trusted_member(&self, spki_hash: &SpkiHash) -> bool {
        !self.tombstones.contains_key(spki_hash) && self.members.contains_key(spki_hash)
    }

    pub fn is_revoked(&self, spki_hash: &SpkiHash) -> bool {
        self.tombstones.contains_key(spki_hash)
    }

    pub fn active_members(&self) -> Vec<&FleetMember> {
        self.members
            .values()
            .filter(|m| !self.tombstones.contains_key(&m.spki_hash))
            .collect()
    }

    /// Introduce a newly paired device into the Fleet, signed by `local_key`.
    pub fn introduce_member(
        &mut self,
        local_key: &dyn IdentitySigner,
        peer_spki_der: Vec<u8>,
        peer_device_name: String,
    ) -> Result<FleetMember, IdentityError> {
        let peer_hash = SpkiHash::from_spki_der(&peer_spki_der);
        if self.tombstones.contains_key(&peer_hash) {
            return Err(IdentityError::Roster(
                "cannot re-introduce a revoked key; regenerate device identity first".into(),
            ));
        }
        let introducer = local_key.spki_hash();
        let now = now_unix_ms();
        let payload = roster_entry_sign_payload(&peer_spki_der, &peer_device_name, &introducer, now);
        let sig = local_key.sign_ecdsa_sha256(&payload)?;
        let member = FleetMember {
            spki_der: peer_spki_der,
            spki_hash: peer_hash,
            device_name: peer_device_name,
            introducer_spki_hash: introducer,
            signature: sig,
            added_at_ms: now,
        };
        self.members.insert(peer_hash, member.clone());
        Ok(member)
    }

    /// Revoke a Fleet member, creating a signed tombstone and rotating the Fleet presence key (§5.1).
    pub fn revoke_member(
        &mut self,
        local_key: &dyn IdentitySigner,
        target: SpkiHash,
    ) -> Result<(RevocationTombstone, PresenceKey), IdentityError> {
        let revoker = local_key.spki_hash();
        if target == revoker {
            return Err(IdentityError::Roster("cannot self-revoke via tombstone".into()));
        }
        let now = now_unix_ms();
        let payload = tombstone_sign_payload(&target, &revoker, now);
        let sig = local_key.sign_ecdsa_sha256(&payload)?;
        let tombstone = RevocationTombstone {
            target_spki_hash: target,
            revoker_spki_hash: revoker,
            signature: sig,
            revoked_at_ms: now,
        };
        self.tombstones.insert(target, tombstone.clone());

        // Rotate Fleet presence key immediately upon revocation (§5.1)
        let next_version = self.presence_keys.current.version + 1;
        let mut raw_key = [0u8; 32];
        OsRng.fill_bytes(&mut raw_key);
        let pk_payload = presence_key_sign_payload(next_version, &raw_key, &revoker);
        let pk_sig = local_key.sign_ecdsa_sha256(&pk_payload)?;
        let new_pk = PresenceKey {
            version: next_version,
            key: raw_key,
            issuer_spki_hash: revoker,
            signature: pk_sig,
        };
        let old_current = std::mem::replace(&mut self.presence_keys.current, new_pk.clone());
        self.presence_keys.previous = Some(old_current);
        Ok((tombstone, new_pk))
    }

    /// Export full roster as a `RosterUpdate` wire frame for propagation/sync.
    pub fn to_wire_update(&self) -> RosterUpdate {
        RosterUpdate {
            entries: self
                .members
                .values()
                .map(|m| RosterEntryWire {
                    spki_der: m.spki_der.clone(),
                    device_name: m.device_name.clone(),
                    introducer_spki_hash: m.introducer_spki_hash.0,
                    signature: m.signature.clone(),
                    added_at_ms: m.added_at_ms,
                })
                .collect(),
            tombstones: self
                .tombstones
                .values()
                .map(|t| TombstoneWire {
                    target_spki_hash: t.target_spki_hash.0,
                    revoker_spki_hash: t.revoker_spki_hash.0,
                    signature: t.signature.clone(),
                    revoked_at_ms: t.revoked_at_ms,
                })
                .collect(),
        }
    }

    pub fn current_presence_key_wire(&self) -> PresenceKeyUpdate {
        let c = &self.presence_keys.current;
        PresenceKeyUpdate {
            version: c.version,
            key: c.key,
            issuer_spki_hash: c.issuer_spki_hash.0,
            signature: c.signature.clone(),
        }
    }

    /// Merge a `RosterUpdate` received from an authenticated Fleet peer (or initial pairing introducer).
    ///
    /// Verifies cryptographic signatures on all newly added entries and tombstones.
    pub fn apply_roster_update(
        &mut self,
        update: &RosterUpdate,
        allow_bootstrap_introducer: Option<SpkiHash>,
    ) -> Result<RosterMergeDiff, IdentityError> {
        let mut diff = RosterMergeDiff::default();

        // Build lookup table of candidate SPKI DERs so multi-hop introductions can resolve in topological order
        let mut known_spkis: HashMap<SpkiHash, Vec<u8>> = self
            .members
            .iter()
            .map(|(h, m)| (*h, m.spki_der.clone()))
            .collect();

        // Iterative fixed-point verification so transitive introductions resolve regardless of order
        let mut pending: Vec<&RosterEntryWire> = update.entries.iter().collect();
        let mut progressed = true;
        while progressed && !pending.is_empty() {
            progressed = false;
            let mut next_pending = Vec::new();
            for e in pending {
                let hash = SpkiHash::from_spki_der(&e.spki_der);
                if self.members.contains_key(&hash) || self.tombstones.contains_key(&hash) {
                    continue;
                }
                let introducer = SpkiHash(e.introducer_spki_hash);
                let introducer_trusted = self.is_trusted_member(&introducer)
                    || allow_bootstrap_introducer == Some(introducer)
                    || (allow_bootstrap_introducer.is_some() && introducer == hash);

                let introducer_spki = if let Some(s) = known_spkis.get(&introducer) {
                    Some(s.clone())
                } else if introducer == hash && allow_bootstrap_introducer.is_some() {
                    Some(e.spki_der.clone())
                } else {
                    None
                };

                if introducer_trusted {
                    if let Some(intro_der) = introducer_spki {
                        let payload = roster_entry_sign_payload(
                            &e.spki_der,
                            &e.device_name,
                            &introducer,
                            e.added_at_ms,
                        );
                        verify_ecdsa_sha256(&intro_der, &payload, &e.signature)?;
                        let member = FleetMember {
                            spki_der: e.spki_der.clone(),
                            spki_hash: hash,
                            device_name: e.device_name.clone(),
                            introducer_spki_hash: introducer,
                            signature: e.signature.clone(),
                            added_at_ms: e.added_at_ms,
                        };
                        known_spkis.insert(hash, e.spki_der.clone());
                        self.members.insert(hash, member.clone());
                        if hash != self.local_spki_hash {
                            diff.added_members.push(member);
                        }
                        progressed = true;
                        continue;
                    }
                }
                next_pending.push(e);
            }
            pending = next_pending;
        }

        // Apply tombstones signed by any known (non-revoked or historically known) member
        let mut newly_revoked = HashSet::new();
        for t in &update.tombstones {
            let target = SpkiHash(t.target_spki_hash);
            let revoker = SpkiHash(t.revoker_spki_hash);
            if self.tombstones.contains_key(&target) {
                continue;
            }
            if let Some(revoker_member) = self.members.get(&revoker) {
                let payload = tombstone_sign_payload(&target, &revoker, t.revoked_at_ms);
                verify_ecdsa_sha256(&revoker_member.spki_der, &payload, &t.signature)?;
                let tomb = RevocationTombstone {
                    target_spki_hash: target,
                    revoker_spki_hash: revoker,
                    signature: t.signature.clone(),
                    revoked_at_ms: t.revoked_at_ms,
                };
                self.tombstones.insert(target, tomb);
                newly_revoked.insert(target);
            }
        }
        diff.revoked_hashes = newly_revoked.into_iter().collect();
        Ok(diff)
    }

    /// Apply a newer Fleet presence key update signed by a trusted member.
    pub fn apply_presence_key_update(
        &mut self,
        update: &PresenceKeyUpdate,
        allow_bootstrap_issuer: Option<SpkiHash>,
    ) -> Result<bool, IdentityError> {
        if update.version <= self.presence_keys.current.version
            && allow_bootstrap_issuer.is_none()
        {
            return Ok(false);
        }
        let issuer = SpkiHash(update.issuer_spki_hash);
        let issuer_member = self.members.get(&issuer).ok_or_else(|| {
            IdentityError::Roster("presence key issuer unknown in roster".into())
        })?;
        if !self.is_trusted_member(&issuer) && allow_bootstrap_issuer != Some(issuer) {
            return Err(IdentityError::Roster("presence key issuer is revoked".into()));
        }
        let payload = presence_key_sign_payload(update.version, &update.key, &issuer);
        verify_ecdsa_sha256(&issuer_member.spki_der, &payload, &update.signature)?;

        let new_pk = PresenceKey {
            version: update.version,
            key: update.key,
            issuer_spki_hash: issuer,
            signature: update.signature.clone(),
        };
        if allow_bootstrap_issuer.is_some() {
            self.presence_keys.current = new_pk;
            self.presence_keys.previous = None;
        } else {
            let prev = std::mem::replace(&mut self.presence_keys.current, new_pk);
            self.presence_keys.previous = Some(prev);
        }
        Ok(true)
    }

    /// Derive the 8-byte rotating Fleet-only discovery tag: `HMAC-BLAKE3(presence_key, 15-min slice)[..8]` (§5.2).
    pub fn compute_fleet_discovery_tag(key: &[u8; 32], slice_index: u64) -> [u8; 8] {
        let mut msg = [0u8; 24];
        msg[..16].copy_from_slice(b"nearlane-disc-v1");
        msg[16..24].copy_from_slice(&slice_index.to_le_bytes());
        let mac = blake3::keyed_hash(key, &msg);
        let mut tag = [0u8; 8];
        tag.copy_from_slice(&mac.as_bytes()[..8]);
        tag
    }

    /// Check if an 8-byte tag matches either the current or previous presence key within ±1 15-minute slice.
    pub fn matches_fleet_discovery_tag(&self, tag: &[u8; 8], current_unix_secs: u64) -> bool {
        let slice = current_unix_secs / 900;
        let slices = [slice.saturating_sub(1), slice, slice.saturating_add(1)];
        let keys: Vec<&[u8; 32]> = std::iter::once(&self.presence_keys.current.key)
            .chain(self.presence_keys.previous.iter().map(|p| &p.key))
            .collect();
        for k in keys {
            for s in slices {
                if Self::compute_fleet_discovery_tag(k, s) == *tag {
                    return true;
                }
            }
        }
        false
    }

    /// Derive the 16-byte rotating BLE beacon (Phase 4 L3, §5.2).
    pub fn compute_ble_beacon(key: &[u8; 32], slice_index: u64) -> [u8; 16] {
        let mut msg = [0u8; 24];
        msg[..16].copy_from_slice(b"nearlane-ble-v1\0");
        msg[16..24].copy_from_slice(&slice_index.to_le_bytes());
        let mac = blake3::keyed_hash(key, &msg);
        let mut tag = [0u8; 16];
        tag.copy_from_slice(&mac.as_bytes()[..16]);
        tag
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::{KeyStorageKind, SoftwareIdentityKey};

    #[test]
    fn fleet_introduction_propagation_and_revocation() {
        let alice = SoftwareIdentityKey::generate(KeyStorageKind::EphemeralMemory);
        let bob = SoftwareIdentityKey::generate(KeyStorageKind::EphemeralMemory);
        let carol = SoftwareIdentityKey::generate(KeyStorageKind::EphemeralMemory);

        let mut alice_roster = FleetRoster::init_new(&alice, "Alice Mac".into()).unwrap();
        let mut bob_roster = FleetRoster::init_new(&bob, "Bob iPhone".into()).unwrap();

        // Alice introduces Bob
        alice_roster
            .introduce_member(&alice, bob.spki_der().to_vec(), "Bob iPhone".into())
            .unwrap();
        let update_for_bob = alice_roster.to_wire_update();
        let pk_for_bob = alice_roster.current_presence_key_wire();

        // Bob accepts Alice's roster & presence key during pairing
        let diff = bob_roster
            .apply_roster_update(&update_for_bob, Some(alice.spki_hash()))
            .unwrap();
        assert_eq!(diff.added_members.len(), 1);
        assert!(bob_roster.is_trusted_member(&alice.spki_hash()));
        bob_roster
            .apply_presence_key_update(&pk_for_bob, Some(alice.spki_hash()))
            .unwrap();

        // Bob introduces Carol; Alice receives roster sync from Bob
        bob_roster
            .introduce_member(&bob, carol.spki_der().to_vec(), "Carol iPad".into())
            .unwrap();
        let diff_alice = alice_roster
            .apply_roster_update(&bob_roster.to_wire_update(), None)
            .unwrap();
        assert_eq!(diff_alice.added_members.len(), 1);
        assert_eq!(diff_alice.added_members[0].spki_hash, carol.spki_hash());
        assert!(alice_roster.is_trusted_member(&carol.spki_hash()));

        // Alice revokes Carol -> presence key rotates from v1 to v2
        let old_key = alice_roster.presence_keys.current.key;
        let (_tomb, new_pk) = alice_roster.revoke_member(&alice, carol.spki_hash()).unwrap();
        assert_eq!(new_pk.version, 2);
        assert_ne!(new_pk.key, old_key);
        assert!(!alice_roster.is_trusted_member(&carol.spki_hash()));

        // During transition, Alice recognizes BOTH v1 and v2 presence tags
        let now_secs = 1_765_000_000u64;
        let tag_v1 = FleetRoster::compute_fleet_discovery_tag(&old_key, now_secs / 900);
        let tag_v2 = FleetRoster::compute_fleet_discovery_tag(&new_pk.key, now_secs / 900);
        assert!(alice_roster.matches_fleet_discovery_tag(&tag_v1, now_secs));
        assert!(alice_roster.matches_fleet_discovery_tag(&tag_v2, now_secs));

        // Bob receives revocation & key rotation
        let rev_diff = bob_roster
            .apply_roster_update(&alice_roster.to_wire_update(), None)
            .unwrap();
        assert_eq!(rev_diff.revoked_hashes, vec![carol.spki_hash()]);
        assert!(!bob_roster.is_trusted_member(&carol.spki_hash()));
        assert!(
            bob_roster
                .apply_presence_key_update(&alice_roster.current_presence_key_wire(), None)
                .unwrap()
        );
        assert_eq!(bob_roster.presence_keys.current.version, 2);
    }
}
