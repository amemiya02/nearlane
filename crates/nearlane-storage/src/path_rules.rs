//! Unified Cross-Platform Path Security Rules, Unicode NFC+Casefold Collision Detection,
//! and Display Spoofing Defenses.

use std::collections::HashSet;

use thiserror::Error;
use unicode_normalization::UnicodeNormalization;

pub const MAX_REL_PATH_BYTES: usize = 4096;
pub const MAX_SEGMENT_BYTES: usize = 255;
/// Starts the name of the folder that holds a transfer until it is complete. Never localized.
pub const STAGING_DIR_PREFIX: &str = ".nearlane-staging-";

#[derive(Debug, Error, PartialEq, Eq)]
pub enum PathRuleError {
    #[error("empty relative path")]
    EmptyPath,
    #[error("absolute paths are forbidden")]
    AbsolutePath,
    #[error("null byte in path")]
    NullByte,
    #[error("backslash or mixed path separator forbidden")]
    BackslashSeparator,
    #[error("relative path exceeds {MAX_REL_PATH_BYTES} bytes")]
    PathTooLong,
    #[error("path segment exceeds {MAX_SEGMENT_BYTES} bytes")]
    SegmentTooLong,
    #[error("empty, '.' or '..' segment forbidden")]
    InvalidSegment,
    #[error("Windows reserved device name '{0}' forbidden on all platforms")]
    WindowsReservedName(String),
    #[error("trailing space or period in segment forbidden")]
    TrailingSpaceOrDot,
    #[error("colon ':' in segment forbidden")]
    ColonForbidden,
    #[error("character {0:?} cannot be stored on this device")]
    UnstorableCharacter(char),
    #[error("the name is reserved for unfinished transfers")]
    ReservedName,
    #[error("Unicode NFC + case-fold collision within session")]
    SessionCollision,
}

const WINDOWS_RESERVED_BASES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM0", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT0",
    "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn is_windows_reserved(segment: &str) -> bool {
    let base = segment.split('.').next().unwrap_or(segment);
    let upper = base.to_ascii_uppercase();
    WINDOWS_RESERVED_BASES.contains(&upper.as_str())
}

fn is_staging_dir(segment: &str) -> bool {
    canonical_collision_key(segment).starts_with(STAGING_DIR_PREFIX)
}

/// Validate a wire-protocol relative path (always `/`-separated).
///
/// Returns the validated list of path segments if valid.
pub fn validate_rel_path(rel_path: &str) -> Result<Vec<&str>, PathRuleError> {
    if rel_path.is_empty() {
        return Err(PathRuleError::EmptyPath);
    }
    if rel_path.len() > MAX_REL_PATH_BYTES {
        return Err(PathRuleError::PathTooLong);
    }
    if rel_path.as_bytes().contains(&0) {
        return Err(PathRuleError::NullByte);
    }
    if rel_path.contains('\\') {
        return Err(PathRuleError::BackslashSeparator);
    }
    if rel_path.starts_with('/') {
        return Err(PathRuleError::AbsolutePath);
    }

    let mut segments = Vec::new();
    for seg in rel_path.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(PathRuleError::InvalidSegment);
        }
        if seg.len() > MAX_SEGMENT_BYTES {
            return Err(PathRuleError::SegmentTooLong);
        }
        if seg.contains(':') {
            return Err(PathRuleError::ColonForbidden);
        }
        if seg.ends_with(' ') || seg.ends_with('.') {
            return Err(PathRuleError::TrailingSpaceOrDot);
        }
        // Older senders do not make names portable, so only refuse what this device cannot store.
        if cfg!(windows)
            && let Some(c) = seg.chars().find(|c| is_unportable(*c))
        {
            return Err(PathRuleError::UnstorableCharacter(c));
        }
        if is_windows_reserved(seg) {
            return Err(PathRuleError::WindowsReservedName(seg.to_string()));
        }
        segments.push(seg);
    }
    if is_staging_dir(segments[0]) {
        return Err(PathRuleError::ReservedName);
    }
    Ok(segments)
}

/// Characters at least one supported platform refuses in file names.
fn is_unportable(c: char) -> bool {
    c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\\' | '/')
}

/// Turn a local file name into one every platform can store, changing as little as possible.
///
/// Senders apply this so that `Q3: plan?.txt` arrives as `Q3_ plan_.txt` instead of being rejected.
pub fn portable_name(name: &str) -> String {
    let mut out: String = name.chars().map(|c| if is_unportable(c) { '_' } else { c }).collect();
    if out.is_empty() || out.ends_with([' ', '.']) {
        out.push('_');
    }
    if is_windows_reserved(&out) || is_staging_dir(&out) {
        out.insert(0, '_');
    }
    if out.len() > MAX_SEGMENT_BYTES { with_suffix(&out, "_", false) } else { out }
}

/// `photo.jpg` -> `photo (2).jpg`, `folder` -> `folder (2)`. The suffix is never localized.
pub fn increment_conflict_name(original: &str, attempt: u32, is_dir: bool) -> String {
    with_suffix(original, &format!(" ({attempt})"), is_dir)
}

/// Add `suffix` before the extension, cutting the name if the result would get too long to store.
fn with_suffix(name: &str, suffix: &str, is_dir: bool) -> String {
    // The extension decides which app opens the file. What is longer than this is not one.
    let (stem, ext) = match name.rfind('.') {
        Some(dot) if !is_dir && dot > 0 && (2..=17).contains(&(name.len() - dot)) => name.split_at(dot),
        _ => (name, ""),
    };
    let room = MAX_SEGMENT_BYTES - suffix.len() - ext.len();
    format!("{}{suffix}{ext}", &stem[..stem.floor_char_boundary(room)])
}

/// What two names have in common if a file system may take them for the same: Unicode case folding,
/// approximated by going through upper case, on a normalized form. The first step is for `ẞ`, which
/// upper case would leave as it is.
pub fn canonical_collision_key(rel_path: &str) -> String {
    let upper = rel_path.nfd().flat_map(char::to_lowercase).flat_map(char::to_uppercase);
    let folded = upper.flat_map(char::to_lowercase);
    folded.nfc().collect()
}

/// Tracks validated relative paths in a session to reject case-insensitive / NFC collisions.
#[derive(Debug, Default)]
pub struct SessionPathRegistry {
    seen: HashSet<String>,
}

impl SessionPathRegistry {
    pub fn register<'a>(&mut self, rel_path: &'a str) -> Result<Vec<&'a str>, PathRuleError> {
        let segs = validate_rel_path(rel_path)?;
        let key = canonical_collision_key(rel_path);
        if !self.seen.insert(key) {
            return Err(PathRuleError::SessionCollision);
        }
        Ok(segs)
    }
}

/// Programs and scripts. The user is warned about them, and they are always marked as downloaded.
const EXECUTABLE_EXTENSIONS: &[&str] = &[
    "exe",
    "msi",
    "msp",
    "bat",
    "cmd",
    "com",
    "scr",
    "pif",
    "ps1",
    "psm1",
    "vbs",
    "vbe",
    "js",
    "jse",
    "wsf",
    "wsh",
    "hta",
    "cpl",
    "dll",
    "sys",
    "reg",
    "lnk",
    "app",
    "dmg",
    "pkg",
    "mpkg",
    "command",
    "tool",
    "action",
    "workflow",
    "scpt",
    "applescript",
    "dylib",
    "so",
    "sh",
    "bash",
    "zsh",
    "fish",
    "csh",
    "ksh",
    "run",
    "bin",
    "elf",
    "appimage",
    "deb",
    "rpm",
    "desktop",
    "apk",
    "ipa",
    "jar",
    "py",
    "pyc",
    "rb",
    "pl",
    "php",
];

pub fn is_executable_filename(name: &str) -> bool {
    // Invisible characters at the end do not make it harmless.
    let name = name.trim_end_matches(|c: char| !c.is_ascii_graphic());
    let extension = name.rsplit_once('.').map(|(_, extension)| extension.to_ascii_lowercase());
    extension.is_some_and(|extension| EXECUTABLE_EXTENSIONS.contains(&&*extension))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn rejects_traversal_and_reserved_names() {
        assert_eq!(validate_rel_path(""), Err(PathRuleError::EmptyPath));
        assert_eq!(validate_rel_path("/etc/passwd"), Err(PathRuleError::AbsolutePath));
        assert_eq!(validate_rel_path("../secret"), Err(PathRuleError::InvalidSegment));
        assert_eq!(validate_rel_path("a/../b"), Err(PathRuleError::InvalidSegment));
        assert_eq!(validate_rel_path("a//b"), Err(PathRuleError::InvalidSegment));
        assert_eq!(validate_rel_path("a\\b"), Err(PathRuleError::BackslashSeparator));
        assert_eq!(validate_rel_path("a\0b"), Err(PathRuleError::NullByte));
        assert_eq!(validate_rel_path("dir/CON.txt"), Err(PathRuleError::WindowsReservedName("CON.txt".into())));
        assert_eq!(validate_rel_path("nul"), Err(PathRuleError::WindowsReservedName("nul".into())));
        assert_eq!(validate_rel_path("com9.log"), Err(PathRuleError::WindowsReservedName("com9.log".into())));
        assert_eq!(validate_rel_path("foo "), Err(PathRuleError::TrailingSpaceOrDot));
        assert_eq!(validate_rel_path("foo."), Err(PathRuleError::TrailingSpaceOrDot));
        assert_eq!(validate_rel_path("foo:bar"), Err(PathRuleError::ColonForbidden));
        assert!(validate_rel_path("photos/2026/vacation_👨‍👩‍👧‍👦.jpg").is_ok());
    }

    #[test]
    fn detects_nfc_and_case_collisions() {
        let mut reg = SessionPathRegistry::default();
        // NFC 'é' vs NFD 'e' + combining acute accent
        assert!(reg.register("caf\u{00E9}.txt").is_ok());
        assert_eq!(reg.register("cafe\u{0301}.txt"), Err(PathRuleError::SessionCollision));
        // Case collision
        assert!(reg.register("Report.PDF").is_ok());
        assert_eq!(reg.register("report.pdf"), Err(PathRuleError::SessionCollision));
        // Lower case alone would keep these apart.
        assert!(reg.register("\u{3c3}.txt").is_ok());
        assert_eq!(reg.register("\u{3c2}.txt"), Err(PathRuleError::SessionCollision));
        assert!(reg.register("STRA\u{1e9e}E").is_ok());
        assert_eq!(reg.register("stra\u{df}e"), Err(PathRuleError::SessionCollision));
    }

    #[test]
    fn programs_are_recognized_in_disguise() {
        // The first one is displayed as "invoice_exe.pdf".
        for program in ["invoice_\u{202e}fdp.exe", "Setup.EXE", "run.sh\u{202c}", "a.pdf.scr"] {
            assert!(is_executable_filename(program), "{program}");
        }
        for harmless in ["family_👩\u{200d}👧.png", "exe", "notes.exe.txt"] {
            assert!(!is_executable_filename(harmless), "{harmless}");
        }
    }

    #[test]
    fn portable_names_change_only_what_they_must() {
        for (raw, want) in [
            ("photo.jpg", "photo.jpg"),
            ("Q3: plan?.txt", "Q3_ plan_.txt"),
            ("notes. ", "notes. _"),
            ("aux.c", "_aux.c"),
            ("a\\b\n.md", "a_b_.md"),
            ("", "_"),
            (".Nearlane-staging-1", "_.Nearlane-staging-1"),
        ] {
            assert_eq!(portable_name(raw), want);
        }
        let long = portable_name(&format!("{}.jpeg", "é".repeat(300)));
        assert!(long.len() <= MAX_SEGMENT_BYTES && long.ends_with("_.jpeg"));
    }

    #[test]
    fn conflict_names_keep_the_extension() {
        assert_eq!(increment_conflict_name("a.tar.gz", 2, false), "a.tar (2).gz");
        assert_eq!(increment_conflict_name(".env", 2, false), ".env (2)");
        assert_eq!(increment_conflict_name("v1.2", 3, true), "v1.2 (3)");
        // Names stay storable, and different from the original.
        for long in [format!("{}.jpeg", "é".repeat(125)), "x".repeat(255)] {
            let name = increment_conflict_name(&long, 12, false);
            assert!(name.len() <= 255 && name.contains(" (12)"), "{name}");
            assert_eq!(name.ends_with(".jpeg"), long.ends_with(".jpeg"));
        }
    }

    proptest! {
        #[test]
        fn portable_names_are_always_accepted(s in ".{0,400}") {
            let name = portable_name(&s);
            prop_assert!(validate_rel_path(&name).is_ok(), "{name:?}");
            prop_assert!(!name.chars().any(is_unportable));
            prop_assert_eq!(portable_name(&name), name.clone(), "must be idempotent");
            // Neither is another one with the same name refused, nor taken for the first.
            let other = increment_conflict_name(&name, 2, false);
            prop_assert!(validate_rel_path(&other).is_ok(), "{other:?}");
            prop_assert_ne!(canonical_collision_key(&other), canonical_collision_key(&name));
        }

        #[test]
        fn valid_paths_never_contain_traversal_or_separators(s in ".*") {
            if let Ok(segs) = validate_rel_path(&s) {
                for seg in segs {
                    prop_assert!(!seg.is_empty());
                    prop_assert!(seg != "." && seg != "..");
                    prop_assert!(!seg.contains('/') && !seg.contains('\\') && !seg.contains('\0'));
                    prop_assert!(seg.len() <= MAX_SEGMENT_BYTES);
                }
                prop_assert!(s.len() <= MAX_REL_PATH_BYTES);
            }
        }
    }
}
