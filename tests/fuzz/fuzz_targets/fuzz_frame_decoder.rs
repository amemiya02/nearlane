#![no_main]
use libfuzzer_sys::fuzz_target;
use nearlane_proto::{MAX_CONTROL_FRAME_BYTES, WireFrame, decode_envelope_slice};

fuzz_target!(|data: &[u8]| {
    if let Ok((env, _)) = decode_envelope_slice(data, MAX_CONTROL_FRAME_BYTES) {
        let _ = WireFrame::decode(env);
    }
});
