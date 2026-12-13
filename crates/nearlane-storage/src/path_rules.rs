//! Unified Cross-Platform Path Security Rules, Unicode NFC+Casefold Collision Detection,
//! and Display Spoofing Defenses (§6.4).

use std::collections::HashSet;

use thiserror::Error;
use unicode_normalization::UnicodeNormalization;

pub const MAX_REL_PATH_BYTES: usize = 4096;
pub const MAX_SEGMENT_BYTES: usize = 255;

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
    #[error("Unicode NFC + case-fold collision within session")]
    SessionCollision,
}

const WINDOWS_RESERVED_BASES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM0", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
    "COM8", "COM9", "LPT0", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn is_windows_reserved(segment: &str) -> bool {
    let base = segment.split('.').next().unwrap_or(segment);
    let upper = base.to_ascii_uppercase();
    WINDOWS_RESERVED_BASES.contains(&upper.as_str())
}

/// Validate a wire-protocol relative path (always `/`-separated) under unified §6.4 rules.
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
        if is_windows_reserved(seg) {
            return Err(PathRuleError::WindowsReservedName(seg.to_string()));
        }
        segments.push(seg);
    }
    if segments.is_empty() {
        return Err(PathRuleError::EmptyPath);
    }
    Ok(segments)
}

/// Compute canonical session collision key: Unicode NFC normalized + Unicode lowercase fold (§6.4).
pub fn canonical_collision_key(rel_path: &str) -> String {
    rel_path
        .nfc()
        .flat_map(|c| c.to_lowercase())
        .collect::<String>()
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

/// Returns true if `c` is a Unicode bidirectional control character used in filename spoofing (e.g. RLO).
#[inline]
pub fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{061C}'
    )
}

/// Format a filename for safe UI display (§6.4):
/// - Preserves ZWJ (`\u{200D}`) so emoji & Indic/Arabic scripts render intact.
/// - Escapes bidi override controls into visible `[U+XXXX]` markers to prevent RLO extension spoofing.
pub fn format_display_filename(raw_name: &str) -> String {
    let mut out = String::with_capacity(raw_name.len());
    for c in raw_name.chars() {
        if is_bidi_control(c) {
            out.push_str(&format!("[U+{:04X}]", c as u32));
        } else if c.is_control() {
            out.push_str(&format!("[U+{:04X}]", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

/// Split a filename into `(stem_for_display, extension_lowercase)` so confirmation UIs display the
/// extension separately outside the filename (§6.4).
pub fn split_display_extension(raw_name: &str) -> (String, Option<String>) {
    let safe = format_display_filename(raw_name);
    if let Some((stem, ext)) = safe.rsplit_once('.') {
        if !stem.is_empty() && !ext.is_empty() {
            return (stem.to_string(), Some(ext.to_ascii_lowercase()));
        }
    }
    (safe, None)
}

/// Executable & script extensions that must be highlighted in Guest UI and ALWAYS quarantined (§6.4, §6.7).
const EXECUTABLE_EXTENSIONS: &[&str] = &[
    "exe", "msi", "msp", "bat", "cmd", "com", "scr", "pif", "ps1", "psm1", "vbs", "vbe", "js",
    "jse", "wsf", "wsh", "hta", "cpl", "dll", "sys", "reg", "lnk", "app", "dmg", "pkg", "mpkg",
    "command", "tool", "action", "workflow", "scpt", "applescript", "dylib", "so", "sh", "bash",
    "zsh", "fish", "csh", "ksh", "run", "bin", "elf", "appimage", "deb", "rpm", "desktop", "apk",
    "ipa", "jar", "py", "pyc", "rb", "pl", "php",
];

pub fn is_executable_filename(name: &str) -> bool {
    let (_, ext) = split_display_extension(name);
    match ext {
        Some(e) => EXECUTABLE_EXTENSIONS.contains(&e.as_str()),
        None => false,
    }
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
        assert_eq!(
            reg.register("cafe\u{0301}.txt"),
            Err(PathRuleError::SessionCollision)
        );
        // Case collision
        assert!(reg.register("Report.PDF").is_ok());
        assert_eq!(
            reg.register("report.pdf"),
            Err(PathRuleError::SessionCollision)
        );
    }

    #[test]
    fn bidi_spoofing_escaped_while_zwj_preserved() {
        // RLO attack: "invoice_\u{202E}fdp.exe" visually looks like "invoice_exe.pdf"
        let spoof = "invoice_\u{202E}fdp.exe";
        let display = format_display_filename(spoof);
        assert!(display.contains("[U+202E]"));
        assert!(is_executable_filename(spoof));

        // Family emoji with ZWJ preserved intact
        let emoji = "family_👩\u{200D}👧.png";
        assert_eq!(format_display_filename(emoji), emoji);
        assert!(!is_executable_filename(emoji));
    }

    proptest! {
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
