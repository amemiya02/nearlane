#![no_main]
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use libfuzzer_sys::fuzz_target;
use nearlane_proto::{MAX_BULK_FRAME_BYTES, WireFrame, read_envelope};

fuzz_target!(|data: &[u8]| {
    let mut stream = data;
    loop {
        // Reading from memory never waits.
        let poll = pin!(read_envelope(&mut stream, MAX_BULK_FRAME_BYTES)).poll(&mut Context::from_waker(Waker::noop()));
        let Poll::Ready(Ok(Some(raw))) = poll else { return };
        let _ = WireFrame::decode(raw);
    }
});
