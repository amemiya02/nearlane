//! CI Gate §8.1 Nightly #3: Power-Loss & Crash Boundary Replay Verification (§1.1 #4, §6.1).

#[cfg(test)]
mod tests {
    use std::fs;

    use nearlane_proto::{ManifestEntry, entry_kind};
    use nearlane_storage::{
        CommitPhase, ConflictPolicy, ReceiveStorageSession, SecurityMetadataPolicy,
        StorageTargetMode, read_journal, recover_staging_dirs, write_journal_atomic,
    };
    use tempfile::TempDir;

    #[test]
    fn powerloss_before_synced_never_exposes_partial_files_and_allows_resume() {
        let tmp = TempDir::new().unwrap();
        let dest = tmp.path().join("Nearlane");
        let tid = [0xA1; 16];
        let root = [0xB2; 32];

        {
            let mut s = ReceiveStorageSession::open_or_resume(
                tid,
                root,
                dest.clone(),
                None,
                2,
                10,
                5,
                StorageTargetMode::NativeAtomic,
                ConflictPolicy::AutoRename,
                SecurityMetadataPolicy::fleet_default(),
                0,
            )
            .unwrap();
            s.ingest_manifest_entries(
                vec![
                    ManifestEntry {
                        index: 0,
                        kind: entry_kind::SMALL_FILE,
                        rel_path: "a.txt".into(),
                        size: 5,
                        mtime_ns: 0,
                        exec: false,
                    },
                    ManifestEntry {
                        index: 1,
                        kind: entry_kind::SMALL_FILE,
                        rel_path: "b.txt".into(),
                        size: 5,
                        mtime_ns: 0,
                        exec: false,
                    },
                ],
                root,
            )
            .unwrap();
            s.write_verified_arena(&[(0, b"alpha")]).unwrap();
            s.flush_checkpoint().unwrap();
            // Simulate abrupt power loss before b.txt arrives!
        }

        // Invariant §1.1 #4: ZERO partial files exist in dest root!
        assert!(!dest.join("a.txt").exists());
        assert!(!dest.join("b.txt").exists());

        // Recovery preserves resumable Staging session
        let rep = recover_staging_dirs(&dest).unwrap();
        assert_eq!(rep.preserved_resumable_sessions.len(), 1);
        assert!(!dest.join("a.txt").exists());

        // Resume same transfer_id, send only b.txt, commit!
        let mut s2 = ReceiveStorageSession::open_or_resume(
            tid,
            root,
            dest.clone(),
            None,
            2,
            10,
            5,
            StorageTargetMode::NativeAtomic,
            ConflictPolicy::AutoRename,
            SecurityMetadataPolicy::fleet_default(),
            0,
        )
        .unwrap();
        assert!(s2.journal.completed_small_files.contains(&0));
        assert!(!s2.journal.completed_small_files.contains(&1));
        s2.write_verified_arena(&[(1, b"bravo")]).unwrap();
        let ack = s2.commit().unwrap();
        assert_eq!(ack.committed_entries, 2);
        assert_eq!(fs::read(dest.join("a.txt")).unwrap(), b"alpha");
        assert_eq!(fs::read(dest.join("b.txt")).unwrap(), b"bravo");
    }

    #[test]
    fn powerloss_mid_top_level_rename_completes_idempotently_on_restart() {
        let tmp = TempDir::new().unwrap();
        let dest = tmp.path().join("Nearlane");
        let tid = [0xC3; 16];
        let root = [0xD4; 32];

        let staging_dir;
        {
            let mut s = ReceiveStorageSession::open_or_resume(
                tid,
                root,
                dest.clone(),
                None,
                2,
                10,
                5,
                StorageTargetMode::NativeAtomic,
                ConflictPolicy::AutoRename,
                SecurityMetadataPolicy::fleet_default(),
                0,
            )
            .unwrap();
            s.ingest_manifest_entries(
                vec![
                    ManifestEntry {
                        index: 0,
                        kind: entry_kind::SMALL_FILE,
                        rel_path: "first.txt".into(),
                        size: 5,
                        mtime_ns: 0,
                        exec: false,
                    },
                    ManifestEntry {
                        index: 1,
                        kind: entry_kind::SMALL_FILE,
                        rel_path: "second.txt".into(),
                        size: 5,
                        mtime_ns: 0,
                        exec: false,
                    },
                ],
                root,
            )
            .unwrap();
            s.write_verified_arena(&[(0, b"11111"), (1, b"22222")]).unwrap();
            s.flush_checkpoint().unwrap();

            // Simulate power loss AFTER SYNCED and AFTER moving first.txt, BEFORE moving second.txt or updating journal!
            s.journal.phase = CommitPhase::Synced;
            write_journal_atomic(&s.staging_dir, &s.journal).unwrap();
            fs::rename(s.staging_dir.join("payload/first.txt"), dest.join("first.txt")).unwrap();
            staging_dir = s.staging_dir.clone();
        }

        assert!(dest.join("first.txt").exists());
        assert!(!dest.join("second.txt").exists());

        let rep = recover_staging_dirs(&dest).unwrap();
        assert_eq!(rep.completed_synced_sessions.len(), 1);
        assert!(!staging_dir.exists());
        assert_eq!(fs::read(dest.join("first.txt")).unwrap(), b"11111");
        assert_eq!(fs::read(dest.join("second.txt")).unwrap(), b"22222");
    }

    #[test]
    fn garbage_collects_expired_72h_staging_dirs() {
        let tmp = TempDir::new().unwrap();
        let dest = tmp.path().join("Nearlane");
        let tid = [0xE5; 16];
        let staging_dir;
        {
            let mut s = ReceiveStorageSession::open_or_resume(
                tid,
                [0; 32],
                dest.clone(),
                None,
                1,
                4,
                4,
                StorageTargetMode::NativeAtomic,
                ConflictPolicy::AutoRename,
                SecurityMetadataPolicy::guest(),
                0,
            )
            .unwrap();
            // Backdate activity by 100 hours (> 72h GC threshold)
            s.journal.last_activity_unix_secs = s.journal.last_activity_unix_secs.saturating_sub(100 * 3600);
            write_journal_atomic(&s.staging_dir, &s.journal).unwrap();
            staging_dir = s.staging_dir.clone();
        }
        assert!(read_journal(&staging_dir).is_ok());
        let rep = recover_staging_dirs(&dest).unwrap();
        assert_eq!(rep.garbage_collected_sessions.len(), 1);
        assert!(!staging_dir.exists());
    }
}
