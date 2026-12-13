#![no_main]
use libfuzzer_sys::fuzz_target;
use nearlane_storage::{SessionPathRegistry, format_display_filename, validate_rel_path};

fuzz_target!(|data: &[u8]| {
    if let Ok(s) = std::str::from_utf8(data) {
        let _ = validate_rel_path(s);
        let _ = format_display_filename(s);
        let mut reg = SessionPathRegistry::default();
        for line in s.lines() {
            let _ = reg.register(line);
        }
    }
});
