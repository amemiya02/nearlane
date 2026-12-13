//! Versioned `redb` State Store with Backup-Before-Migrate and No-Downgrade Enforcement (§10.2).

use std::fs;
use std::path::{Path, PathBuf};

use nearlane_discovery::UnicastProbeCache;
use nearlane_identity::{FleetRoster, SpkiHash};
use redb::{Database, ReadableTable, TableDefinition};
use serde::{Deserialize, Serialize};

use crate::CoreError;
use crate::policy::ReceiverPolicyConfig;
use crate::queue::OfflineQueueItem;

pub const CURRENT_SCHEMA_VERSION: u32 = 1;

const META_TABLE: TableDefinition<&str, u32> = TableDefinition::new("meta");
const KV_JSON_TABLE: TableDefinition<&str, &[u8]> = TableDefinition::new("kv_json");
const HISTORY_TABLE: TableDefinition<&str, &[u8]> = TableDefinition::new("transfer_history");
const QUEUE_TABLE: TableDefinition<&str, &[u8]> = TableDefinition::new("offline_queue");

const KEY_ROSTER: &str = "fleet_roster";
const KEY_POLICY: &str = "receiver_policy";
const KEY_UNICAST_CACHE: &str = "unicast_cache";
const KEY_SETTINGS: &str = "app_settings";
const KEY_BLOCKLIST: &str = "guest_blocklist";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub device_name: String,
    pub visibility: nearlane_discovery::VisibilityMode,
    pub listen_port: u16,
    pub allow_vpn: bool,
    pub allow_vm: bool,
    pub language_override: Option<String>,
    pub enable_webportal: bool,
    pub enable_localsend_compat: bool,
    pub enable_clipboard_sync: bool,
    pub enable_ble_beacon: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            device_name: default_hostname(),
            visibility: nearlane_discovery::VisibilityMode::Everyone,
            listen_port: nearlane_proto::DEFAULT_QUIC_PORT,
            allow_vpn: false,
            allow_vm: false,
            language_override: None,
            // D7: Phase 4 features default OFF
            enable_webportal: false,
            enable_localsend_compat: false,
            enable_clipboard_sync: false,
            enable_ble_beacon: false,
        }
    }
}

fn default_hostname() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "Nearlane Device".into())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferHistoryRecord {
    pub transfer_id_hex: String,
    pub direction: String, // "send" | "receive"
    pub peer_name: String,
    pub peer_spki_hex: String,
    pub trust_mode: String, // "fleet" | "guest" | "webportal" | "localsend"
    pub status: String,     // "completed" | "failed" | "cancelled"
    pub total_bytes: u64,
    pub committed_entries: u64,
    pub rejected_entries: u64,
    pub skipped_entries: u64,
    pub timestamp_ms: i64,
    pub dest_path: Option<String>,
}

/// Exclusive owner of the Nearlane `redb` database (§4.1, §4.2, §10.2).
pub struct StateStore {
    db: Database,
    #[allow(dead_code)]
    path: PathBuf,
}

impl StateStore {
    /// Open or create the `redb` state store, enforcing schema version rules (§10.2):
    /// - Newer schema version -> fail cleanly with `CoreError::DbNewerVersion` (never downgrade!)
    /// - Older schema version -> backup database file before forward migration
    pub fn open(path: &Path) -> Result<Self, CoreError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let existed = path.exists();
        let db = Database::create(path).map_err(|e| CoreError::Db(e.to_string()))?;

        // Ensure tables exist and inspect schema_version
        let existing_version = {
            let rtx = db.begin_read().map_err(|e| CoreError::Db(e.to_string()))?;
            match rtx.open_table(META_TABLE) {
                Ok(t) => t
                    .get("schema_version")
                    .map_err(|e| CoreError::Db(e.to_string()))?
                    .map(|g| g.value()),
                Err(_) => None,
            }
        };

        if let Some(ver) = existing_version {
            if ver > CURRENT_SCHEMA_VERSION {
                return Err(CoreError::DbNewerVersion {
                    found: ver,
                    supported: CURRENT_SCHEMA_VERSION,
                });
            }
            if ver < CURRENT_SCHEMA_VERSION && existed {
                // Backup before forward migration (§10.2)
                let backup = path.with_extension(format!("redb.v{ver}.bak"));
                let _ = fs::copy(path, backup);
            }
        }

        {
            let wtx = db.begin_write().map_err(|e| CoreError::Db(e.to_string()))?;
            {
                let mut meta = wtx.open_table(META_TABLE).map_err(|e| CoreError::Db(e.to_string()))?;
                meta.insert("schema_version", CURRENT_SCHEMA_VERSION)
                    .map_err(|e| CoreError::Db(e.to_string()))?;
                let _ = wtx.open_table(KV_JSON_TABLE).map_err(|e| CoreError::Db(e.to_string()))?;
                let _ = wtx.open_table(HISTORY_TABLE).map_err(|e| CoreError::Db(e.to_string()))?;
                let _ = wtx.open_table(QUEUE_TABLE).map_err(|e| CoreError::Db(e.to_string()))?;
            }
            wtx.commit().map_err(|e| CoreError::Db(e.to_string()))?;
        }

        Ok(Self {
            db,
            path: path.to_path_buf(),
        })
    }

    fn get_json<T: for<'de> Deserialize<'de>>(&self, key: &str) -> Result<Option<T>, CoreError> {
        let rtx = self.db.begin_read().map_err(|e| CoreError::Db(e.to_string()))?;
        let table = rtx.open_table(KV_JSON_TABLE).map_err(|e| CoreError::Db(e.to_string()))?;
        match table.get(key).map_err(|e| CoreError::Db(e.to_string()))? {
            Some(val) => Ok(Some(serde_json::from_slice(val.value())?)),
            None => Ok(None),
        }
    }

    fn put_json<T: Serialize>(&self, key: &str, value: &T) -> Result<(), CoreError> {
        let bytes = serde_json::to_vec(value)?;
        let wtx = self.db.begin_write().map_err(|e| CoreError::Db(e.to_string()))?;
        {
            let mut table = wtx
                .open_table(KV_JSON_TABLE)
                .map_err(|e| CoreError::Db(e.to_string()))?;
            table
                .insert(key, bytes.as_slice())
                .map_err(|e| CoreError::Db(e.to_string()))?;
        }
        wtx.commit().map_err(|e| CoreError::Db(e.to_string()))?;
        Ok(())
    }

    pub fn load_roster(&self) -> Result<Option<FleetRoster>, CoreError> {
        self.get_json(KEY_ROSTER)
    }

    pub fn save_roster(&self, roster: &FleetRoster) -> Result<(), CoreError> {
        self.put_json(KEY_ROSTER, roster)
    }

    pub fn load_settings(&self) -> Result<AppSettings, CoreError> {
        Ok(self.get_json(KEY_SETTINGS)?.unwrap_or_default())
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<(), CoreError> {
        self.put_json(KEY_SETTINGS, settings)
    }

    pub fn load_policy(&self) -> Result<ReceiverPolicyConfig, CoreError> {
        Ok(self.get_json(KEY_POLICY)?.unwrap_or_default())
    }

    pub fn save_policy(&self, policy: &ReceiverPolicyConfig) -> Result<(), CoreError> {
        self.put_json(KEY_POLICY, policy)
    }

    pub fn load_unicast_cache(&self) -> Result<UnicastProbeCache, CoreError> {
        Ok(self.get_json(KEY_UNICAST_CACHE)?.unwrap_or_default())
    }

    pub fn save_unicast_cache(&self, cache: &UnicastProbeCache) -> Result<(), CoreError> {
        self.put_json(KEY_UNICAST_CACHE, cache)
    }

    pub fn load_guest_blocklist(&self) -> Result<Vec<SpkiHash>, CoreError> {
        Ok(self.get_json(KEY_BLOCKLIST)?.unwrap_or_default())
    }

    pub fn save_guest_blocklist(&self, list: &[SpkiHash]) -> Result<(), CoreError> {
        self.put_json(KEY_BLOCKLIST, &list)
    }

    pub fn append_history(&self, rec: &TransferHistoryRecord) -> Result<(), CoreError> {
        let bytes = serde_json::to_vec(rec)?;
        let key = format!("{:020}-{}", rec.timestamp_ms, rec.transfer_id_hex);
        let wtx = self.db.begin_write().map_err(|e| CoreError::Db(e.to_string()))?;
        {
            let mut table = wtx
                .open_table(HISTORY_TABLE)
                .map_err(|e| CoreError::Db(e.to_string()))?;
            table
                .insert(key.as_str(), bytes.as_slice())
                .map_err(|e| CoreError::Db(e.to_string()))?;
        }
        wtx.commit().map_err(|e| CoreError::Db(e.to_string()))?;
        Ok(())
    }

    pub fn list_history(&self, limit: usize) -> Result<Vec<TransferHistoryRecord>, CoreError> {
        let rtx = self.db.begin_read().map_err(|e| CoreError::Db(e.to_string()))?;
        let table = rtx.open_table(HISTORY_TABLE).map_err(|e| CoreError::Db(e.to_string()))?;
        let mut items = Vec::new();
        for entry in table.iter().map_err(|e| CoreError::Db(e.to_string()))?.rev() {
            let (_, val) = entry.map_err(|e| CoreError::Db(e.to_string()))?;
            if let Ok(rec) = serde_json::from_slice::<TransferHistoryRecord>(val.value()) {
                items.push(rec);
                if items.len() >= limit {
                    break;
                }
            }
        }
        Ok(items)
    }

    pub fn save_queue_item(&self, item: &OfflineQueueItem) -> Result<(), CoreError> {
        let bytes = serde_json::to_vec(item)?;
        let wtx = self.db.begin_write().map_err(|e| CoreError::Db(e.to_string()))?;
        {
            let mut table = wtx
                .open_table(QUEUE_TABLE)
                .map_err(|e| CoreError::Db(e.to_string()))?;
            table
                .insert(item.id.as_str(), bytes.as_slice())
                .map_err(|e| CoreError::Db(e.to_string()))?;
        }
        wtx.commit().map_err(|e| CoreError::Db(e.to_string()))?;
        Ok(())
    }

    pub fn remove_queue_item(&self, id: &str) -> Result<bool, CoreError> {
        let wtx = self.db.begin_write().map_err(|e| CoreError::Db(e.to_string()))?;
        let removed = {
            let mut table = wtx
                .open_table(QUEUE_TABLE)
                .map_err(|e| CoreError::Db(e.to_string()))?;
            table
                .remove(id)
                .map_err(|e| CoreError::Db(e.to_string()))?
                .is_some()
        };
        wtx.commit().map_err(|e| CoreError::Db(e.to_string()))?;
        Ok(removed)
    }

    pub fn list_queue_items(&self) -> Result<Vec<OfflineQueueItem>, CoreError> {
        let rtx = self.db.begin_read().map_err(|e| CoreError::Db(e.to_string()))?;
        let table = rtx.open_table(QUEUE_TABLE).map_err(|e| CoreError::Db(e.to_string()))?;
        let mut items = Vec::new();
        for entry in table.iter().map_err(|e| CoreError::Db(e.to_string()))? {
            let (_, val) = entry.map_err(|e| CoreError::Db(e.to_string()))?;
            if let Ok(item) = serde_json::from_slice::<OfflineQueueItem>(val.value()) {
                items.push(item);
            }
        }
        Ok(items)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn rejects_newer_schema_version_explicitly() {
        let tmp = TempDir::new().unwrap();
        let db_path = tmp.path().join("state.redb");
        {
            let db = Database::create(&db_path).unwrap();
            let wtx = db.begin_write().unwrap();
            {
                let mut meta = wtx.open_table(META_TABLE).unwrap();
                meta.insert("schema_version", CURRENT_SCHEMA_VERSION + 5).unwrap();
            }
            wtx.commit().unwrap();
        }
        let err = StateStore::open(&db_path).err().expect("must fail on newer schema");
        assert!(matches!(err, CoreError::DbNewerVersion { .. }));
    }
}
