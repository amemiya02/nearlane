#![no_main]
use libfuzzer_sys::fuzz_target;
use nearlane_proto::{MAX_BULK_FRAME_BYTES, ManifestPage, decode_forward_compat};

fuzz_target!(|data: &[u8]| {
    if data.len() <= MAX_BULK_FRAME_BYTES {
        if let Ok(page) = decode_forward_compat::<ManifestPage>(data) {
            let _ = page.validate();
        }
    }
});
