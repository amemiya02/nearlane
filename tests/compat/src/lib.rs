//! CI Gate §8.1 #5: Cross-Version Wire Protocol & IPC Evolution Tests (§4.4, §5.7).

#[cfg(test)]
mod tests {
    use nearlane_ipc::{IpcClient, IpcRequest, IpcResponse};
    use nearlane_proto::{
        Hello, MAX_CONTROL_FRAME_BYTES, ProtoError, SessionOffer, WireFrame, caps,
        decode_envelope_slice, encode_raw_envelope, frame_type, transfer_kind,
    };
    use tempfile::TempDir;

    #[test]
    fn wire_evolution_forward_compat_trailing_fields_and_unknown_codes() {
        // Simulate a future v1.2 peer appending 16 extra bytes to SessionOffer and using an unknown verdict/kind code
        let offer = SessionOffer {
            transfer_id: [0x55; 16],
            manifest_root: [0xAA; 32],
            kind: 999, // unknown future TransferKind u16 code
            total_entries: 42,
            total_bytes: 1024,
            max_file_bytes: 512,
            top_level_names: vec!["future.dat".into()],
            preview: None,
        };
        let mut payload = postcard::to_allocvec(&offer).unwrap();
        payload.extend_from_slice(&[0x01, 0x02, 0x03, 0x04, 0xFE, 0xED]);

        let raw =
            encode_raw_envelope(frame_type::SESSION_OFFER, &payload, MAX_CONTROL_FRAME_BYTES)
                .unwrap();
        let (env, _) = decode_envelope_slice(&raw, MAX_CONTROL_FRAME_BYTES).unwrap();
        let WireFrame::SessionOffer(decoded) = WireFrame::decode(env).unwrap() else {
            panic!("expected SessionOffer");
        };
        assert_eq!(decoded, offer);
        assert_ne!(decoded.kind, transfer_kind::FILE);
    }

    #[test]
    fn unknown_non_critical_frame_skipped_while_critical_rejected() {
        let mut stream = Vec::new();
        // Even type 0xAA = non-critical future telemetry/hint frame
        stream.extend(
            encode_raw_envelope(0xAA, b"future-optional-extension", MAX_CONTROL_FRAME_BYTES)
                .unwrap(),
        );
        // Followed by normal Hello
        let hello = Hello {
            proto_major: 1,
            proto_minor: 2,
            caps: caps::DEFAULT_V1 | (1 << 30), // unknown future cap bit ignored
            link_id: [3; 16],
            device_name: "FuturePeer".into(),
        };
        stream.extend(WireFrame::Hello(hello.clone()).encode().unwrap());

        let (env1, n1) = decode_envelope_slice(&stream, MAX_CONTROL_FRAME_BYTES).unwrap();
        assert!(matches!(
            WireFrame::decode(env1).unwrap(),
            WireFrame::UnknownNonCritical { frame_type: 0xAA, .. }
        ));
        let (env2, _) = decode_envelope_slice(&stream[n1..], MAX_CONTROL_FRAME_BYTES).unwrap();
        assert_eq!(WireFrame::decode(env2).unwrap(), WireFrame::Hello(hello));

        // Odd type 0xAB = unknown critical frame -> MUST error
        let crit = encode_raw_envelope(0xAB, b"mandatory", MAX_CONTROL_FRAME_BYTES).unwrap();
        let (env_crit, _) = decode_envelope_slice(&crit, MAX_CONTROL_FRAME_BYTES).unwrap();
        assert!(matches!(
            WireFrame::decode(env_crit),
            Err(ProtoError::UnknownCriticalFrame(0xAB))
        ));
    }

    #[tokio::test]
    async fn ipc_server_supports_current_v1_and_previous_v0_major_versions() {
        let tmp = TempDir::new().unwrap();
        let sock = tmp.path().join("d.sock");
        let _daemon = nearlane_daemon::start_daemon(
            Some(tmp.path().join("data")),
            Some(sock.clone()),
            "127.0.0.1".parse().unwrap(),
            Some(0),
            Some("CompatNode".into()),
            false,
        )
        .await
        .unwrap();

        // Client on current IPC v1 succeeds
        let mut c1 = IpcClient::connect_with_version(&sock, "cli-v1", 1, 0)
            .await
            .unwrap();
        assert_eq!(c1.server_major, 1);
        assert!(matches!(c1.call(&IpcRequest::Status).await.unwrap(), IpcResponse::Status(_)));

        // Client on previous IPC v0 also succeeds (§4.4 N and N-1 rule!)
        let mut c0 = IpcClient::connect_with_version(&sock, "ext-v0", 0, 9)
            .await
            .unwrap();
        assert_eq!(c0.server_major, 0);
        assert!(matches!(c0.call(&IpcRequest::Status).await.unwrap(), IpcResponse::Status(_)));

        // Client on unsupported future IPC v99 is rejected cleanly
        let c99 = IpcClient::connect_with_version(&sock, "future-v99", 99, 0).await;
        assert!(c99.is_err());
    }
}
