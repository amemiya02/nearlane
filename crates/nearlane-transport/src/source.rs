//! What to send: walking the chosen files, naming them portably, and reading them back safely.

use std::collections::HashSet;
use std::fs::{self, File, Metadata};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use bytes::Bytes;
use nearlane_proto::{
    ARENA_FILE_THRESHOLD, ARENA_MAX_PAYLOAD, CHUNK_SIZE, MAX_MANIFEST_PAGE_ENTRIES, MAX_PREVIEW_TEXT_BYTES,
    MAX_SESSION_ENTRIES, MAX_TOP_LEVEL_NAMES, ManifestEntry, ManifestHasher, ManifestPage, Preview, SessionOffer,
    WireFrame, chunk_len, entry_kind, preview_kind, transfer_kind,
};
use nearlane_storage::{
    canonical_collision_key, increment_conflict_name, portable_name, read_exact_at, validate_rel_path,
};

use crate::{Result, TransportError};

/// Paths make manifest pages vary in size. Staying under this leaves room in the 1 MiB frame.
const MAX_PAGE_BYTES: usize = 768 * 1024;

/// Items left out because they are not regular files or could not be read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Skipped {
    /// Symlinks, sockets, pipes and devices.
    pub special: u64,
    pub unreadable: u64,
}

impl Skipped {
    pub fn total(&self) -> u64 {
        self.special + self.unreadable
    }
}

#[derive(Debug)]
enum Source {
    Path(PathBuf),
    Text(Bytes),
}

#[derive(Debug)]
struct Item {
    entry: ManifestEntry,
    source: Source,
}

/// A set of files, or one piece of text, ready to send. The same value can be sent repeatedly;
/// sending it again under the same `id` resumes where the last attempt stopped.
#[derive(Debug)]
pub struct OutgoingTransfer {
    id: [u8; 16],
    kind: u16,
    items: Vec<Item>,
    total_bytes: u64,
    top_level_names: Vec<String>,
    skipped: Skipped,
    preview: Option<Preview>,
}

impl OutgoingTransfer {
    /// Collect `paths` and everything below them. `follow_symlinks` is about links inside of folders,
    /// which are skipped otherwise. Reads the file system, so call it off the async
    /// threads.
    pub fn files(id: [u8; 16], paths: &[PathBuf], follow_symlinks: bool) -> Result<Self> {
        let mut walk = Walk { follow_symlinks, items: Vec::new(), skipped: Skipped::default() };
        let mut names = Siblings::default();
        let mut top_level_names = Vec::new();
        for path in paths {
            // Resolves `.`, `..` and the root, which have no name of their own.
            let name = path
                .file_name()
                .map(ToOwned::to_owned)
                .or_else(|| fs::canonicalize(path).ok()?.file_name().map(ToOwned::to_owned));
            let name = name.unwrap_or_else(|| "files".into());
            // The person picked these by hand: failing beats silently leaving one out, and whoever
            // picks a link means what it points to.
            let meta = fs::metadata(path).map_err(|err| unreadable(path, err))?;
            let name = names.claim(&name.to_string_lossy(), meta.is_dir());
            let before = walk.items.len();
            walk.visit(path, name.clone(), &meta, &mut Vec::new());
            if walk.items.len() > before {
                top_level_names.push(name);
            }
        }
        if walk.items.is_empty() {
            return Err(TransportError::NothingToSend);
        }
        if walk.items.len() as u64 > MAX_SESSION_ENTRIES {
            return Err(TransportError::Protocol(format!("more than {MAX_SESSION_ENTRIES} items")));
        }
        top_level_names.truncate(MAX_TOP_LEVEL_NAMES);
        Ok(Self {
            id,
            kind: transfer_kind::FILE,
            total_bytes: walk.items.iter().map(|item| item.entry.size).sum(),
            items: walk.items,
            top_level_names,
            skipped: walk.skipped,
            preview: None,
        })
    }

    /// A message shown on the other device instead of being saved as a file.
    pub fn text(id: [u8; 16], text: String) -> Result<Self> {
        if text.is_empty() {
            return Err(TransportError::NothingToSend);
        }
        if text.len() > ARENA_MAX_PAYLOAD as usize {
            return Err(TransportError::TextTooLong);
        }
        let snippet = &text[..text.floor_char_boundary(MAX_PREVIEW_TEXT_BYTES)];
        let preview = Preview { kind: preview_kind::TEXT_SNIPPET, data: snippet.into() };
        let entry = ManifestEntry {
            index: 0,
            kind: entry_kind::SMALL_FILE,
            rel_path: "text.txt".into(),
            size: text.len() as u64,
            mtime_ns: 0,
            exec: false,
        };
        Ok(Self {
            id,
            kind: transfer_kind::TEXT,
            total_bytes: entry.size,
            top_level_names: vec![entry.rel_path.clone()],
            items: vec![Item { entry, source: Source::Text(text.into()) }],
            skipped: Skipped::default(),
            preview: Some(preview),
        })
    }

    pub fn id(&self) -> [u8; 16] {
        self.id
    }

    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    pub fn total_entries(&self) -> u64 {
        self.items.len() as u64
    }

    /// Names as the receiver will see them, at most [`MAX_TOP_LEVEL_NAMES`].
    pub fn top_level_names(&self) -> &[String] {
        &self.top_level_names
    }

    pub fn skipped(&self) -> &Skipped {
        &self.skipped
    }

    pub(crate) fn entries(&self) -> impl Iterator<Item = &ManifestEntry> {
        self.items.iter().map(|item| &item.entry)
    }

    pub(crate) fn entry(&self, index: u32) -> Option<&ManifestEntry> {
        self.items.get(index as usize).map(|item| &item.entry)
    }

    /// Stands for everything that the receiver will be told about the files.
    pub fn manifest_root(&self) -> Result<[u8; 32]> {
        let mut hasher = ManifestHasher::default();
        for page in self.manifest_pages() {
            hasher.add_page(&page?);
        }
        Ok(hasher.root())
    }

    pub(crate) fn offer(&self) -> Result<SessionOffer> {
        Ok(SessionOffer {
            transfer_id: self.id,
            manifest_root: self.manifest_root()?,
            kind: self.kind,
            total_entries: self.total_entries(),
            total_bytes: self.total_bytes,
            max_file_bytes: self.entries().map(|entry| entry.size).max().unwrap_or(0),
            top_level_names: self.top_level_names.clone(),
            preview: self.preview.clone(),
            sas_reveal: [0; 32],
        })
    }

    /// Take an id that changes with the contents. Receivers up to version 0.1.4 resume by id
    /// alone, and would mix what they have with the files of today.
    pub fn bind_id_to_contents(&mut self) -> Result<()> {
        let contents = [self.id.as_slice(), &self.manifest_root()?].concat();
        self.id.copy_from_slice(&blake3::hash(&contents).as_bytes()[..16]);
        Ok(())
    }

    /// The manifest as encoded frames.
    pub(crate) fn manifest_pages(&self) -> impl Iterator<Item = Result<Vec<u8>>> {
        let mut start = 0;
        let mut page_seq = 0;
        std::iter::from_fn(move || {
            if start == self.items.len() {
                return None;
            }
            let mut bytes = 0;
            let fitting = self.items[start..].iter().take(MAX_MANIFEST_PAGE_ENTRIES).take_while(|item| {
                // 40 bytes cover every field besides the path.
                bytes += item.entry.rel_path.len() + 40;
                bytes <= MAX_PAGE_BYTES
            });
            let end = start + fitting.count();
            let page = ManifestPage {
                transfer_id: self.id,
                page_seq,
                is_last: end == self.items.len(),
                entries: self.items[start..end].iter().map(|item| item.entry.clone()).collect(),
            };
            start = end;
            page_seq += 1;
            Some(WireFrame::ManifestPage(page).encode().map_err(Into::into))
        })
    }

    /// Append all of small file `index` to `out`.
    pub(crate) fn read_small(&self, index: u32, out: &mut Vec<u8>) -> Result<()> {
        let item = &self.items[index as usize];
        match &item.source {
            Source::Text(text) => out.extend_from_slice(text),
            Source::Path(path) => read_unchanged(path, &item.entry, 0, item.entry.size, out)?,
        }
        Ok(())
    }

    pub(crate) fn read_chunk(&self, index: u32, chunk: u32) -> Result<Vec<u8>> {
        let item = &self.items[index as usize];
        let len = chunk_len(item.entry.size, chunk);
        let mut data = Vec::with_capacity(len as usize);
        if let Source::Path(path) = &item.source {
            let offset = u64::from(chunk) * u64::from(CHUNK_SIZE);
            read_unchanged(path, &item.entry, offset, len, &mut data)?;
        }
        Ok(data)
    }
}

/// Read a range of a file, refusing to mix two versions of it: the file must still have the size
/// and time the manifest promised, both when opened and after the last byte was read.
fn read_unchanged(path: &Path, entry: &ManifestEntry, offset: u64, len: u64, out: &mut Vec<u8>) -> Result<()> {
    let unchanged = |file: &File| -> std::io::Result<bool> {
        let meta = file.metadata()?;
        Ok(meta.len() == entry.size && mtime_ns(&meta) == entry.mtime_ns)
    };
    let start = out.len();
    let read = || -> std::io::Result<bool> {
        let file = File::open(path)?;
        if !unchanged(&file)? {
            return Ok(false);
        }
        out.resize(start + len as usize, 0);
        read_exact_at(&file, offset, &mut out[start..])?;
        unchanged(&file)
    };
    match { read }() {
        Ok(true) => Ok(()),
        Ok(false) => Err(TransportError::SourceChanged(path.into())),
        Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => Err(TransportError::SourceChanged(path.into())),
        Err(err) => Err(unreadable(path, err)),
    }
}

fn unreadable(path: &Path, err: std::io::Error) -> TransportError {
    TransportError::SourceUnreadable { path: path.into(), err }
}

fn mtime_ns(meta: &Metadata) -> i64 {
    let since_epoch = meta.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    since_epoch.and_then(|time| i64::try_from(time.as_nanos()).ok()).unwrap_or(0)
}

#[cfg(unix)]
fn is_executable(meta: &Metadata) -> bool {
    std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o100 != 0
}

#[cfg(not(unix))]
fn is_executable(_meta: &Metadata) -> bool {
    false
}

/// Names used so far in one folder, compared the way case-insensitive file systems do.
#[derive(Default)]
struct Siblings(HashSet<String>);

impl Siblings {
    /// A portable name for `raw` that no sibling has: `a.txt`, then `a (2).txt`, and so on.
    fn claim(&mut self, raw: &str, is_dir: bool) -> String {
        let base = portable_name(raw);
        let mut name = base.clone();
        let mut attempt = 1;
        while !self.0.insert(canonical_collision_key(&name)) {
            attempt += 1;
            // Numbering can push a maximal name past the length limit.
            name = portable_name(&increment_conflict_name(&base, attempt, is_dir));
        }
        name
    }
}

struct Walk {
    follow_symlinks: bool,
    items: Vec<Item>,
    skipped: Skipped,
}

impl Walk {
    fn metadata(&self, path: &Path) -> std::io::Result<Metadata> {
        if self.follow_symlinks { fs::metadata(path) } else { fs::symlink_metadata(path) }
    }

    /// Add `path` as `rel_path`. `parents` holds the resolved folders above it, to spot links that
    /// lead back into one of them; it stays empty unless links are followed.
    fn visit(&mut self, path: &Path, rel_path: String, meta: &Metadata, parents: &mut Vec<PathBuf>) {
        if !(meta.is_file() || meta.is_dir()) {
            self.skipped.special += 1;
            return;
        }
        // Deeper than the receiver could store.
        if validate_rel_path(&rel_path).is_err() {
            self.skipped.unreadable += 1;
            return;
        }
        if meta.is_dir() {
            self.visit_dir(path, rel_path, meta, parents);
            return;
        }
        let kind = if meta.len() < ARENA_FILE_THRESHOLD { entry_kind::SMALL_FILE } else { entry_kind::LARGE_FILE };
        self.push(kind, rel_path, meta.len(), meta, path);
    }

    fn visit_dir(&mut self, path: &Path, rel_path: String, meta: &Metadata, parents: &mut Vec<PathBuf>) {
        if self.follow_symlinks {
            match fs::canonicalize(path) {
                Ok(real) if !parents.contains(&real) => parents.push(real),
                _ => {
                    self.skipped.special += 1;
                    return;
                }
            }
        }
        match fs::read_dir(path) {
            Ok(listing) => {
                let mut children: Vec<_> = listing.flatten().collect();
                children.sort_by_key(fs::DirEntry::file_name);
                self.push(entry_kind::DIRECTORY, rel_path.clone(), 0, meta, path);
                let mut names = Siblings::default();
                for child in children {
                    let child_path = child.path();
                    let Ok(meta) = self.metadata(&child_path) else {
                        self.skipped.unreadable += 1;
                        continue;
                    };
                    let name = names.claim(&child.file_name().to_string_lossy(), meta.is_dir());
                    self.visit(&child_path, format!("{rel_path}/{name}"), &meta, parents);
                }
            }
            Err(_) => self.skipped.unreadable += 1,
        }
        if self.follow_symlinks {
            parents.pop();
        }
    }

    fn push(&mut self, kind: u8, rel_path: String, size: u64, meta: &Metadata, path: &Path) {
        if kind != entry_kind::DIRECTORY && File::open(path).is_err() {
            self.skipped.unreadable += 1;
            return;
        }
        let entry = ManifestEntry {
            index: self.items.len() as u32,
            kind,
            rel_path,
            size,
            mtime_ns: mtime_ns(meta),
            exec: meta.is_file() && is_executable(meta),
        };
        self.items.push(Item { entry, source: Source::Path(path.into()) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nearlane_proto::MAX_BULK_FRAME_BYTES;
    use tempfile::TempDir;

    fn paths(transfer: &OutgoingTransfer) -> Vec<&str> {
        transfer.entries().map(|entry| entry.rel_path.as_str()).collect()
    }

    #[test]
    fn same_name_from_different_folders_keeps_both() {
        let tmp = TempDir::new().unwrap();
        let picked: Vec<_> = ["x", "y", "z"]
            .map(|dir| {
                fs::create_dir(tmp.path().join(dir)).unwrap();
                let name = if dir == "z" { "REPORT.pdf" } else { "report.pdf" };
                let path = tmp.path().join(dir).join(name);
                fs::write(&path, dir).unwrap();
                path
            })
            .into();
        let transfer = OutgoingTransfer::files([0; 16], &picked, false).unwrap();
        assert_eq!(paths(&transfer), ["report.pdf", "report (2).pdf", "REPORT (3).pdf"]);
        assert_eq!(transfer.top_level_names(), paths(&transfer));
    }

    #[test]
    fn long_names_that_begin_alike_stay_apart() {
        let mut names = Siblings::default();
        // Many systems count characters, not bytes.
        let long = |end: &str| format!("{}{end}.txt", "长".repeat(120));
        let claimed = [long("a"), long("b"), long("c")].map(|name| names.claim(&name, false));
        assert!(claimed.iter().all(|name| name.len() <= 255 && name.ends_with(".txt")), "{claimed:?}");
        assert_eq!(claimed.iter().collect::<HashSet<_>>().len(), 3);
    }

    #[test]
    fn an_id_can_depend_on_the_contents() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("notes.txt");
        let id = |text: &str| {
            fs::write(&path, text).unwrap();
            File::options().append(true).open(&path).unwrap().set_modified(UNIX_EPOCH).unwrap();
            let mut transfer = OutgoingTransfer::files([5; 16], std::slice::from_ref(&path), false).unwrap();
            transfer.bind_id_to_contents().unwrap();
            transfer.id()
        };
        assert_eq!(id("one"), id("two"));
        assert_ne!(id("one"), id("three"));
    }

    #[cfg(unix)]
    #[test]
    fn awkward_trees_are_sent_as_far_as_possible() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("root");
        fs::create_dir_all(root.join("sub/empty")).unwrap();
        fs::write(root.join("Q: why?.txt"), "1").unwrap();
        fs::write(root.join("sub/ok"), "2").unwrap();
        fs::write(root.join("secret"), "3").unwrap();
        fs::set_permissions(root.join("secret"), PermissionsExt::from_mode(0o000)).unwrap();
        symlink(&root, root.join("sub/loop")).unwrap();
        symlink("missing", root.join("dangling")).unwrap();

        let plain = OutgoingTransfer::files([0; 16], std::slice::from_ref(&root), false).unwrap();
        let expected = ["root", "root/Q_ why_.txt", "root/sub", "root/sub/empty", "root/sub/ok"];
        assert_eq!(paths(&plain), expected);
        assert_eq!(plain.skipped(), &Skipped { special: 2, unreadable: 1 });

        symlink(root.join("sub"), tmp.path().join("picked")).unwrap();
        let picked = OutgoingTransfer::files([0; 16], &[tmp.path().join("picked")], false).unwrap();
        assert_eq!(paths(&picked), ["picked", "picked/empty", "picked/ok"]);

        let followed = OutgoingTransfer::files([0; 16], &[root], true).unwrap();
        assert_eq!(paths(&followed), expected, "a link back to a parent folder must not recurse");
        assert_eq!(followed.skipped(), &Skipped { special: 1, unreadable: 2 });
    }

    #[test]
    fn a_missing_or_empty_selection_is_an_error() {
        let tmp = TempDir::new().unwrap();
        let missing = OutgoingTransfer::files([0; 16], &[tmp.path().join("nope")], false);
        assert!(matches!(missing, Err(TransportError::SourceUnreadable { .. })));
        assert!(matches!(OutgoingTransfer::files([0; 16], &[], false), Err(TransportError::NothingToSend)));
        assert!(matches!(OutgoingTransfer::text([0; 16], String::new()), Err(TransportError::NothingToSend)));
    }

    #[test]
    fn manifest_pages_fit_their_frame_however_long_the_paths() {
        let entry = |index: u32| ManifestEntry {
            index,
            kind: entry_kind::SMALL_FILE,
            rel_path: format!("{}{index}", "deep-folder/".repeat(330)),
            size: u64::MAX,
            mtime_ns: i64::MIN,
            exec: true,
        };
        let items = (0..1000).map(|i| Item { entry: entry(i), source: Source::Text(Bytes::new()) }).collect();
        let transfer = OutgoingTransfer {
            id: [0; 16],
            kind: transfer_kind::FILE,
            items,
            total_bytes: 0,
            top_level_names: vec![],
            skipped: Skipped::default(),
            preview: None,
        };
        let pages: Vec<_> = transfer.manifest_pages().map(Result::unwrap).collect();
        assert!(pages.len() > 1 && pages.iter().all(|page| page.len() <= MAX_BULK_FRAME_BYTES));
    }

    #[test]
    fn a_file_edited_after_the_manifest_is_never_read_as_the_original() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("notes.txt");
        for edit in ["same", "longer than before", ""] {
            fs::write(&path, "text").unwrap();
            let transfer = OutgoingTransfer::files([0; 16], std::slice::from_ref(&path), false).unwrap();
            transfer.read_small(0, &mut Vec::new()).unwrap();
            fs::write(&path, edit).unwrap();
            let later = std::time::SystemTime::now() + std::time::Duration::from_secs(2);
            File::options().write(true).open(&path).unwrap().set_modified(later).unwrap();
            let result = transfer.read_small(0, &mut Vec::new());
            assert!(matches!(result, Err(TransportError::SourceChanged(p)) if p == path));
        }
    }

    #[test]
    fn text_previews_end_on_a_character_boundary() {
        let transfer = OutgoingTransfer::text([0; 16], "访".repeat(200)).unwrap();
        let preview = transfer.offer().unwrap().preview.unwrap();
        assert_eq!(String::from_utf8(preview.data).unwrap(), "访".repeat(85));
    }
}
