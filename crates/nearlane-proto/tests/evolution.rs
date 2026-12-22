//! Devices with different versions must keep understanding each other.

use nearlane_proto::{
    Hello, MAX_CONTROL_FRAME_BYTES as MAX, ProtoError, SessionOffer, WireFrame, caps, encode_raw_envelope, frame_type,
    read_envelope,
};
use postcard::to_allocvec;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

async fn read(stream: &mut &[u8]) -> Result<WireFrame, ProtoError> {
    WireFrame::decode(read_envelope(stream, MAX).await?.expect("a frame"))
}

/// As recorded from version 0.1.4. If this fails, released versions can no longer connect.
#[tokio::test]
async fn the_first_frames_look_like_those_of_released_versions() {
    const RECORDED: &str = "0102000303030303030303030303030303030302c3a9";
    let mut hello =
        Hello { proto_major: 1, proto_minor: 2, caps: 0, link_id: [3; 16], device_name: "é".into(), sas: [7; 32] };
    // Released versions ignore what follows the fields they know,
    let payload = to_allocvec(&hello).unwrap();
    assert_eq!(hex(&payload), format!("{RECORDED}{}", "07".repeat(32)));
    // and send no more than those.
    let old = encode_raw_envelope(frame_type::HELLO, &payload[..RECORDED.len() / 2], MAX).unwrap();
    assert_eq!(hex(&old), format!("0116{RECORDED}"));
    hello.sas = [0; 32];
    assert_eq!(read(&mut &old[..]).await.unwrap(), WireFrame::Hello(hello));
}

#[tokio::test]
async fn fields_and_codes_from_the_future_are_tolerated() {
    let offer = SessionOffer {
        transfer_id: [0x55; 16],
        manifest_root: [0xaa; 32],
        kind: 999,
        total_entries: 42,
        total_bytes: 1024,
        max_file_bytes: 512,
        top_level_names: vec!["future.dat".into()],
        preview: None,
        sas_reveal: [9; 32],
    };
    let mut payload = to_allocvec(&offer).unwrap();
    payload.extend([1, 2, 3, 0xfe]);
    let raw = encode_raw_envelope(frame_type::SESSION_OFFER, &payload, MAX).unwrap();
    assert_eq!(read(&mut &raw[..]).await.unwrap(), WireFrame::SessionOffer(offer));
}

#[tokio::test]
async fn unknown_frames_are_skipped_unless_they_are_critical() {
    let hello = WireFrame::Hello(Hello {
        proto_major: 1,
        proto_minor: 9,
        caps: caps::SUPPORTED | (1 << 30),
        link_id: [3; 16],
        device_name: "newer".into(),
        sas: [1; 32],
    });
    let mut stream = encode_raw_envelope(0xaa, b"optional", MAX).unwrap();
    stream.extend(hello.encode().unwrap());
    let mut stream = &stream[..];
    assert_eq!(read(&mut stream).await.unwrap(), WireFrame::UnknownNonCritical { frame_type: 0xaa });
    assert_eq!(read(&mut stream).await.unwrap(), hello);
    assert!(read_envelope(&mut stream, MAX).await.unwrap().is_none());

    let critical = encode_raw_envelope(0xab, b"mandatory", MAX).unwrap();
    assert!(matches!(read(&mut &critical[..]).await, Err(ProtoError::UnknownCriticalFrame(0xab))));
}
