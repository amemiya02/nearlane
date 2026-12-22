use proptest::prelude::*;
use tempfile::TempDir;

use super::*;

const CHUNK: usize = CHUNK_SIZE as usize;

fn options(dest: &Path) -> ReceiveOptions {
    ReceiveOptions { dest_root: dest.into(), metadata: MetadataPolicy::GUEST, space_reserve_bytes: 0 }
}

fn entry(index: u32, kind: u8, path: &str, size: u64) -> ManifestEntry {
    ManifestEntry { index, kind, rel_path: path.into(), size, mtime_ns: 1_700_000_000_000_000_000, exec: false }
}

fn small(index: u32, path: &str, size: u64) -> ManifestEntry {
    entry(index, entry_kind::SMALL_FILE, path, size)
}

fn large(index: u32, path: &str, size: usize) -> ManifestEntry {
    entry(index, entry_kind::LARGE_FILE, path, size as u64)
}

fn builder(key: [u8; 16], id: [u8; 32], announced: Announced, options: ReceiveOptions) -> Result<ManifestBuilder> {
    match ManifestBuilder::open(key, id, announced, options)? {
        Opened::Ready(builder) => Ok(builder),
        Opened::Stored(report) => panic!("was stored already: {report:?}"),
    }
}

fn open(dest: &Path, manifest_id: u8, entries: Vec<ManifestEntry>) -> Result<StagingSession> {
    let announced = Announced { entries: entries.len() as u64, bytes: entries.iter().map(|e| e.size).sum() };
    let mut builder = builder([7; 16], [manifest_id; 32], announced, options(dest))?;
    builder.add_page(entries)?;
    builder.finish(&AtomicBool::new(false))
}

fn hash(data: &[u8]) -> [u8; 32] {
    *blake3::hash(data).as_bytes()
}

fn send_chunks(session: &StagingSession, index: u32, data: &[u8], chunks: impl IntoIterator<Item = usize>) {
    for chunk in chunks {
        let part = data.chunks(CHUNK).nth(chunk).unwrap();
        session.write_chunk(index, chunk as u32, hash(part), part).unwrap();
    }
}

fn root_of(data: &[u8]) -> [u8; 32] {
    compute_hashlist_root(&data.chunks(CHUNK).map(hash).collect::<Vec<_>>())
}

fn visible(dest: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dest)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| !n.starts_with(STAGING_DIR_PREFIX))
        .collect();
    names.sort();
    names
}

fn staging_dirs(dest: &Path) -> usize {
    fs::read_dir(dest).unwrap().count() - visible(dest).len()
}

fn sample(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i / 7 % 251) as u8).collect()
}

#[test]
fn a_complete_transfer_lands_with_contents_and_mtime() {
    let tmp = TempDir::new().unwrap();
    let movie = sample(CHUNK * 2 + 5);
    let session = open(
        tmp.path(),
        1,
        vec![
            entry(0, entry_kind::DIRECTORY, "trip", 0),
            entry(1, entry_kind::DIRECTORY, "trip/empty", 0),
            small(2, "trip/notes/a.txt", 3),
            large(3, "movie.mov", movie.len()),
        ],
    )
    .unwrap();
    session.write_small(&[(2, b"abc")]).unwrap();
    send_chunks(&session, 3, &movie, [2, 0, 1]);
    session.seal(3, 3, root_of(&movie)).unwrap();
    let report = session.commit().unwrap();

    assert_eq!((report.committed_entries, report.rejected_total), (4, 0));
    assert_eq!(report.saved, [tmp.path().join("trip"), tmp.path().join("movie.mov")]);
    assert_eq!(fs::read(tmp.path().join("trip/notes/a.txt")).unwrap(), b"abc");
    assert!(tmp.path().join("trip/empty").is_dir());
    assert!(fs::read(tmp.path().join("movie.mov")).unwrap() == movie);
    let mtime = fs::metadata(tmp.path().join("movie.mov")).unwrap().modified().unwrap();
    assert_eq!(mtime.duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs(), 1_700_000_000);
    assert_eq!(staging_dirs(tmp.path()), 0);
}

#[test]
fn nothing_is_exposed_until_every_item_is_complete() {
    let movie = sample(CHUNK * 2);
    let files = || vec![small(0, "a", 1), small(1, "b", 1), large(2, "movie.mov", CHUNK * 2)];
    let steps: [&dyn Fn(&StagingSession); 3] = [
        // One small file missing.
        &|s| {
            s.write_small(&[(0, b"x")]).unwrap();
            send_chunks(s, 2, &movie, 0..2);
            s.seal(2, 2, root_of(&movie)).unwrap();
        },
        // One chunk missing.
        &|s| {
            s.write_small(&[(0, b"x"), (1, b"y")]).unwrap();
            send_chunks(s, 2, &movie, [1]);
        },
        // All chunks present, but the sender never vouched for the whole file.
        &|s| {
            s.write_small(&[(0, b"x"), (1, b"y")]).unwrap();
            send_chunks(s, 2, &movie, 0..2);
        },
    ];
    for step in steps {
        let tmp = TempDir::new().unwrap();
        let session = open(tmp.path(), 1, files()).unwrap();
        step(&session);
        assert!(matches!(session.commit(), Err(StorageError::Incomplete { missing: 1 })));
        assert!(visible(tmp.path()).is_empty());
    }
}

#[test]
fn a_file_that_fails_its_seal_cannot_be_committed_or_resumed() {
    let tmp = TempDir::new().unwrap();
    let movie = sample(CHUNK * 2);
    let files = || vec![small(0, "a", 1), large(1, "movie.mov", CHUNK * 2)];
    let session = open(tmp.path(), 1, files()).unwrap();
    session.write_small(&[(0, b"x")]).unwrap();
    send_chunks(&session, 1, &movie, 0..2);
    assert!(matches!(session.seal(1, 2, [0; 32]), Err(StorageError::IntegrityMismatch(_))));
    assert_eq!(session.progress(), Progress { entries_done: 1, bytes_done: 1 });
    assert!(matches!(session.commit(), Err(StorageError::Incomplete { missing: 1 })));
    assert!(visible(tmp.path()).is_empty());

    let session = open(tmp.path(), 1, files()).unwrap();
    assert!(session.completed_chunks().is_empty());
}

#[test]
fn resuming_keeps_only_data_that_still_verifies() {
    let tmp = TempDir::new().unwrap();
    let movie = sample(CHUNK * 3);
    let files = || vec![small(0, "a", 1), small(1, "b", 1), large(2, "movie.mov", CHUNK * 3)];
    let session = open(tmp.path(), 1, files()).unwrap();
    session.write_small(&[(0, b"x"), (1, b"y")]).unwrap();
    send_chunks(&session, 2, &movie, 0..2);
    let staged = session.payload.path().to_path_buf();
    drop(session);

    // What a power loss can do: lose file contents, and tear the end of the log.
    fs::write(staged.join("b"), b"?").unwrap();
    let file = OpenOptions::new().write(true).open(staged.join("movie.mov")).unwrap();
    write_all_at(&file, 10, b"damage").unwrap();
    let log = staged.with_file_name("progress");
    OpenOptions::new().append(true).open(log).unwrap().write_all(&[9; 17]).unwrap();

    let session = open(tmp.path(), 1, files()).unwrap();
    assert!(session.has_small(0) && !session.has_small(1));
    assert_eq!(session.completed_chunks(), [(2, vec![false, true, false])]);
    session.write_small(&[(1, b"y")]).unwrap();
    send_chunks(&session, 2, &movie, [0, 2]);
    session.seal(2, 3, root_of(&movie)).unwrap();
    session.commit().unwrap();
    assert!(fs::read(tmp.path().join("movie.mov")).unwrap() == movie);
    assert_eq!(fs::read(tmp.path().join("b")).unwrap(), b"y");
}

#[test]
fn a_changed_manifest_starts_over_instead_of_colliding_with_itself() {
    let tmp = TempDir::new().unwrap();
    let session = open(tmp.path(), 1, vec![small(0, "a.txt", 1)]).unwrap();
    session.write_small(&[(0, b"x")]).unwrap();
    drop(session);
    let session = open(tmp.path(), 2, vec![small(0, "a.txt", 2)]).unwrap();
    assert!(!session.has_small(0));
    session.write_small(&[(0, b"xy")]).unwrap();
    let report = session.commit().unwrap();
    assert_eq!(report.rejected_total, 0);
    assert_eq!(fs::read(tmp.path().join("a.txt")).unwrap(), b"xy");
}

#[test]
fn existing_files_are_never_replaced() {
    let tmp = TempDir::new().unwrap();
    fs::write(tmp.path().join("a.txt"), "mine").unwrap();
    fs::write(tmp.path().join("a (2).txt"), "mine too").unwrap();
    let session = open(tmp.path(), 1, vec![small(0, "a.txt", 3)]).unwrap();
    session.write_small(&[(0, b"new")]).unwrap();
    assert_eq!(session.commit().unwrap().saved, [tmp.path().join("a (3).txt")]);
    assert_eq!(fs::read_to_string(tmp.path().join("a.txt")).unwrap(), "mine");
}

#[test]
fn unsafe_and_colliding_paths_are_skipped_without_failing_the_rest() {
    let tmp = TempDir::new().unwrap();
    let session = open(
        tmp.path(),
        1,
        vec![small(0, "../evil", 1), small(1, "Ok.txt", 1), small(2, "ok.TXT", 1), entry(3, 99, "odd", 0)],
    )
    .unwrap();
    session.write_small(&[(0, b"!"), (1, b"x"), (2, b"!")]).unwrap();
    let report = session.commit().unwrap();
    assert_eq!((report.committed_entries, report.rejected_total), (1, 3));
    let reasons: Vec<_> = report.rejected.iter().map(|r| r.reason).collect();
    use reject_reason::{PATH_COLLISION, PATH_INVALID};
    assert_eq!(reasons, [PATH_INVALID, PATH_COLLISION, PATH_INVALID]);
    assert_eq!(visible(tmp.path()), ["Ok.txt"]);
    assert!(!tmp.path().parent().unwrap().join("evil").exists());
}

#[test]
fn a_sender_cannot_exceed_what_it_announced() {
    let tmp = TempDir::new().unwrap();
    let begin = |entries, bytes| builder([7; 16], [1; 32], Announced { entries, bytes }, options(tmp.path())).unwrap();
    let quota = |r: Result<()>| assert!(matches!(r, Err(StorageError::QuotaExceeded(_))), "{r:?}");
    quota(begin(1, 9).add_page(vec![small(0, "a", 1), small(1, "b", 1)]));
    quota(begin(2, 1).add_page(vec![small(0, "a", 1), small(1, "b", 1)]));
    quota(begin(2, 9).add_page(vec![small(1, "a", 1)]));
    assert!(matches!(begin(2, 9).finish(&AtomicBool::new(false)), Err(StorageError::Incomplete { missing: 2 })));

    let session = open(tmp.path(), 2, vec![small(0, "a", 1), large(1, "b", CHUNK)]).unwrap();
    quota(session.write_small(&[(0, b"xx")]));
    quota(session.write_small(&[(5, b"x")]));
    quota(session.write_chunk(1, 1, [0; 32], b"x"));
    quota(session.write_chunk(1, 0, [0; 32], b"x"));
    quota(session.write_chunk(0, 0, [0; 32], b"x"));
}

#[test]
fn too_little_space_is_reported_before_anything_is_written() {
    let tmp = TempDir::new().unwrap();
    let announced = Announced { entries: 1, bytes: u64::MAX / 2 };
    let result = builder([7; 16], [1; 32], announced, options(tmp.path()));
    assert!(matches!(result.err(), Some(StorageError::InsufficientSpace { missing_bytes }) if missing_bytes > 0));
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
}

/// Stage `<name>/f`, then stop at the point where a crash would leave only the renames to do.
fn crashed_commit(dest: &Path, key: u8, name: &str, plan: &[u8]) -> PathBuf {
    let announced = Announced { entries: 1, bytes: 1 };
    let mut builder = builder([key; 16], [1; 32], announced, options(dest)).unwrap();
    builder.add_page(vec![small(0, &format!("{name}/f"), 1)]).unwrap();
    let session = builder.finish(&AtomicBool::new(false)).unwrap();
    session.write_small(&[(0, b"x")]).unwrap();
    fs::write(session.dir.join("commit.json"), plan).unwrap();
    session.dir.clone()
}

/// As versions up to 0.1.4 wrote it.
fn plan(dest: &Path, names: &[&str]) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({ "dest_root": dest, "top_level": names })).unwrap()
}

#[test]
fn recovery_finishes_commits_and_one_bad_directory_does_not_block_others() {
    let tmp = TempDir::new().unwrap();
    let dest = tmp.path();
    crashed_commit(dest, 1, "broken", b"not json");
    // "gone" had already been moved when the crash hit.
    crashed_commit(dest, 2, "two", &plan(dest, &["gone", "two"]));
    crashed_commit(dest, 3, "three", &plan(dest, &["three"]));
    let partial = crashed_commit(dest, 4, "partial", b"");
    fs::remove_file(partial.join("commit.json")).unwrap();
    let old = crashed_commit(dest, 5, "old", b"");
    fs::remove_file(old.join("commit.json")).unwrap();
    let past = SystemTime::now() - STAGING_RETENTION - Duration::from_secs(60);
    File::options().append(true).open(old.join("progress")).unwrap().set_modified(past).unwrap();

    let report = recover_staging_dirs(dest);
    assert_eq!((report.resumable, report.expired, report.failed), (1, 1, 1));
    let mut finished: Vec<_> = report.finished.iter().map(|done| (done.key, done.manifest_id)).collect();
    finished.sort_unstable();
    assert_eq!(finished, [([2; 16], [1; 32]), ([3; 16], [1; 32])]);
    assert_eq!(visible(dest), ["three", "two"]);
    assert_eq!(fs::read(dest.join("two/f")).unwrap(), b"x");
    assert!(partial.exists() && !old.exists());
}

/// A sender that could place a commit plan would decide what recovery moves where.
#[test]
fn a_sender_cannot_plant_a_staging_folder() {
    let tmp = TempDir::new().unwrap();
    let names = [".nearlane-staging-ab", ".NEARLANE-Staging-ab", ".nearlane-\u{17f}taging-ab"];
    let entries = names.iter().zip(0..).map(|(name, i)| small(i, &format!("{name}/commit.json"), 1));
    let report = open(tmp.path(), 1, entries.collect()).unwrap().commit().unwrap();
    assert_eq!((report.committed_entries, report.rejected_total), (0, 3));
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
}

#[test]
fn a_planted_commit_plan_reaches_nothing_outside_its_folder() {
    let tmp = TempDir::new().unwrap();
    let (dest, outside) = (tmp.path().join("inbox"), tmp.path().join("outside"));
    fs::create_dir_all(&outside).unwrap();
    crashed_commit(&dest, 1, "elsewhere", &plan(&outside, &["elsewhere"]));
    crashed_commit(&dest, 2, "up", &plan(&dest, &["../../../outside/up"]));
    let absolute = crashed_commit(&dest, 3, "root", b"");
    fs::write(absolute.join("commit.json"), plan(&dest, &[outside.join("root").to_str().unwrap()])).unwrap();
    // What a relative or absolute name would pick up.
    fs::write(outside.join("root"), "theirs").unwrap();
    recover_staging_dirs(&dest);
    assert_eq!(visible(&outside), ["root"]);
    assert_eq!(visible(&dest), ["elsewhere"]);
}

/// The last step may fail although everything arrived, for example when a folder is locked.
#[test]
fn repeating_a_transfer_finishes_an_interrupted_commit_instead_of_storing_it_twice() {
    let tmp = TempDir::new().unwrap();
    let files = || vec![small(0, "one/f", 1), small(1, "../bad", 1)];
    let session = open(tmp.path(), 1, files()).unwrap();
    session.write_small(&[(0, b"x")]).unwrap();
    let plan = CommitPlan { top_level: vec!["one".into()], committed_entries: 1, rejected_total: 1, rejected: vec![] };
    let plan = serde_json::to_vec(&plan).unwrap();
    fs::write(session.dir.join("commit.json"), &plan).unwrap();
    drop(session);

    let reopen =
        |id: u8| ManifestBuilder::open([7; 16], [id; 32], Announced { entries: 2, bytes: 2 }, options(tmp.path()));
    let Opened::Stored(report) = reopen(1).unwrap() else { panic!("not recognized") };
    assert_eq!((report.committed_entries, report.rejected_total), (1, 1));
    assert_eq!(report.saved, [tmp.path().join("one")]);
    assert_eq!((visible(tmp.path()), staging_dirs(tmp.path())), (vec!["one".into()], 0));
    // Other contents under the same key are another transfer.
    crashed_commit(tmp.path(), 7, "two", &plan);
    assert!(matches!(reopen(2).unwrap(), Opened::Ready(_)));
}

#[test]
fn a_file_that_is_complete_is_not_written_again() {
    let tmp = TempDir::new().unwrap();
    let session = open(tmp.path(), 1, vec![small(0, "a", 1), small(1, "b", 1)]).unwrap();
    for data in [b"x", b"y"] {
        session.write_small(&[(0, data)]).unwrap();
        assert_eq!(session.progress(), Progress { entries_done: 1, bytes_done: 1 });
    }
    assert_eq!(fs::metadata(session.dir.join("progress")).unwrap().len(), RECORD_LEN as u64);
    session.write_small(&[(0, b"z"), (1, b"z"), (0, b"z")]).unwrap_err();
    session.write_small(&[(1, b"z")]).unwrap();
    session.commit().unwrap();
    assert_eq!(fs::read(tmp.path().join("a")).unwrap(), b"x");
}

#[test]
fn resuming_checks_the_space_for_what_is_missing() {
    let tmp = TempDir::new().unwrap();
    let movie = sample(CHUNK * 2);
    let files = || vec![small(0, "a", 1), large(1, "movie.mov", movie.len())];
    let session = open(tmp.path(), 1, files()).unwrap();
    send_chunks(&session, 1, &movie, [0]);
    // The large file has its place on the disk already, the small one does not.
    assert_eq!(session.unallocated_bytes(), 1);
    drop(session);
    let announced = Announced { entries: 2, bytes: movie.len() as u64 + 1 };
    let full = ReceiveOptions { space_reserve_bytes: u64::MAX / 2, ..options(tmp.path()) };
    let mut builder = builder([7; 16], [1; 32], announced, full).unwrap();
    builder.add_page(files()).unwrap();
    let result = builder.finish(&AtomicBool::new(false));
    assert!(matches!(result.err(), Some(StorageError::InsufficientSpace { .. })));
    assert_eq!(open(tmp.path(), 1, files()).unwrap().progress().bytes_done, CHUNK as u64);
}

#[test]
fn stopping_the_verification_loses_nothing() {
    let tmp = TempDir::new().unwrap();
    let files = || vec![small(0, "a", 1), small(1, "b", 1)];
    open(tmp.path(), 1, files()).unwrap().write_small(&[(0, b"x")]).unwrap();
    // Whoever stops it gets the session even on a full disk, to discard it.
    let full = ReceiveOptions { space_reserve_bytes: u64::MAX / 2, ..options(tmp.path()) };
    let mut stopped = builder([7; 16], [1; 32], Announced { entries: 2, bytes: 2 }, full).unwrap();
    stopped.add_page(files()).unwrap();
    drop(stopped.finish(&AtomicBool::new(true)).unwrap());
    assert!(open(tmp.path(), 1, files()).unwrap().has_small(0));
}

#[test]
fn discarding_removes_everything() {
    let tmp = TempDir::new().unwrap();
    let session = open(tmp.path(), 1, vec![small(0, "a", 1)]).unwrap();
    session.write_small(&[(0, b"x")]).unwrap();
    session.discard().unwrap();
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    /// However a transfer is interrupted, resuming it yields exactly the sender's bytes.
    #[test]
    fn any_interruption_pattern_converges(
        sizes in prop::collection::vec(0usize..300, 1..12),
        tail in 1usize..100_000,
        cuts in prop::collection::vec(0usize..16, 0..4),
    ) {
        let tmp = TempDir::new().unwrap();
        let big = sample(CHUNK + tail);
        let big_index = sizes.len() as u32;
        let files: Vec<_> = sizes.iter().map(|n| sample(*n)).collect();
        let manifest = || {
            let mut entries: Vec<_> =
                (0..).zip(&files).map(|(i, f)| small(i, &format!("d/{i}"), f.len() as u64)).collect();
            entries.push(large(big_index, "d/big", big.len()));
            entries
        };
        for limit in cuts.into_iter().chain([usize::MAX]) {
            let session = open(tmp.path(), 1, manifest()).unwrap();
            let have = session.completed_chunks().pop().map_or(vec![false; 2], |(_, flags)| flags);
            let small_todo = (0..big_index).filter(|i| !session.has_small(*i)).map(|i| (i, None));
            let large_todo = (0..2).filter(|c| !have[*c]).map(|c| (big_index, Some(c)));
            for (index, chunk) in small_todo.chain(large_todo).take(limit) {
                match chunk {
                    None => session.write_small(&[(index, &files[index as usize])]).unwrap(),
                    Some(chunk) => send_chunks(&session, index, &big, [chunk]),
                }
            }
            if limit == usize::MAX {
                session.seal(big_index, 2, root_of(&big)).unwrap();
                session.commit().unwrap();
            }
        }
        for (i, file) in files.iter().enumerate() {
            prop_assert_eq!(&fs::read(tmp.path().join(format!("d/{i}"))).unwrap(), file);
        }
        prop_assert!(fs::read(tmp.path().join("d/big")).unwrap() == big);
    }
}
