//! Whatever a stranger sends must neither crash the receiver nor make it allocate without limit.

use nearlane_proto::{
    ArenaEntry, ArenaHeader, ChunkHeader, MAX_CONTROL_FRAME_BYTES as MAX, MAX_SESSION_BYTES, ProtoError, SessionOffer,
    WireFrame, read_envelope,
};
use proptest::prelude::*;

/// Reading from memory never waits.
fn read(mut bytes: &[u8]) -> Result<Option<WireFrame>, ProtoError> {
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    runtime.block_on(read_envelope(&mut bytes, MAX))?.map(WireFrame::decode).transpose()
}

#[test]
fn a_huge_length_is_refused_before_allocating() {
    // Type 1, then 512 GiB.
    let bytes = [0x01, 0x80, 0x80, 0x80, 0x80, 0x80, 0x10];
    assert!(matches!(read(&bytes), Err(ProtoError::FrameTooLarge { declared: 0x80_0000_0000, .. })));
}

#[test]
fn numbers_have_one_form() {
    for bytes in [&[0x81, 0x00][..], &[0xff; 11], &[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x02]] {
        assert!(matches!(read(bytes), Err(ProtoError::InvalidVarint)), "{bytes:x?}");
    }
    assert!(matches!(read(&[0x81]), Err(ProtoError::UnexpectedEof)));
    assert!(matches!(read(&[0x01, 0x05, 0x00]), Err(ProtoError::UnexpectedEof)));
    assert!(read(&[]).unwrap().is_none());
}

#[test]
fn headers_that_point_outside_their_data_are_refused() {
    let arena = |offset, len| {
        WireFrame::ArenaHeader(ArenaHeader {
            transfer_id: [1; 16],
            arena_seq: 0,
            payload_bytes: 100,
            batch_hash: [0; 32],
            entries: vec![ArenaEntry { file_index: 0, offset, len }],
        })
    };
    assert!(arena(80, 20).encode().is_ok());
    assert!(arena(90, 20).encode().is_err());
    assert!(arena(u32::MAX, u32::MAX).encode().is_err());
    let chunk = |chunk_len| {
        WireFrame::ChunkHeader(ChunkHeader {
            transfer_id: [1; 16],
            file_index: 0,
            chunk_index: 0,
            chunk_len,
            chunk_hash: [0; 32],
        })
    };
    assert!(chunk(1).encode().is_ok() && chunk(0).encode().is_err() && chunk(u32::MAX).encode().is_err());
}

#[test]
fn offers_are_too_small_to_overflow_a_sum() {
    let offer = |total_bytes| {
        WireFrame::SessionOffer(SessionOffer {
            transfer_id: [1; 16],
            manifest_root: [0; 32],
            kind: 1,
            total_entries: 1,
            total_bytes,
            max_file_bytes: 0,
            top_level_names: vec![],
            preview: None,
            sas_reveal: [0; 32],
        })
    };
    assert!(offer(MAX_SESSION_BYTES).encode().is_ok() && offer(u64::MAX).encode().is_err());
}

proptest! {
    #[test]
    fn arbitrary_bytes_never_panic(frame_type in 0u8..0x40, bytes in proptest::collection::vec(any::<u8>(), 0..127)) {
        let _ = read(&bytes);
        // Also get past the envelope.
        let framed = [&[frame_type, bytes.len() as u8], &bytes[..]].concat();
        if let Ok(Some(frame)) = read(&framed) {
            // What decodes also encodes, unless it is unknown.
            let encodes = matches!(frame, WireFrame::UnknownNonCritical { .. }) || frame.encode().is_ok();
            prop_assert!(encodes, "{:?}", frame);
        }
    }
}
