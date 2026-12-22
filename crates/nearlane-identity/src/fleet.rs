//! Signed Fleet Roster, Revocation Tombstones, and Rotating Presence Key.

use std::collections::{HashMap, HashSet};

use nearlane_proto::{PresenceKeyUpdate, RosterEntryWire, RosterUpdate, TombstoneWire};
use rand::RngCore;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};

use crate::keys::{DeviceKey, IdentityError, SpkiHash, now_unix_ms, verify_signature};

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

/// Transition-safe Fleet presence key state: broadcast `current`, recognize `current` and `previous`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresenceKeyState {
    pub current: PresenceKey,
    pub previous: Option<PresenceKey>,
}

/// Events produced when merging a peer's `RosterUpdate` — surfaced as visible notifications.
#[derive(Debug, Clone, Default)]
pub struct RosterMergeDiff {
    pub added_members: Vec<FleetMember>,
    pub revoked_hashes: Vec<SpkiHash>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetRoster {
    pub local_spki_hash: SpkiHash,
    /// How each device came in, vouched for by the device that introduced it.
    pub members: HashMap<SpkiHash, FleetMember>,
    /// Newer names that devices gave themselves. These never count as an introduction: otherwise
    /// a removed device could stay by dating its own entry after the removal.
    #[serde(default)]
    pub renamed: HashMap<SpkiHash, FleetMember>,
    pub tombstones: HashMap<SpkiHash, RevocationTombstone>,
    pub presence_keys: PresenceKeyState,
}

/// Dates further ahead than this are an attempt to have the last word.
const MAX_AHEAD_MS: i64 = 10 * 365 * 24 * 3600 * 1000;
/// The clock of a device that was off for long may start in 1970.
const NOT_BEFORE_MS: i64 = 1_767_225_600_000;

fn is_plausible(date_ms: i64) -> bool {
    date_ms <= now_unix_ms().max(NOT_BEFORE_MS) + MAX_AHEAD_MS
}

/// Keys change when a device is removed or two groups join, so their versions stay far below this.
/// It grows faster than they do. That way, nobody can use up all versions, and devices that
/// disagree about a key do so only for as long as their clocks differ.
fn is_plausible_version(version: u64) -> bool {
    i64::try_from(version).is_ok_and(|version| version <= i64::MAX / 1000 && is_plausible(version * 1000))
}

fn roster_entry_sign_payload(spki_der: &[u8], device_name: &str, introducer: &SpkiHash, added_at_ms: i64) -> Vec<u8> {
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

fn tombstone_sign_payload(target: &SpkiHash, revoker: &SpkiHash, revoked_at_ms: i64) -> Vec<u8> {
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
    pub fn init_new(local_key: &DeviceKey, device_name: String) -> Result<Self, IdentityError> {
        let local_hash = local_key.spki_hash();
        let now = now_unix_ms();
        let entry_payload = roster_entry_sign_payload(local_key.spki_der(), &device_name, &local_hash, now);
        let entry_sig = local_key.sign(&entry_payload);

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
        let pk_sig = local_key.sign(&pk_payload);

        let mut members = HashMap::new();
        members.insert(local_hash, self_member);

        Ok(Self {
            local_spki_hash: local_hash,
            members,
            renamed: HashMap::new(),
            tombstones: HashMap::new(),
            presence_keys: PresenceKeyState {
                current: PresenceKey { version: 1, key: raw_key, issuer_spki_hash: local_hash, signature: pk_sig },
                previous: None,
            },
        })
    }

    /// Check if `spki_hash` is a trusted, non-revoked Fleet member.
    pub fn is_trusted_member(&self, spki_hash: &SpkiHash) -> bool {
        self.members.get(spki_hash).is_some_and(|m| self.is_active(m))
    }

    /// A device removed and later paired again counts from the newer of the two events. Nobody can
    /// undo their own removal.
    fn is_active(&self, member: &FleetMember) -> bool {
        let introduced = member.introducer_spki_hash != member.spki_hash;
        self.removed_at(&member.spki_hash).is_none_or(|removed| introduced && member.added_at_ms > removed)
    }

    /// What a device is called, by whichever is newer: its introduction or its own choice.
    pub fn name_of(&self, member: &FleetMember) -> &str {
        let known = self.members.get(&member.spki_hash).into_iter().chain(self.renamed.get(&member.spki_hash));
        known.max_by_key(|entry| entry.added_at_ms).map_or("", |entry| &entry.device_name)
    }

    fn removed_at(&self, spki_hash: &SpkiHash) -> Option<i64> {
        self.tombstones.get(spki_hash).map(|t| t.revoked_at_ms)
    }

    pub fn active_members(&self) -> impl Iterator<Item = &FleetMember> {
        self.members.values().filter(|m| self.is_active(m))
    }

    /// Make sure that this device or another one vouches for a device just paired. Its own word is
    /// enough for us, but not for the others.
    pub fn ensure_member(
        &mut self,
        local_key: &DeviceKey,
        peer_spki_der: Vec<u8>,
        peer_device_name: String,
    ) -> Result<(), IdentityError> {
        let known = self.members.get(&SpkiHash::from_spki_der(&peer_spki_der));
        if known.is_some_and(|m| self.is_active(m) && m.introducer_spki_hash != m.spki_hash) {
            return Ok(());
        }
        self.introduce_member(local_key, peer_spki_der, peer_device_name).map(drop)
    }

    /// Introduce a newly paired device into the Fleet, signed by `local_key`.
    pub fn introduce_member(
        &mut self,
        local_key: &DeviceKey,
        peer_spki_der: Vec<u8>,
        peer_device_name: String,
    ) -> Result<FleetMember, IdentityError> {
        let peer_hash = SpkiHash::from_spki_der(&peer_spki_der);
        let introducer = local_key.spki_hash();
        // Clocks differ between devices: pairing again must outrank a removal dated in our future.
        let known = self.members.get(&peer_hash).map(|member| member.added_at_ms);
        let newest = known.max(self.removed_at(&peer_hash)).unwrap_or(0);
        let now = now_unix_ms().max(newest.saturating_add(1));
        let payload = roster_entry_sign_payload(&peer_spki_der, &peer_device_name, &introducer, now);
        let sig = local_key.sign(&payload);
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

    /// Revoke a Fleet member, creating a signed tombstone and rotating the Fleet presence key.
    pub fn revoke_member(
        &mut self,
        local_key: &DeviceKey,
        target: SpkiHash,
    ) -> Result<(RevocationTombstone, PresenceKey), IdentityError> {
        let revoker = local_key.spki_hash();
        if target == revoker {
            return Err(IdentityError::Roster("cannot self-revoke via tombstone".into()));
        }
        let Some(member) = self.members.get(&target) else {
            return Err(IdentityError::Roster("not one of your devices".into()));
        };
        // And a removal must outrank a pairing dated in our future.
        let now = now_unix_ms().max(member.added_at_ms);
        let payload = tombstone_sign_payload(&target, &revoker, now);
        let sig = local_key.sign(&payload);
        let tombstone = RevocationTombstone {
            target_spki_hash: target,
            revoker_spki_hash: revoker,
            signature: sig,
            revoked_at_ms: now,
        };
        self.tombstones.insert(target, tombstone.clone());

        self.rotate_presence_key(local_key);
        Ok((tombstone, self.presence_keys.current.clone()))
    }

    /// Replace the presence key, so that only devices told about the new one recognize the fleet.
    pub fn rotate_presence_key(&mut self, local_key: &DeviceKey) {
        let version = self.presence_keys.current.version.saturating_add(1);
        let (mut key, issuer) = ([0u8; 32], local_key.spki_hash());
        OsRng.fill_bytes(&mut key);
        let signature = local_key.sign(&presence_key_sign_payload(version, &key, &issuer));
        let new = PresenceKey { version, key, issuer_spki_hash: issuer, signature };
        self.presence_keys.previous = Some(std::mem::replace(&mut self.presence_keys.current, new));
    }

    /// Change this device's own name. The other devices take over the newer entry.
    pub fn rename_local(&mut self, local_key: &DeviceKey, name: String) {
        let me = self.local_spki_hash;
        let known = self.members.get(&me).into_iter().chain(self.renamed.get(&me));
        let newest = known.map(|entry| entry.added_at_ms).max().unwrap_or(0);
        let added_at_ms = now_unix_ms().max(newest.saturating_add(1));
        let payload = roster_entry_sign_payload(local_key.spki_der(), &name, &me, added_at_ms);
        let entry = FleetMember {
            spki_der: local_key.spki_der().to_vec(),
            spki_hash: me,
            device_name: name,
            introducer_spki_hash: me,
            signature: local_key.sign(&payload),
            added_at_ms,
        };
        self.renamed.insert(me, entry);
    }

    /// Export full roster as a `RosterUpdate` wire frame for propagation/sync.
    pub fn to_wire_update(&self) -> RosterUpdate {
        RosterUpdate {
            // Versions up to 0.1.4 only look at the first entry of each device.
            entries: self
                .members
                .values()
                .chain(self.renamed.values())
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
    ) -> RosterMergeDiff {
        let mut diff = RosterMergeDiff::default();

        // Build lookup table of candidate SPKI DERs so multi-hop introductions can resolve in topological order
        let mut known_spkis: HashMap<SpkiHash, Vec<u8>> =
            self.members.iter().map(|(h, m)| (*h, m.spki_der.clone())).collect();

        // Iterative fixed-point verification so transitive introductions resolve regardless of order
        let mut pending: Vec<&RosterEntryWire> = update.entries.iter().collect();
        let mut progressed = true;
        while progressed && !pending.is_empty() {
            progressed = false;
            let mut next_pending = Vec::new();
            for e in pending {
                let hash = SpkiHash::from_spki_der(&e.spki_der);
                let introducer = SpkiHash(e.introducer_spki_hash);
                if hash == self.local_spki_hash || !is_plausible(e.added_at_ms) {
                    continue;
                }
                if introducer == hash && self.is_trusted_member(&hash) {
                    self.accept_name(e, hash);
                    continue;
                }
                // The word of another device always counts more than a device's own.
                let outranked = |m: &FleetMember| {
                    m.added_at_ms >= e.added_at_ms && (m.introducer_spki_hash != hash || introducer == hash)
                };
                let outdated = self.members.get(&hash).is_some_and(outranked)
                    || self.removed_at(&hash).is_some_and(|removed| introducer == hash || removed >= e.added_at_ms);
                if outdated {
                    continue;
                }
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

                if introducer_trusted && let Some(intro_der) = introducer_spki {
                    let payload = roster_entry_sign_payload(&e.spki_der, &e.device_name, &introducer, e.added_at_ms);
                    if verify_signature(&intro_der, &payload, &e.signature).is_err() {
                        continue; // One forged or damaged entry must not block the rest.
                    }
                    let was_trusted = self.is_trusted_member(&hash);
                    let member = FleetMember {
                        spki_der: e.spki_der.clone(),
                        spki_hash: hash,
                        device_name: e.device_name.clone(),
                        introducer_spki_hash: introducer,
                        signature: e.signature.clone(),
                        added_at_ms: e.added_at_ms,
                    };
                    known_spkis.insert(hash, e.spki_der.clone());
                    let before = self.members.insert(hash, member.clone());
                    // What it calls itself stays valid.
                    if let Some(own) = before.filter(|m| m.introducer_spki_hash == hash) {
                        let known = self.renamed.entry(hash).or_insert_with(|| own.clone());
                        if own.added_at_ms > known.added_at_ms {
                            *known = own;
                        }
                    }
                    if !was_trusted {
                        diff.added_members.push(member);
                    }
                    progressed = true;
                    continue;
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
            // A removed device must not remove others in turn, and this device's own copy keeps
            // working on its own introductions even when others have removed it.
            let too_late = self
                .removed_at(&revoker)
                .is_some_and(|removed| !self.is_trusted_member(&revoker) && t.revoked_at_ms > removed);
            let known = self.removed_at(&target).is_some_and(|known| known >= t.revoked_at_ms);
            if known || too_late || target == self.local_spki_hash || !is_plausible(t.revoked_at_ms) {
                continue;
            }
            if let Some(revoker_member) = self.members.get(&revoker) {
                let payload = tombstone_sign_payload(&target, &revoker, t.revoked_at_ms);
                if verify_signature(&revoker_member.spki_der, &payload, &t.signature).is_err() {
                    continue;
                }
                let was_trusted = self.is_trusted_member(&target);
                let tomb = RevocationTombstone {
                    target_spki_hash: target,
                    revoker_spki_hash: revoker,
                    signature: t.signature.clone(),
                    revoked_at_ms: t.revoked_at_ms,
                };
                self.tombstones.insert(target, tomb);
                if was_trusted && !self.is_trusted_member(&target) {
                    newly_revoked.insert(target);
                }
            }
        }
        diff.revoked_hashes = newly_revoked.into_iter().collect();
        diff
    }

    /// Take over the name that a trusted device gave itself.
    fn accept_name(&mut self, entry: &RosterEntryWire, device: SpkiHash) {
        let mut known = self.members.get(&device).into_iter().chain(self.renamed.get(&device));
        // On the same date, it counts more than an introduction, as in `name_of`.
        let newer = known.all(|known| {
            let introduced = known.introducer_spki_hash != device;
            entry.added_at_ms > known.added_at_ms || introduced && entry.added_at_ms == known.added_at_ms
        });
        let payload = roster_entry_sign_payload(&entry.spki_der, &entry.device_name, &device, entry.added_at_ms);
        if newer && verify_signature(&entry.spki_der, &payload, &entry.signature).is_ok() {
            let entry = FleetMember {
                spki_der: entry.spki_der.clone(),
                spki_hash: device,
                device_name: entry.device_name.clone(),
                introducer_spki_hash: device,
                signature: entry.signature.clone(),
                added_at_ms: entry.added_at_ms,
            };
            self.renamed.insert(device, entry);
        }
    }

    /// Apply a newer Fleet presence key update signed by a trusted member.
    pub fn apply_presence_key_update(
        &mut self,
        update: &PresenceKeyUpdate,
        allow_bootstrap_issuer: Option<SpkiHash>,
    ) -> Result<bool, IdentityError> {
        // Two devices may rotate at the same time. Comparing keys too makes all settle on one.
        let current = &self.presence_keys.current;
        if (update.version, update.key) <= (current.version, current.key) && allow_bootstrap_issuer.is_none() {
            return Ok(false);
        }
        if !is_plausible_version(update.version) {
            return Err(IdentityError::Roster("implausible presence key version".into()));
        }
        let issuer = SpkiHash(update.issuer_spki_hash);
        let issuer_member = self
            .members
            .get(&issuer)
            .ok_or_else(|| IdentityError::Roster("presence key issuer unknown in roster".into()))?;
        if !self.is_trusted_member(&issuer) && allow_bootstrap_issuer != Some(issuer) {
            return Err(IdentityError::Roster("presence key issuer is revoked".into()));
        }
        let payload = presence_key_sign_payload(update.version, &update.key, &issuer);
        verify_signature(&issuer_member.spki_der, &payload, &update.signature)?;

        let new_pk = PresenceKey {
            version: update.version,
            key: update.key,
            issuer_spki_hash: issuer,
            signature: update.signature.clone(),
        };
        let prev = std::mem::replace(&mut self.presence_keys.current, new_pk);
        if prev.key != self.presence_keys.current.key {
            self.presence_keys.previous = Some(prev);
        }
        Ok(true)
    }

    /// What this device publishes so that only its own devices recognize the fleet. It changes
    /// every 15 minutes, so it does not connect what strangers see at different places.
    pub fn fleet_tag(&self, now_ms: i64) -> [u8; 8] {
        rotating_tag(&self.presence_keys.current.key, b"nearlane-disc-v1", now_ms / TAG_LIFETIME_MS)
    }

    pub fn matches_fleet_tag(&self, tag: [u8; 8], seen_ms: i64) -> bool {
        self.matches_tag(b"nearlane-disc-v1", tag, seen_ms)
    }

    /// Like [`FleetRoster::fleet_tag`], but tells which device this is.
    pub fn member_tag(&self, now_ms: i64) -> [u8; 8] {
        let label = member_label(&self.local_spki_hash);
        rotating_tag(&self.presence_keys.current.key, &label, now_ms / TAG_LIFETIME_MS)
    }

    pub fn member_with_tag(&self, tag: [u8; 8], seen_ms: i64) -> Option<SpkiHash> {
        let mut members = self.active_members().map(|member| member.spki_hash);
        members.find(|hash| self.matches_tag(&member_label(hash), tag, seen_ms))
    }

    /// Allows for clocks that differ by a few minutes, and for a key that was just replaced.
    fn matches_tag(&self, label: &[u8], tag: [u8; 8], seen_ms: i64) -> bool {
        let slice = seen_ms / TAG_LIFETIME_MS;
        let mut keys = std::iter::once(&self.presence_keys.current).chain(&self.presence_keys.previous);
        keys.any(|key| (slice - 1..=slice + 1).any(|slice| rotating_tag(&key.key, label, slice) == tag))
    }
}

const TAG_LIFETIME_MS: i64 = 15 * 60 * 1000;

fn member_label(member: &SpkiHash) -> Vec<u8> {
    [b"nearlane-member-v1".as_slice(), &member.0].concat()
}

fn rotating_tag(key: &[u8; 32], label: &[u8], slice: i64) -> [u8; 8] {
    let mac = blake3::keyed_hash(key, &[label, &slice.to_le_bytes()].concat());
    mac.as_bytes()[..8].try_into().expect("a hash is longer than 8 bytes")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fleet_introduction_propagation_and_revocation() {
        let alice = DeviceKey::generate();
        let bob = DeviceKey::generate();
        let carol = DeviceKey::generate();

        let mut alice_roster = FleetRoster::init_new(&alice, "Alice Mac".into()).unwrap();
        let mut bob_roster = FleetRoster::init_new(&bob, "Bob iPhone".into()).unwrap();

        // Alice introduces Bob
        alice_roster.introduce_member(&alice, bob.spki_der().to_vec(), "Bob iPhone".into()).unwrap();
        let update_for_bob = alice_roster.to_wire_update();
        let pk_for_bob = alice_roster.current_presence_key_wire();

        // Bob accepts Alice's roster & presence key during pairing
        let diff = bob_roster.apply_roster_update(&update_for_bob, Some(alice.spki_hash()));
        assert_eq!(diff.added_members.len(), 1);
        assert!(bob_roster.is_trusted_member(&alice.spki_hash()));
        bob_roster.apply_presence_key_update(&pk_for_bob, Some(alice.spki_hash())).unwrap();

        // Bob introduces Carol; Alice receives roster sync from Bob
        bob_roster.introduce_member(&bob, carol.spki_der().to_vec(), "Carol iPad".into()).unwrap();
        let diff_alice = alice_roster.apply_roster_update(&bob_roster.to_wire_update(), None);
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
        let now = now_unix_ms();
        for key in [&old_key, &new_pk.key] {
            let tag = rotating_tag(key, b"nearlane-disc-v1", now / TAG_LIFETIME_MS);
            assert!(alice_roster.matches_fleet_tag(tag, now));
        }

        // Bob receives revocation & key rotation
        let rev_diff = bob_roster.apply_roster_update(&alice_roster.to_wire_update(), None);
        assert_eq!(rev_diff.revoked_hashes, vec![carol.spki_hash()]);
        assert!(!bob_roster.is_trusted_member(&carol.spki_hash()));
        assert!(bob_roster.apply_presence_key_update(&alice_roster.current_presence_key_wire(), None).unwrap());
        assert_eq!(bob_roster.presence_keys.current.version, 2);
    }

    fn fleet_of(names: [&str; 3]) -> [(DeviceKey, FleetRoster); 3] {
        let mut devices = names.map(|name| {
            let key = DeviceKey::generate();
            let roster = FleetRoster::init_new(&key, name.into()).unwrap();
            (key, roster)
        });
        let [(a_key, a), others @ ..] = &mut devices;
        for (key, _) in others.iter() {
            a.introduce_member(a_key, key.spki_der().to_vec(), "x".into()).unwrap();
        }
        for (_, roster) in others.iter_mut() {
            roster.apply_roster_update(&a.to_wire_update(), Some(a_key.spki_hash()));
        }
        devices
    }

    #[test]
    fn a_removed_device_can_be_paired_again_and_everyone_learns_of_it() {
        let [(a_key, mut a), (b_key, _), (_, mut c)] = fleet_of(["a", "b", "c"]);
        let b = b_key.spki_hash();
        a.revoke_member(&a_key, b).unwrap();
        assert_eq!(c.apply_roster_update(&a.to_wire_update(), None).revoked_hashes, [b]);
        assert!(!a.is_trusted_member(&b) && !c.is_trusted_member(&b));

        a.introduce_member(&a_key, b_key.spki_der().to_vec(), "b".into()).unwrap();
        assert_eq!(c.apply_roster_update(&a.to_wire_update(), None).added_members.len(), 1);
        assert!(a.is_trusted_member(&b) && c.is_trusted_member(&b));

        // And removing it again still works, whatever the clocks say.
        a.revoke_member(&a_key, b).unwrap();
        c.apply_roster_update(&a.to_wire_update(), None);
        assert!(!a.is_trusted_member(&b) && !c.is_trusted_member(&b));
    }

    #[test]
    fn a_removed_device_cannot_bring_itself_back() {
        let [(a_key, mut a), (b_key, mut b), _] = fleet_of(["a", "b", "c"]);
        a.revoke_member(&a_key, b_key.spki_hash()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        b.rename_local(&b_key, "b".into());
        // Not even through a device that is being paired and still trusts it.
        let new = DeviceKey::generate();
        for bootstrap in [None, Some(new.spki_hash()), Some(b_key.spki_hash())] {
            a.apply_roster_update(&b.to_wire_update(), bootstrap);
            assert!(!a.is_trusted_member(&b_key.spki_hash()));
        }
    }

    #[test]
    fn a_removed_device_cannot_remove_others() {
        let [(a_key, mut a), (b_key, mut b), (c_key, _)] = fleet_of(["a", "b", "c"]);
        a.revoke_member(&a_key, b_key.spki_hash()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        b.revoke_member(&b_key, c_key.spki_hash()).unwrap();
        a.apply_roster_update(&b.to_wire_update(), None);
        assert!(a.is_trusted_member(&c_key.spki_hash()));
    }

    /// Whatever date a removed device puts on its own entry, a removal that arrives later counts.
    #[test]
    fn renaming_itself_does_not_protect_a_device_from_removal() {
        let [(a_key, mut a), (b_key, mut b), (_, mut c)] = fleet_of(["a", "b", "c"]);
        a.revoke_member(&a_key, b_key.spki_hash()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        b.rename_local(&b_key, "innocent".into());
        c.apply_roster_update(&b.to_wire_update(), None);
        c.apply_roster_update(&a.to_wire_update(), None);
        assert!(!c.is_trusted_member(&b_key.spki_hash()));
    }

    /// A new device gets everything at once, in any order.
    #[test]
    fn a_new_device_trusts_one_that_was_paired_again_and_renamed() {
        let [(a_key, mut a), (b_key, mut b), _] = fleet_of(["a", "b", "c"]);
        a.revoke_member(&a_key, b_key.spki_hash()).unwrap();
        a.introduce_member(&a_key, b_key.spki_der().to_vec(), "b".into()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        b.rename_local(&b_key, "Studio".into());
        a.apply_roster_update(&b.to_wire_update(), None);
        let mut update = a.to_wire_update();
        for order in 0..8 {
            update.entries.rotate_left(1);
            if order == 4 {
                update.entries.reverse();
            }
            let mut new = FleetRoster::init_new(&DeviceKey::generate(), "new".into()).unwrap();
            new.apply_roster_update(&update, Some(a_key.spki_hash()));
            assert!(new.is_trusted_member(&b_key.spki_hash()));
            assert_eq!(new.name_of(&new.members[&b_key.spki_hash()]), "Studio");
        }
    }

    #[test]
    fn a_removal_dated_at_the_end_of_time_does_not_ban_a_device_forever() {
        let [(a_key, mut a), (b_key, mut b), (c_key, _)] = fleet_of(["a", "b", "c"]);
        let target = c_key.spki_hash();
        b.revoke_member(&b_key, target).unwrap();
        let tombstone = b.tombstones.get_mut(&target).unwrap();
        tombstone.revoked_at_ms = i64::MAX;
        tombstone.signature = b_key.sign(&tombstone_sign_payload(&target, &b_key.spki_hash(), i64::MAX));
        a.apply_roster_update(&b.to_wire_update(), None);
        a.introduce_member(&a_key, c_key.spki_der().to_vec(), "c".into()).unwrap();
        assert!(a.is_trusted_member(&target));
    }

    #[test]
    fn a_presence_key_version_cannot_jump_to_the_last_one() {
        let [(a_key, mut a), (b_key, mut b), _] = fleet_of(["a", "b", "c"]);
        let (key, issuer) = ([7; 32], b_key.spki_hash());
        let signature = b_key.sign(&presence_key_sign_payload(u64::MAX, &key, &issuer));
        b.presence_keys.current = PresenceKey { version: u64::MAX, key, issuer_spki_hash: issuer, signature };
        let _ = a.apply_presence_key_update(&b.current_presence_key_wire(), None);
        a.rotate_presence_key(&a_key);
        assert_ne!(a.presence_keys.current.key, key);
    }

    /// Whatever one device accepts, all others and new ones must accept too.
    #[test]
    fn a_high_presence_key_version_does_not_split_the_group() {
        let [(a_key, mut a), (b_key, mut b), (_, mut c)] = fleet_of(["a", "b", "c"]);
        for _ in 0..3 {
            let (version, key) = (a.presence_keys.current.version + (1 << 20), [7; 32]);
            let issuer_spki_hash = b_key.spki_hash();
            let signature = b_key.sign(&presence_key_sign_payload(version, &key, &issuer_spki_hash));
            b.presence_keys.current = PresenceKey { version, key, issuer_spki_hash, signature };
            let _ = a.apply_presence_key_update(&b.current_presence_key_wire(), None);
        }
        a.rotate_presence_key(&a_key);
        assert!(c.apply_presence_key_update(&a.current_presence_key_wire(), None).unwrap());
    }

    /// Two groups of devices become one when any two of them are paired.
    #[test]
    fn the_first_group_learns_who_joined_with_the_second() {
        let [(a_key, mut a), _, (_, mut c)] = fleet_of(["a", "b", "c"]);
        let [(x_key, mut x), (y_key, _), _] = fleet_of(["x", "y", "z"]);
        // As the engine does it: `a` asked `x`.
        x.introduce_member(&x_key, a_key.spki_der().to_vec(), "a".into()).unwrap();
        a.apply_roster_update(&x.to_wire_update(), Some(x_key.spki_hash()));
        a.ensure_member(&a_key, x_key.spki_der().to_vec(), "x".into()).unwrap();
        c.apply_roster_update(&a.to_wire_update(), None);
        assert!(c.is_trusted_member(&x_key.spki_hash()) && c.is_trusted_member(&y_key.spki_hash()));
    }

    #[test]
    fn simultaneous_rotations_settle_on_one_key() {
        let [(a_key, mut a), (b_key, mut b), _] = fleet_of(["a", "b", "c"]);
        b.apply_presence_key_update(&a.current_presence_key_wire(), Some(a_key.spki_hash())).unwrap();
        a.rotate_presence_key(&a_key);
        b.rotate_presence_key(&b_key);
        let (from_a, from_b) = (a.current_presence_key_wire(), b.current_presence_key_wire());
        a.apply_presence_key_update(&from_b, None).unwrap();
        b.apply_presence_key_update(&from_a, None).unwrap();
        assert_eq!(a.presence_keys.current, b.presence_keys.current);
        assert!(a.matches_fleet_tag(b.fleet_tag(now_unix_ms()), now_unix_ms()));
    }

    #[test]
    fn a_new_name_reaches_the_other_devices() {
        let [_, (b_key, mut b), (_, mut c)] = fleet_of(["a", "b", "c"]);
        b.rename_local(&b_key, "Studio".into());
        let diff = c.apply_roster_update(&b.to_wire_update(), None);
        assert_eq!(c.name_of(&c.members[&b_key.spki_hash()]), "Studio");
        assert!(diff.added_members.is_empty());
        // Even if it was introduced in the same millisecond.
        b.rename_local(&b_key, "Attic".into());
        c.members.get_mut(&b_key.spki_hash()).unwrap().added_at_ms = b.renamed[&b_key.spki_hash()].added_at_ms;
        c.apply_roster_update(&b.to_wire_update(), None);
        assert_eq!(c.name_of(&c.members[&b_key.spki_hash()]), "Attic");
        // And those that hear of the device only later.
        let mut late = FleetRoster::init_new(&DeviceKey::generate(), "late".into()).unwrap();
        late.apply_roster_update(&b.to_wire_update(), Some(b_key.spki_hash()));
        assert_eq!(late.name_of(&late.members[&b_key.spki_hash()]), "Attic");
    }

    #[test]
    fn one_bad_signature_does_not_block_the_rest_of_an_update() {
        let [(a_key, mut a), _, (_, mut c)] = fleet_of(["a", "b", "c"]);
        let (good, bad) = (DeviceKey::generate(), DeviceKey::generate());
        for key in [&good, &bad] {
            a.introduce_member(&a_key, key.spki_der().to_vec(), "new".into()).unwrap();
        }
        let mut update = a.to_wire_update();
        for entry in &mut update.entries {
            if entry.spki_der == bad.spki_der() {
                entry.device_name = "forged".into();
            }
        }
        update.entries.sort_by_key(|entry| entry.spki_der != bad.spki_der());
        c.apply_roster_update(&update, None);
        assert!(c.is_trusted_member(&good.spki_hash()) && !c.is_trusted_member(&bad.spki_hash()));
    }
}
