//! What the engine remembers between runs.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use nearlane_discovery::Visibility;
use nearlane_identity::{FleetRoster, SpkiHash, now_unix_ms};
use redb::{Database, ReadableTable, TableDefinition};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::{ApiError, Direction, ErrorCode, Status, Transfer, TransferKind};
use crate::outbox::MAX_QUEUED_MS;

const SCHEMA_VERSION: u32 = 2;
const META: TableDefinition<&str, u32> = TableDefinition::new("meta");
const VALUES: TableDefinition<&str, &[u8]> = TableDefinition::new("kv_json");
const TRANSFERS: TableDefinition<&str, &[u8]> = TableDefinition::new("transfers");

const ROSTER: &str = "fleet_roster";
const SETTINGS: &str = "settings";
const BLOCKED: &str = "guest_blocklist";
const KNOWN: &str = "known_devices";

/// What the user chose. `None` follows the default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Settings {
    pub device_name: Option<String>,
    pub visibility: Visibility,
    pub receive_dir: Option<PathBuf>,
}

/// What one of the user's own devices last looked like.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Known {
    pub name: String,
    pub address: SocketAddr,
}

/// A transfer with what is needed to repeat it or to recognize a repetition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Record {
    pub transfer: Transfer,
    pub source: Option<Source>,
    /// The manifest of a received transfer, and the folder where it was going.
    #[serde(default)]
    pub root: Option<[u8; 32]>,
    #[serde(default)]
    pub folder: Option<PathBuf>,
}

impl Record {
    /// Where there may be a part of it that has arrived.
    pub fn staged_in(&self) -> Option<&PathBuf> {
        self.folder.as_ref().filter(|_| self.transfer.status != Status::Completed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Source {
    Files {
        paths: Vec<PathBuf>,
        follow_symlinks: bool,
    },
    /// Messages are never written to disk.
    #[serde(skip)]
    Text(String),
}

pub(crate) struct Store {
    db: Database,
}

impl<E: Into<redb::Error>> From<E> for StoreError {
    fn from(err: E) -> Self {
        Self(err.into().to_string())
    }
}

pub(crate) struct StoreError(String);

impl From<StoreError> for ApiError {
    fn from(err: StoreError) -> Self {
        Self::new(ErrorCode::StorageFailed, format!("state database: {}", err.0))
    }
}

impl Store {
    /// Open the database, upgrading it from version 0.1 after making a copy.
    pub fn open(path: &Path) -> Result<Self, ApiError> {
        let db = Database::create(path).map_err(|err| match err {
            redb::DatabaseError::DatabaseAlreadyOpen => {
                ApiError::new(ErrorCode::AlreadyRunning, "another process uses this data directory")
            }
            other => StoreError::from(other).into(),
        })?;
        let mut store = Self { db };
        match store.schema_version()? {
            Some(SCHEMA_VERSION) => {}
            None => store.write(|tx| {
                tx.open_table(VALUES)?;
                tx.open_table(TRANSFERS)?;
                tx.open_table(META)?.insert("schema_version", SCHEMA_VERSION)?;
                Ok(())
            })?,
            Some(1) => {
                drop(store);
                fs::copy(path, path.with_extension("v1.bak"))?;
                store = Self { db: Database::create(path).map_err(StoreError::from)? };
                store.upgrade_from_v1()?;
            }
            Some(newer) => {
                let detail = format!("state has version {newer}, this program supports {SCHEMA_VERSION}");
                return Err(ApiError::new(ErrorCode::NewerData, detail));
            }
        }
        Ok(store)
    }

    fn schema_version(&self) -> Result<Option<u32>, StoreError> {
        match self.db.begin_read()?.open_table(META) {
            Ok(meta) => Ok(meta.get("schema_version")?.map(|version| version.value())),
            Err(redb::TableError::TableDoesNotExist(_)) => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    fn write(&self, change: impl FnOnce(&redb::WriteTransaction) -> Result<(), StoreError>) -> Result<(), StoreError> {
        let tx = self.db.begin_write()?;
        change(&tx)?;
        Ok(tx.commit()?)
    }

    fn get<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>, ApiError> {
        let read = || -> Result<_, StoreError> {
            let value = self.db.begin_read()?.open_table(VALUES)?.get(key)?;
            Ok(value.map(|value| serde_json::from_slice(value.value())))
        };
        // Forgetting the user's devices or settings because of one bad byte would be worse than
        // not starting.
        let corrupt = |err| ApiError::new(ErrorCode::StorageFailed, format!("damaged entry {key}: {err}"));
        read()?.transpose().map_err(corrupt)
    }

    fn put(&self, key: &str, value: &impl Serialize) -> Result<(), ApiError> {
        let bytes = serde_json::to_vec(value).expect("our own types serialize");
        Ok(self.write(|tx| Ok(tx.open_table(VALUES)?.insert(key, &*bytes).map(drop)?))?)
    }

    pub fn roster(&self) -> Result<Option<FleetRoster>, ApiError> {
        self.get(ROSTER)
    }

    pub fn save_roster(&self, roster: &FleetRoster) -> Result<(), ApiError> {
        self.put(ROSTER, roster)
    }

    pub fn settings(&self) -> Result<Settings, ApiError> {
        Ok(self.get(SETTINGS)?.unwrap_or_default())
    }

    pub fn save_settings(&self, settings: &Settings) -> Result<(), ApiError> {
        self.put(SETTINGS, settings)
    }

    pub fn blocked(&self) -> Result<HashSet<SpkiHash>, ApiError> {
        Ok(self.get(BLOCKED)?.unwrap_or_default())
    }

    pub fn save_blocked(&self, blocked: &HashSet<SpkiHash>) -> Result<(), ApiError> {
        self.put(BLOCKED, blocked)
    }

    pub fn known(&self) -> Result<HashMap<SpkiHash, Known>, ApiError> {
        Ok(self.get(KNOWN)?.unwrap_or_default())
    }

    pub fn save_known(&self, known: &HashMap<SpkiHash, Known>) -> Result<(), ApiError> {
        self.put(KNOWN, known)
    }

    /// Oldest first. Entries that cannot be read are left out.
    pub fn transfers(&self) -> Result<Vec<Record>, ApiError> {
        let read = || -> Result<_, StoreError> {
            let mut records = Vec::new();
            for entry in self.db.begin_read()?.open_table(TRANSFERS)?.iter()? {
                records.extend(serde_json::from_slice::<Record>(entry?.1.value()).ok());
            }
            Ok(records)
        };
        let mut records = read()?;
        records.sort_by_key(|record| record.transfer.created_at_ms);
        Ok(records)
    }

    pub fn save_transfer(&self, record: &Record) -> Result<(), ApiError> {
        let mut record = record.clone();
        record.source = record.source.filter(|source| !matches!(source, Source::Text(_)));
        let bytes = serde_json::to_vec(&record).expect("our own types serialize");
        let id = &*record.transfer.id;
        Ok(self.write(|tx| Ok(tx.open_table(TRANSFERS)?.insert(id, &*bytes).map(drop)?))?)
    }

    pub fn remove_transfers<'a>(&self, ids: impl IntoIterator<Item = &'a str>) -> Result<(), ApiError> {
        Ok(self.write(|tx| {
            let mut table = tx.open_table(TRANSFERS)?;
            for id in ids {
                table.remove(id)?;
            }
            Ok(())
        })?)
    }

    fn upgrade_from_v1(&self) -> Result<(), ApiError> {
        const HISTORY: TableDefinition<&str, &[u8]> = TableDefinition::new("transfer_history");
        const QUEUE: TableDefinition<&str, &[u8]> = TableDefinition::new("offline_queue");
        Ok(self.write(|tx| {
            let parse = |bytes: &[u8]| serde_json::from_slice::<Value>(bytes).unwrap_or_default();
            let mut records = Vec::new();
            for (table, convert) in [(HISTORY, from_v1_history as fn(&Value) -> _), (QUEUE, from_v1_queue)] {
                for entry in tx.open_table(table)?.iter()? {
                    records.extend(convert(&parse(entry?.1.value())));
                }
                tx.delete_table(table)?;
            }
            let mut transfers = tx.open_table(TRANSFERS)?;
            for record in &records {
                let bytes = serde_json::to_vec(record).expect("our own types serialize");
                transfers.insert(&*record.transfer.id, &*bytes)?;
            }
            let mut values = tx.open_table(VALUES)?;
            let old = |key: &str| -> Result<Value, StoreError> {
                Ok(values.get(key)?.map(|value| parse(value.value())).unwrap_or_default())
            };
            let (app, policy) = (old("app_settings")?, old("receiver_policy")?);
            let text = |value: &Value| value.as_str().map(str::to_owned);
            let settings = Settings {
                // That name was the fallback when none could be found.
                device_name: text(&app["device_name"]).filter(|name| name != "Nearlane Device"),
                visibility: serde_json::from_value(app["visibility"].clone()).unwrap_or_default(),
                // Mobile apps decide on their own, and iOS moves their folders with every update.
                receive_dir: text(&policy["default_root"])
                    .filter(|_| !cfg!(any(target_os = "ios", target_os = "android")))
                    .map(PathBuf::from),
            };
            let bytes = serde_json::to_vec(&settings).expect("our own types serialize");
            values.insert(SETTINGS, &*bytes)?;
            for key in ["app_settings", "receiver_policy", "unicast_cache"] {
                values.remove(key)?;
            }
            tx.open_table(META)?.insert("schema_version", SCHEMA_VERSION)?;
            Ok(())
        })?)
    }
}

fn from_v1_history(old: &Value) -> Option<Record> {
    let text = |key: &str| old[key].as_str().map(str::to_owned);
    let number = |key: &str| old[key].as_u64().unwrap_or(0);
    let at = old["timestamp_ms"].as_i64()?;
    let status = match old["status"].as_str()? {
        "completed" => Status::Completed,
        "cancelled" => Status::Cancelled,
        _ => Status::Failed,
    };
    let bytes = number("total_bytes");
    let transfer = Transfer {
        id: text("transfer_id_hex")?,
        direction: if old["direction"] == "send" { Direction::Send } else { Direction::Receive },
        peer_id: text("peer_spki_hex")?,
        peer_name: text("peer_name")?,
        trusted: old["trust_mode"] == "fleet",
        status,
        entries_done: number("committed_entries"),
        entries_total: number("committed_entries") + number("rejected_entries"),
        bytes_done: if status == Status::Completed { bytes } else { 0 },
        bytes_total: bytes,
        rejected: number("rejected_entries"),
        skipped: number("skipped_entries"),
        saved: text("dest_path").map(PathBuf::from).into_iter().collect(),
        ..Transfer::new(at)
    };
    Some(Record { transfer, source: None, root: None, folder: None })
}

fn from_v1_queue(old: &Value) -> Option<Record> {
    let peer: SpkiHash = serde_json::from_value(old["target_spki_hash"].clone()).ok()?;
    let files = old["files"].as_array()?.iter();
    let paths: Vec<_> = files.filter_map(|file| Some(PathBuf::from(file["path"].as_str()?))).collect();
    let name = |path: &PathBuf| Some(path.file_name()?.to_string_lossy().into_owned());
    // Version 0.1 never sent what was queued. Files from long ago would come as a surprise now.
    let created_at_ms = old["created_at_ms"].as_i64()?;
    let waiting = matches!(old["status"].as_str(), Some("Pending" | "Delivering") | None)
        && now_unix_ms() - created_at_ms <= MAX_QUEUED_MS;
    let transfer = Transfer {
        status: if waiting { Status::Queued } else { Status::Failed },
        id: hex::encode(serde_json::from_value::<[u8; 16]>(old["transfer_id"].clone()).ok()?),
        peer_id: peer.to_hex(),
        peer_name: old["target_device_name"].as_str()?.to_owned(),
        trusted: true,
        items: paths.iter().filter_map(name).collect(),
        can_retry: true,
        ..Transfer::new(created_at_ms)
    };
    Some(Record { transfer, source: Some(Source::Files { paths, follow_symlinks: false }), root: None, folder: None })
}

impl Transfer {
    pub(crate) fn new(created_at_ms: i64) -> Self {
        Self {
            id: String::new(),
            direction: Direction::Send,
            kind: TransferKind::Files,
            peer_id: String::new(),
            peer_name: String::new(),
            trusted: false,
            status: Status::Queued,
            error: None,
            items: Vec::new(),
            entries_done: 0,
            entries_total: 0,
            bytes_done: 0,
            bytes_total: 0,
            bytes_per_sec: 0,
            rejected: 0,
            skipped: 0,
            saved: Vec::new(),
            code: None,
            can_retry: false,
            created_at_ms,
            updated_at_ms: created_at_ms,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Write entries as version 0.1.4 did.
    fn v1(path: &Path, tables: &[(&str, &[(&str, Value)])]) {
        let db = Database::create(path).unwrap();
        let tx = db.begin_write().unwrap();
        tx.open_table(META).unwrap().insert("schema_version", 1).unwrap();
        for (name, entries) in tables {
            let mut table = tx.open_table(TableDefinition::<&str, &[u8]>::new(name)).unwrap();
            for (key, value) in *entries {
                table.insert(*key, &*serde_json::to_vec(value).unwrap()).unwrap();
            }
        }
        tx.commit().unwrap();
    }

    #[test]
    fn version_1_keeps_settings_history_and_waiting_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.redb");
        let peer = SpkiHash([7; 32]);
        let sent = json!({
            "transfer_id_hex": "aa", "direction": "send", "peer_name": "Studio", "peer_spki_hex": peer.to_hex(),
            "trust_mode": "fleet", "status": "completed", "total_bytes": 10, "committed_entries": 2,
            "rejected_entries": 1, "skipped_entries": 0, "timestamp_ms": 5, "dest_path": null,
        });
        let waiting = json!({
            "id": "x", "transfer_id": vec![1; 16], "target_spki_hash": peer, "target_device_name": "Phone",
            "files": [{ "path": "/a/b.txt", "size": 1, "mtime_ns": 0, "is_dir": false }],
            "created_at_ms": now_unix_ms(), "status": "Pending",
        });
        let mut forgotten = waiting.clone();
        (forgotten["transfer_id"], forgotten["created_at_ms"]) = (json!(vec![2; 16]), json!(6));
        let mut failed = waiting.clone();
        (failed["transfer_id"], failed["status"]) = (json!(vec![3; 16]), json!("Failed"));
        v1(
            &path,
            &[
                (
                    "kv_json",
                    &[
                        (
                            "app_settings",
                            json!({ "device_name": "Desk", "visibility": "FleetOnly", "listen_port": 53318 }),
                        ),
                        ("receiver_policy", json!({ "default_root": "/files", "delivery_roots": [] })),
                        ("guest_blocklist", json!([peer])),
                    ],
                ),
                ("transfer_history", &[("1", sent), ("2", json!("damaged"))]),
                ("offline_queue", &[("1", waiting), ("2", forgotten), ("3", failed)]),
            ],
        );

        let store = Store::open(&path).ok().unwrap();
        let settings = store.settings().unwrap();
        assert_eq!(settings.device_name.as_deref(), Some("Desk"));
        assert_eq!(settings.visibility, Visibility::FleetOnly);
        assert_eq!(settings.receive_dir, Some("/files".into()));
        assert_eq!(store.blocked().unwrap(), HashSet::from([peer]));
        let transfers = store.transfers().unwrap();
        let [sent, forgotten, rest @ ..] = &transfers[..] else { panic!("{transfers:?}") };
        let (failed, waiting) = if rest[0].transfer.id == "03".repeat(16) { (0, 1) } else { (1, 0) };
        let (failed, waiting) = (&rest[failed], &rest[waiting]);
        // Nobody expects these to arrive any more, but they can be sent again.
        for record in [forgotten, failed] {
            assert_eq!((record.transfer.status, record.transfer.can_retry), (Status::Failed, true));
        }
        assert_eq!(
            (sent.transfer.status, sent.transfer.rejected, &*sent.transfer.peer_name),
            (Status::Completed, 1, "Studio")
        );
        assert_eq!((waiting.transfer.status, &waiting.transfer.items[..]), (Status::Queued, &["b.txt".to_owned()][..]));
        let paths = vec!["/a/b.txt".into()];
        assert_eq!(waiting.source, Some(Source::Files { paths, follow_symlinks: false }));

        // The copy still opens with the old version, and the upgrade happens once.
        drop(store);
        let copy = Database::create(path.with_extension("v1.bak")).unwrap();
        let version =
            copy.begin_read().unwrap().open_table(META).unwrap().get("schema_version").unwrap().unwrap().value();
        assert_eq!(version, 1);
        assert_eq!(Store::open(&path).ok().unwrap().transfers().unwrap(), transfers);
    }

    #[test]
    fn data_of_a_newer_version_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.redb");
        drop(Store::open(&path).ok().unwrap());
        let db = Database::create(&path).unwrap();
        let tx = db.begin_write().unwrap();
        tx.open_table(META).unwrap().insert("schema_version", SCHEMA_VERSION + 1).unwrap();
        tx.commit().unwrap();
        drop(db);
        assert_eq!(Store::open(&path).err().unwrap().code, ErrorCode::NewerData);
    }
}
