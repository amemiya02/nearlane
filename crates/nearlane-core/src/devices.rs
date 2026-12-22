//! Which devices there are, how to reach them, and keeping the user's own ones in agreement.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use nearlane_discovery::{DiscoveredPeer, Discovery, labelled_id};
use nearlane_identity::{DeviceKey, FleetRoster, IdentityError, SpkiHash, TrustPolicy};
use nearlane_proto::{ALPN_TRANSFER, DEFAULT_QUIC_PORT, WireFrame};
use nearlane_transport::{PeerLink, TransportError, is_local};
use serde_json::json;
use tokio::task::JoinSet;
use tracing::warn;

use crate::api::{ApiError, Device};
use crate::engine::{Engine, clean_name};
use crate::store::Known;

/// Time before also trying a device's next address.
const NEXT_ADDRESS_DELAY: Duration = Duration::from_millis(250);

/// Whom to connect to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Target {
    /// One of the user's own devices, wherever it is now.
    Own(SpkiHash),
    Stranger {
        id: String,
        name: String,
        addresses: Vec<SocketAddr>,
    },
}

impl Target {
    pub fn id(&self) -> String {
        match self {
            Self::Own(hash) => hash.to_hex(),
            Self::Stranger { id, .. } => id.clone(),
        }
    }

    /// Whoever is at the address `to`.
    pub fn at_address(to: &str) -> Result<Self, ApiError> {
        Ok(Self::Stranger { id: to.to_owned(), name: to.to_owned(), addresses: vec![local_address(to)?] })
    }
}

fn not_own() -> TransportError {
    IdentityError::Roster("no longer one of the user's own devices".into()).into()
}

/// An address with or without a port.
fn local_address(text: &str) -> Result<SocketAddr, ApiError> {
    let address = text.parse().or_else(|_| Ok(SocketAddr::new(text.parse()?, DEFAULT_QUIC_PORT)));
    let address = address.map_err(|_: std::net::AddrParseError| ApiError::not_found("device"))?;
    if is_local(address.ip()) {
        Ok(address)
    } else {
        Err(ApiError::invalid("only devices on the local network can be reached"))
    }
}

impl Engine {
    fn nearby(&self) -> Vec<DiscoveredPeer> {
        self.discovery.as_ref().map(Discovery::peers).unwrap_or_default()
    }

    pub(crate) fn is_own(&self, device: &SpkiHash) -> bool {
        *device != self.key.spki_hash() && self.roster.read().is_trusted_member(device)
    }

    pub(crate) fn is_nearby(&self, device: &SpkiHash) -> bool {
        self.nearby().iter().any(|peer| peer.member == Some(*device))
    }

    pub(crate) fn devices(&self) -> Vec<Device> {
        let nearby = self.nearby();
        let mut own: Vec<_> = {
            let roster = self.roster.read();
            let others = roster.active_members().filter(|member| member.spki_hash != roster.local_spki_hash);
            others.map(|member| (member.spki_hash, clean_name(roster.name_of(member)))).collect()
        };
        for (hash, name) in &mut own {
            if let Some(known) = self.state.lock().known.get(hash) {
                name.clone_from(&known.name);
            }
        }
        let own = own.into_iter().map(|(hash, name)| {
            let peer = nearby.iter().find(|peer| peer.member == Some(hash));
            Device {
                id: hash.to_hex(),
                name: peer.and_then(|peer| peer.name.as_deref()).map(clean_name).unwrap_or(name),
                trusted: true,
                online: peer.is_some(),
                address: peer.and_then(|peer| Some(peer.addresses.first()?.to_string())),
            }
        });
        let strangers = nearby.iter().filter(|peer| peer.member.is_none()).map(|peer| Device {
            id: peer.id.clone(),
            name: clean_name(peer.name.as_deref().unwrap_or(&peer.id)),
            trusted: false,
            online: true,
            address: peer.addresses.first().map(ToString::to_string),
        });
        let mut devices: Vec<_> = own.chain(strangers).collect();
        devices.sort_by_cached_key(|d| (!d.trusted, !d.online, d.name.to_lowercase(), d.id.clone()));
        devices
    }

    /// Find the device that the user means by an id, a name, an address, or `id@address` for one
    /// of the user's own devices.
    pub(crate) fn target(&self, to: &str) -> Result<Target, ApiError> {
        let devices = self.devices();
        if let Some((id, address)) = to.split_once('@')
            && let Ok(hash) = SpkiHash::from_hex(id)
        {
            let own = devices.into_iter().find(|device| device.trusted && device.id == id);
            self.remember_as(hash, own.ok_or_else(|| ApiError::not_found("device"))?.name, local_address(address)?);
            return Ok(Target::Own(hash));
        }
        let mut named = devices.iter().filter(|device| device.name == to);
        let found =
            devices.iter().find(|device| device.id == to).or_else(|| named.next().filter(|_| named.next().is_none()));
        let nearby = self.nearby();
        if let Some(device) = found {
            if device.trusted {
                let hash = SpkiHash::from_hex(&device.id).map_err(|_| ApiError::not_found("device"))?;
                return Ok(Target::Own(hash));
            }
            let peer = nearby.into_iter().find(|peer| peer.id == device.id);
            let addresses = peer.ok_or_else(|| ApiError::not_found("device"))?.addresses;
            return Ok(Target::Stranger { id: device.id.clone(), name: device.name.clone(), addresses });
        }
        let address = local_address(to)?;
        let here = |peer: &&DiscoveredPeer| peer.addresses.contains(&address);
        if let Some(own) = nearby.iter().filter(here).find_map(|peer| peer.member) {
            return Ok(Target::Own(own));
        }
        // The network may have given an old address of an own device to somebody else.
        if let Some(peer) = nearby.iter().find(here) {
            let name = clean_name(peer.name.as_deref().unwrap_or(&peer.id));
            return Ok(Target::Stranger { id: peer.id.clone(), name, addresses: vec![address] });
        }
        let known = self.state.lock().known.iter().find(|(_, known)| known.address == address).map(|(hash, _)| *hash);
        if let Some(own) = known.filter(|hash| self.is_own(hash)) {
            return Ok(Target::Own(own));
        }
        Target::at_address(to)
    }

    /// Open a link for a transfer. Own devices get the latest list of devices first.
    pub(crate) async fn connect(&self, target: &Target) -> Result<PeerLink, TransportError> {
        let link = match target {
            Target::Own(hash) => {
                // Another own device may have removed it since the transfer was queued.
                if !self.is_own(hash) {
                    return Err(not_own());
                }
                // Several services may claim to be it. Connecting tells which one is.
                let sightings = self.nearby().into_iter().filter(|peer| peer.member == Some(*hash));
                let mut addresses: Vec<_> = sightings.flat_map(|peer| peer.addresses).collect();
                let known = self.state.lock().known.get(hash).map(|known| known.address);
                addresses.extend(known.filter(|known| !addresses.contains(known)));
                let policy = TrustPolicy::PinExact(*hash);
                let connection = self.dial(&addresses, &self.key, policy, ALPN_TRANSFER).await;
                if matches!(connection, Err(TransportError::IdentityMismatch)) {
                    // Its last address belongs to somebody else now.
                    self.state.lock().known.remove(hash);
                }
                PeerLink::initiate(connection?, &self.name()).await?
            }
            Target::Stranger { id, addresses, .. } => {
                let policy = TrustPolicy::AcceptAnyP256;
                let connection = self.dial(addresses, &self.guest.current(), policy, ALPN_TRANSFER).await?;
                let link = PeerLink::initiate(connection, &self.name()).await?;
                if !label_fits(id, &link.peer()) {
                    return Err(TransportError::IdentityMismatch);
                }
                link
            }
        };
        if matches!(target, Target::Own(_)) {
            self.remember(&link);
            self.send_roster(&link)?;
        }
        Ok(link)
    }

    /// Connect to whichever address answers first.
    pub(crate) async fn dial(
        &self,
        addresses: &[SocketAddr],
        key: &Arc<DeviceKey>,
        policy: TrustPolicy,
        alpn: &'static [u8],
    ) -> Result<quinn::Connection, TransportError> {
        let mut attempts = JoinSet::new();
        for (i, address) in addresses.iter().copied().enumerate() {
            let (endpoint, key) = (self.endpoint.clone(), Arc::clone(key));
            attempts.spawn(async move {
                tokio::time::sleep(NEXT_ADDRESS_DELAY * i as u32).await;
                endpoint.connect(address, &key, "Nearlane", policy, alpn).await
            });
        }
        let mut failure = TransportError::Unreachable("no known address".into());
        while let Some(result) = attempts.join_next().await {
            match result {
                Ok(Ok(connection)) => return Ok(connection),
                // The more telling reason wins.
                Ok(Err(err)) if !matches!(failure, TransportError::IdentityMismatch) => failure = err,
                _ => {}
            }
        }
        Err(failure)
    }

    /// Note the name and address of one of the user's own devices, for when discovery fails.
    pub(crate) fn remember(&self, link: &PeerLink) {
        self.remember_as(link.peer(), clean_name(link.peer_name()), link.remote_address());
    }

    pub(crate) fn remember_as(&self, device: SpkiHash, name: String, address: SocketAddr) {
        let known = Known { name, address };
        let changed = self.update(|state| {
            let before = state.known.insert(device, known.clone());
            (before != Some(known)).then(|| state.known.clone())
        });
        if let Some(Err(err)) = changed.map(|all| self.store.save_known(&all)) {
            warn!("could not store a device's address: {err}");
        }
    }

    /// Change the list of the user's own devices, store it, and tell the others. Nothing changes if
    /// `change` or storing fails.
    pub(crate) fn change_roster<T>(
        self: &Arc<Self>,
        change: impl FnOnce(&mut FleetRoster) -> Result<T, ApiError>,
    ) -> Result<T, ApiError> {
        let (result, removed) = {
            let mut roster = self.roster.write();
            let mut changed = roster.clone();
            let result = change(&mut changed)?;
            self.store.save_roster(&changed)?;
            let before = std::mem::replace(&mut *roster, changed);
            let gone = before.active_members().map(|member| member.spki_hash);
            (result, gone.filter(|hash| !roster.is_trusted_member(hash)).collect::<Vec<_>>())
        };
        self.update(|state| state.roster_version += 1);
        if !removed.is_empty() {
            self.forget(&removed)?;
        }
        self.advertise();
        self.sync_own_devices();
        Ok(result)
    }

    /// Stop everything with devices that were removed, here or on another own device.
    fn forget(&self, removed: &[SpkiHash]) -> Result<(), ApiError> {
        let known = self.update(|state| {
            for device in removed {
                state.known.remove(device);
                state.synced.remove(device);
            }
            state.cancel_all_with(removed);
            state.known.clone()
        });
        self.log.add("device_removed", json!({ "count": removed.len() }));
        self.store.save_known(&known)
    }

    pub(crate) fn remove_device(self: &Arc<Self>, id: &str) -> Result<(), ApiError> {
        let device = SpkiHash::from_hex(id).ok().filter(|hash| self.is_own(hash));
        let device = device.ok_or_else(|| ApiError::not_found("device"))?;
        self.change_roster(|roster| Ok(roster.revoke_member(&self.key, device).map(drop)?))
    }

    fn send_roster(&self, link: &PeerLink) -> Result<(), TransportError> {
        let version = self.state.lock().roster_version;
        let (devices, key) = {
            let roster = self.roster.read();
            // It may have been removed while connecting, and must not get the key that came with that.
            if !roster.is_trusted_member(&link.peer()) {
                return Err(not_own());
            }
            (roster.to_wire_update(), roster.current_presence_key_wire())
        };
        link.send(&WireFrame::RosterUpdate(devices))?;
        link.send(&WireFrame::PresenceKeyUpdate(key))?;
        self.state.lock().synced.insert(link.peer(), version);
        Ok(())
    }

    /// Tell every own device nearby about changes it has not seen. The rest learn of them when
    /// they come back.
    pub(crate) fn sync_own_devices(self: &Arc<Self>) {
        for device in self.nearby().into_iter().filter_map(|peer| peer.member) {
            let outdated = {
                let mut state = self.state.lock();
                let version = state.roster_version;
                state.synced.insert(device, version) != Some(version)
            };
            if outdated {
                self.spawn(|this| async move {
                    match this.connect(&Target::Own(device)).await {
                        Ok(link) => link.close().await,
                        // Tried again with the next change or sighting.
                        Err(_) => drop(this.state.lock().synced.remove(&device)),
                    }
                });
            }
        }
    }

    pub(crate) fn advertise(&self) {
        if let Ok(discovery) = &self.discovery {
            let (name, visibility) = (self.name(), self.state.lock().settings.visibility);
            discovery.advertise(visibility, &name, self.port());
        }
    }

    pub(crate) async fn watch_devices(self: Arc<Self>) {
        let Ok(discovery) = &self.discovery else { return };
        let mut changes = discovery.changes();
        let mut refresh = tokio::time::interval(Discovery::REFRESH);
        loop {
            tokio::select! {
                _ = refresh.tick() => self.advertise(),
                changed = changes.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    self.touch();
                    self.sync_own_devices();
                }
            }
        }
    }
}

/// Labels of nearby devices contain the beginning of their id. This catches another device that
/// took over the address.
pub(crate) fn label_fits(label: &str, device: &SpkiHash) -> bool {
    labelled_id(label).is_none_or(|id| device.device_id().short_display().eq_ignore_ascii_case(id))
}
