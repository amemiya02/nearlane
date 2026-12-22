//! Receiving files safely.
//!
//! - **Atomic**: a file appears in the receive folder only once it is complete and verified, and
//!   nothing is ever overwritten or written outside that folder.
//! - **Durable**: once a transfer is acknowledged, it survives power loss.

mod path_rules;
mod quarantine;
mod safe_io;
mod session;

pub use path_rules::{
    PathRuleError, STAGING_DIR_PREFIX, canonical_collision_key, increment_conflict_name, is_executable_filename,
    portable_name, validate_rel_path,
};
pub use quarantine::MetadataPolicy;
pub use safe_io::read_exact_at;
pub use session::{
    Announced, CommitReport, DEFAULT_SPACE_RESERVE_BYTES, ManifestBuilder, Opened, Progress, ReceiveOptions, Recovered,
    RecoveryReport, StagingSession, StorageError, discard_staged, recover_staging_dirs,
};
