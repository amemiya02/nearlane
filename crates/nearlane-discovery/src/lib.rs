//! Finding nearby devices with DNS-SD (`_nearlane._udp`), without telling strangers more than the
//! chosen [`Visibility`] allows.

// Apple's systems answer for all apps, ask people for permission, and tell when it is missing.
#[cfg(target_vendor = "apple")]
mod bonjour;
#[cfg(any(not(target_vendor = "apple"), test))]
mod mdns;

#[cfg(target_vendor = "apple")]
use bonjour as backend;
#[cfg(not(target_vendor = "apple"))]
use mdns as backend;

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use nearlane_identity::{DeviceKey, FleetRoster, SpkiHash, now_unix_ms};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch};

/// Who can see this device.
///
/// Version 0.1 stored the names in camel case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    /// Anyone nearby sees the device's name.
    #[default]
    #[serde(alias = "Everyone")]
    Everyone,
    /// Only the user's own devices recognize it. Others can tell that some device here uses
    /// Nearlane, but Nearlane does not show it to them.
    #[serde(alias = "FleetOnly")]
    FleetOnly,
    /// Nobody sees it.
    #[serde(alias = "Stealth")]
    Stealth,
}

/// A nearby device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredPeer {
    /// Names this appearance of the device. Not stable, and not proof of anything.
    pub id: String,
    /// What the device calls itself.
    pub name: Option<String>,
    /// Which of the user's own devices it says it is. Connecting verifies that.
    pub member: Option<SpkiHash>,
    pub addresses: Vec<SocketAddr>,
}

/// What a backend publishes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Advertisement {
    label: String,
    port: u16,
    txt: Vec<(&'static str, String)>,
}

/// What a backend sees.
#[derive(Debug, Clone)]
struct Sighting {
    port: u16,
    txt: HashMap<String, String>,
    addresses: BTreeSet<Ipv4Addr>,
}

enum Event {
    Seen(String, Sighting),
    Gone(String),
    /// Whether finding devices works. It does until told otherwise.
    #[cfg_attr(not(target_vendor = "apple"), expect(dead_code, reason = "only Apple's systems tell"))]
    Works(Result<(), Problem>),
}

/// Why nearby devices cannot be found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// The user has to allow it in the system's settings.
    NotPermitted,
    Failed(String),
}

const SERVICE_TYPE: &str = "_nearlane._udp";

#[derive(Default)]
struct Sightings {
    /// By service label, with the time it was seen, which its rotating tags depend on.
    services: HashMap<String, (Sighting, i64)>,
    own_label: Option<String>,
    problem: Option<Problem>,
}

pub struct Discovery {
    backend: backend::Backend,
    roster: Arc<RwLock<FleetRoster>>,
    sightings: Arc<Mutex<Sightings>>,
    changes: watch::Receiver<()>,
    /// Hides the device's identity in the label when only its own devices should recognize it.
    random_label: String,
}

impl Discovery {
    pub fn start(roster: Arc<RwLock<FleetRoster>>) -> io::Result<Self> {
        let (events, mut received) = mpsc::unbounded_channel();
        let backend = backend::Backend::start(events)?;
        let sightings = Arc::new(Mutex::new(Sightings::default()));
        let (changed, changes) = watch::channel(());
        let seen = Arc::clone(&sightings);
        tokio::spawn(async move {
            while let Some(event) = received.recv().await {
                match event {
                    Event::Seen(label, sighting) => {
                        seen.lock().services.insert(label, (sighting, now_unix_ms()));
                    }
                    Event::Gone(label) => {
                        seen.lock().services.remove(&label);
                    }
                    Event::Works(result) => seen.lock().problem = result.err(),
                }
                changed.send_replace(());
            }
        });
        let random_label = format!("nl-{}", hex::encode(&DeviceKey::generate().spki_hash().0[..6]));
        Ok(Self { backend, roster, sightings, changes, random_label })
    }

    /// Publish this device, replacing what was published before. The tags inside expire, so call
    /// this again at least every [`Discovery::REFRESH`].
    pub fn advertise(&self, visibility: Visibility, device_name: &str, port: u16) {
        let advertisement = self.advertisement(visibility, device_name, port);
        self.sightings.lock().own_label = advertisement.as_ref().map(|ad| ad.label.clone());
        self.backend.advertise(advertisement);
    }

    pub const REFRESH: Duration = Duration::from_secs(5 * 60);

    fn advertisement(&self, visibility: Visibility, device_name: &str, port: u16) -> Option<Advertisement> {
        let roster = self.roster.read();
        let now = now_unix_ms();
        let member = ("m", hex::encode(roster.member_tag(now)));
        let (label, txt) = match visibility {
            Visibility::Stealth => return None,
            // Version 0.1 finds its own devices by this label.
            Visibility::Everyone => (
                format!("nl-{}", roster.local_spki_hash.device_id().short_display()),
                vec![("v", "1".into()), ("mode", "e".into()), ("name", shorten(device_name).into()), member],
            ),
            Visibility::FleetOnly => (
                self.random_label.clone(),
                vec![("v", "1".into()), ("mode", "f".into()), ("tag", hex::encode(roster.fleet_tag(now))), member],
            ),
        };
        Some(Advertisement { label, port, txt })
    }

    /// The devices nearby now, except those that hide from this one.
    pub fn peers(&self) -> Vec<DiscoveredPeer> {
        let roster = self.roster.read();
        let sightings = self.sightings.lock();
        let mut others: Vec<_> =
            sightings.services.iter().filter(|(label, _)| Some(*label) != sightings.own_label.as_ref()).collect();
        others.sort_by_key(|(_, (_, seen_at))| Reverse(*seen_at));
        let found =
            others.into_iter().filter_map(|(label, (sighting, seen_at))| identify(&roster, label, sighting, *seen_at));
        merged(found)
    }

    pub fn problem(&self) -> Option<Problem> {
        self.sightings.lock().problem.clone()
    }

    /// Wakes whenever [`Discovery::peers`] or [`Discovery::problem`] may have changed.
    pub fn changes(&self) -> watch::Receiver<()> {
        self.changes.clone()
    }
}

/// A device that comes back can be there twice until its first announcement expires.
fn merged(found: impl Iterator<Item = DiscoveredPeer>) -> Vec<DiscoveredPeer> {
    let mut peers: Vec<DiscoveredPeer> = Vec::new();
    for peer in found {
        match peers.iter_mut().find(|known| known.id == peer.id) {
            Some(known) => known.addresses.extend(peer.addresses),
            None => peers.push(peer),
        }
    }
    peers
}

/// The beginning of a device's id, if its label contains one. Bonjour adds ` (2)` to a label that is
/// still taken. Anything else is no label of ours, and could pass for a device's name.
pub fn labelled_id(label: &str) -> Option<&str> {
    let id = label.strip_prefix("nl-")?.split(' ').next()?;
    (id.len() == 8 && id.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(id)
}

fn identify(roster: &FleetRoster, label: &str, sighting: &Sighting, seen_at: i64) -> Option<DiscoveredPeer> {
    let tag = |key| -> Option<[u8; 8]> { hex::decode(sighting.txt.get(key)?).ok()?.try_into().ok() };
    let by_tag = tag("m").and_then(|tag| roster.member_with_tag(tag, seen_at));
    let member = by_tag.or_else(|| {
        let short_id = labelled_id(label)?;
        let mut members = roster.active_members().map(|m| m.spki_hash);
        members.find(|hash| hash.device_id().short_display().eq_ignore_ascii_case(short_id))
    });
    if member == Some(roster.local_spki_hash) || sighting.addresses.is_empty() {
        return None;
    }
    if member.is_none() && labelled_id(label).is_none() {
        return None;
    }
    if sighting.txt.get("mode").is_some_and(|mode| mode == "f") {
        let ours = tag("tag").is_some_and(|tag| roster.matches_fleet_tag(tag, seen_at));
        if !ours || member.is_none() {
            return None;
        }
    }
    Some(DiscoveredPeer {
        id: labelled_id(label).map_or_else(|| label.to_owned(), |id| format!("nl-{}", id.to_ascii_lowercase())),
        name: sighting.txt.get("name").filter(|name| !name.trim().is_empty()).cloned(),
        member,
        addresses: sighting.addresses.iter().map(|ip| SocketAddr::from((*ip, sighting.port))).collect(),
    })
}

/// One TXT entry holds at most 255 bytes.
fn shorten(name: &str) -> &str {
    &name[..name.floor_char_boundary(200)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roster(name: &str) -> (DeviceKey, FleetRoster) {
        let key = DeviceKey::generate();
        let roster = FleetRoster::init_new(&key, name.into()).unwrap();
        (key, roster)
    }

    /// `b` seen by `a`, with `a` knowing `b` as its own device.
    fn paired() -> (FleetRoster, Arc<RwLock<FleetRoster>>) {
        let ((a_key, mut a), (b_key, mut b)) = (roster("a"), roster("b"));
        a.introduce_member(&a_key, b_key.spki_der().to_vec(), "b".into()).unwrap();
        b.apply_roster_update(&a.to_wire_update(), Some(a_key.spki_hash()));
        b.apply_presence_key_update(&a.current_presence_key_wire(), Some(a_key.spki_hash())).unwrap();
        (a, Arc::new(RwLock::new(b)))
    }

    fn see(viewer: &FleetRoster, ad: &Advertisement) -> Option<DiscoveredPeer> {
        let txt = ad.txt.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
        let sighting = Sighting { port: ad.port, txt, addresses: [Ipv4Addr::new(192, 168, 1, 7)].into() };
        identify(viewer, &ad.label, &sighting, now_unix_ms())
    }

    #[tokio::test]
    async fn each_visibility_shows_only_what_it_promises() {
        let (a, b) = paired();
        let b_id = b.read().local_spki_hash;
        let (_, stranger) = roster("stranger");
        let discovery = Discovery::start(b).unwrap();

        let open = discovery.advertisement(Visibility::Everyone, "Bob's Mac", 7).unwrap();
        assert_eq!(see(&a, &open).unwrap().member, Some(b_id));
        let seen = see(&stranger, &open).unwrap();
        assert_eq!((seen.name.as_deref(), seen.member), (Some("Bob's Mac"), None));

        let hidden = discovery.advertisement(Visibility::FleetOnly, "Bob's Mac", 7).unwrap();
        assert_eq!(see(&a, &hidden).unwrap().member, Some(b_id));
        assert_eq!(see(&stranger, &hidden), None);
        let published = format!("{hidden:?}").to_lowercase();
        assert!(!published.contains("bob") && !published.contains(&b_id.device_id().short_display().to_lowercase()));

        assert_eq!(discovery.advertisement(Visibility::Stealth, "Bob's Mac", 7), None);
    }

    /// People and the command line pick devices by name or label.
    #[test]
    fn a_label_cannot_pass_for_a_name() {
        let (_, viewer) = roster("viewer");
        let ad = |label: &str| Advertisement { label: label.into(), port: 7, txt: vec![("name", "x".into())] };
        for label in ["nl-0123abcd", "nl-0123ABCD (2)"] {
            assert_eq!(see(&viewer, &ad(label)).unwrap().id, "nl-0123abcd", "{label}");
        }
        let twice = ["nl-0123ABCD (2)", "nl-0123abcd"].map(|label| see(&viewer, &ad(label)).unwrap());
        let [once] = &merged(twice.into_iter())[..] else { panic!("one device is there twice") };
        assert_eq!(once.addresses.len(), 2);
        for label in ["Studio", "nl-", "nl-studio", "nl-0123abcdef", "nl-0123abcd\u{a0}x"] {
            assert_eq!(see(&viewer, &ad(label)), None, "{label}");
        }
    }

    #[test]
    fn long_names_are_cut_between_characters() {
        let name = "设".repeat(100);
        assert_eq!(shorten(&name), "设".repeat(66));
        assert_eq!(shorten("short"), "short");
    }

    /// Both backends must understand each other, over the real network stack.
    #[cfg(target_vendor = "apple")]
    #[tokio::test]
    async fn backends_find_each_other_and_notice_updates_and_goodbyes() {
        async fn wait(events: &mut mpsc::UnboundedReceiver<Event>, what: &str, wanted: impl Fn(&Event) -> bool) {
            let found = async { while !wanted(&events.recv().await.expect("backend runs")) {} };
            tokio::time::timeout(Duration::from_secs(30), found).await.unwrap_or_else(|_| panic!("no {what}"));
        }
        let unique = |suffix| format!("nl-test{}{suffix}", std::process::id());
        let ad = |label: &str, note: &str| Advertisement {
            label: label.into(),
            port: 4242,
            txt: vec![("mode", "e".into()), ("name", note.into())],
        };
        let has = |event: &Event, label: &str, note: &str| matches!(event, Event::Seen(l, s) if l == label && s.port == 4242 && s.txt["name"] == note && !s.addresses.is_empty());
        if if_addrs::get_if_addrs().unwrap().iter().all(|interface| interface.is_loopback()) {
            eprintln!("skipped: this machine is offline");
            return;
        }
        let (m_label, b_label) = (unique("m"), unique("b"));
        let (tx, mut m_events) = mpsc::unbounded_channel();
        let m = mdns::Backend::start(tx).unwrap();
        let (tx, mut b_events) = mpsc::unbounded_channel();
        let b = bonjour::Backend::start(tx).unwrap();
        m.advertise(Some(ad(&m_label, "one 设备")));
        b.advertise(Some(ad(&b_label, "two 设备")));
        tokio::join!(
            wait(&mut m_events, "Bonjour service", |e| has(e, &b_label, "two 设备")),
            wait(&mut b_events, "mDNS service", |e| has(e, &m_label, "one 设备")),
        );
        m.advertise(Some(ad(&m_label, "one again")));
        b.advertise(Some(ad(&b_label, "two again")));
        tokio::join!(
            wait(&mut m_events, "Bonjour update", |e| has(e, &b_label, "two again")),
            wait(&mut b_events, "mDNS update", |e| has(e, &m_label, "one again")),
        );
        m.advertise(None);
        drop(b);
        wait(&mut m_events, "Bonjour goodbye", |e| matches!(e, Event::Gone(l) if *l == b_label)).await;
    }
}
