//! CI Gate §8.1 PR #3: Multi-Daemon Pairing, Multi-Path Failover, Guest Approval,
//! Offline Queue, and Mixed Large+Small Chaos Integration Tests.

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;

    use nearlane_core::{CoreEvent, EngineConfig, NearlaneEngine};
    use nearlane_identity::{KeyStorageKind, SoftwareIdentityKey, TrustPolicy};
    use nearlane_ipc::{IpcClient, IpcRequest, IpcResponse};
    use nearlane_proto::{ALPN_TRANSFER, caps};
    use nearlane_transport::{
        EndpointTuning, IncomingConnectionKind, MultiPathLink, classify_incoming_connection,
        create_client_endpoint, create_server_endpoint,
    };
    use tempfile::TempDir;

    #[tokio::test]
    async fn full_two_daemon_qr_pairing_fleet_transfer_and_guest_approval() {
        let tmp = TempDir::new().unwrap();
        let alice_dir = tmp.path().join("alice_data");
        let bob_dir = tmp.path().join("bob_data");
        let bob_recv_root = tmp.path().join("bob_downloads");
        fs::create_dir_all(&bob_recv_root).unwrap();

        let alice_sock = tmp.path().join("alice.sock");
        let bob_sock = tmp.path().join("bob.sock");

        let alice_daemon = nearlane_daemon::start_daemon(
            Some(alice_dir),
            Some(alice_sock.clone()),
            "127.0.0.1".parse().unwrap(),
            Some(0),
            Some("Alice-Mac".into()),
            false,
        )
        .await
        .unwrap();

        let bob_daemon = nearlane_daemon::start_daemon(
            Some(bob_dir),
            Some(bob_sock.clone()),
            "127.0.0.1".parse().unwrap(),
            Some(0),
            Some("Bob-Linux".into()),
            false,
        )
        .await
        .unwrap();

        // Point Bob's receiver delivery root to isolated temp directory
        {
            let mut pol = bob_daemon.engine.policy.write();
            pol.default_root = bob_recv_root.clone();
            pol.delivery_roots[0].path = bob_recv_root.clone();
        }
        let bob_addr = bob_daemon.engine.listen_addr;

        // 1. Test Guest transfer first (before pairing) — requires explicit human approval!
        let src_guest = tmp.path().join("guest_note.txt");
        fs::write(&src_guest, b"hello from guest").unwrap();

        let mut bob_events = bob_daemon.engine.subscribe_events();
        let bob_eng_clone = Arc::clone(&bob_daemon.engine);
        let approve_task = tokio::spawn(async move {
            while let Ok(ev) = bob_events.recv().await {
                if let CoreEvent::GuestOfferPending { offer_id, .. } = ev {
                    bob_eng_clone
                        .respond_guest_offer(&offer_id, true, false)
                        .unwrap();
                    break;
                }
            }
        });

        let mut alice_cli = IpcClient::connect(&alice_sock, "test").await.unwrap();
        let guest_resp = alice_cli
            .call(&IpcRequest::SendFiles {
                target_addr: bob_addr.to_string(),
                fleet_spki_hex: None,
                paths: vec![src_guest.to_string_lossy().into_owned()],
                follow_symlinks: false,
            })
            .await
            .unwrap();
        approve_task.await.unwrap();
        assert!(matches!(guest_resp, IpcResponse::SendOutcome(_)));
        assert_eq!(
            fs::read(bob_recv_root.join("guest_note.txt")).unwrap(),
            b"hello from guest"
        );

        // 2. Pair Alice and Bob via QR URI over IPC (`nearlane-pair/1`)
        let mut bob_cli = IpcClient::connect(&bob_sock, "test").await.unwrap();
        let IpcResponse::PairingStarted(pair_info) =
            bob_cli.call(&IpcRequest::PairOpen).await.unwrap()
        else {
            panic!("expected PairingStarted");
        };

        let join_resp = alice_cli
            .call(&IpcRequest::PairJoinQr {
                qr_uri: pair_info.qr_uri,
                override_addr: Some(bob_addr.to_string()),
            })
            .await
            .unwrap();
        assert!(matches!(join_resp, IpcResponse::FleetMember(_)));

        // 3. Now send mixed Fleet batch (300 small files + 10 MiB large file + empty dir) — ZERO prompt needed!
        let batch_dir = tmp.path().join("fleet_batch");
        fs::create_dir_all(batch_dir.join("small")).unwrap();
        fs::create_dir_all(batch_dir.join("empty_folder")).unwrap();
        for i in 0..300 {
            fs::write(
                batch_dir.join(format!("small/f_{i:04}.txt")),
                format!("small-payload-{i:04}-nearlane"),
            )
            .unwrap();
        }
        let large_bytes: Vec<u8> = (0..(10 * 1024 * 1024)).map(|i| ((i * 31) % 256) as u8).collect();
        let expected_large_hash = blake3::hash(&large_bytes);
        fs::write(batch_dir.join("video_10m.bin"), &large_bytes).unwrap();

        let bob_spki = bob_daemon.engine.spki_hash().to_hex();
        let fleet_resp = alice_cli
            .call(&IpcRequest::SendFiles {
                target_addr: bob_addr.to_string(),
                fleet_spki_hex: Some(bob_spki.clone()),
                paths: vec![batch_dir.to_string_lossy().into_owned()],
                follow_symlinks: false,
            })
            .await
            .unwrap();

        let IpcResponse::SendOutcome(out) = fleet_resp else {
            panic!("expected SendOutcome, got {fleet_resp:?}");
        };
        assert_eq!(out.committed_entries, 304); // fleet_batch, small, empty_folder, 300 small files, video_10m.bin
        assert_eq!(out.rejected_total, 0);

        let received_large = fs::read(bob_recv_root.join("fleet_batch/video_10m.bin")).unwrap();
        assert_eq!(blake3::hash(&received_large), expected_large_hash);
        assert!(bob_recv_root.join("fleet_batch/empty_folder").is_dir());
        assert_eq!(
            fs::read_to_string(bob_recv_root.join("fleet_batch/small/f_0299.txt")).unwrap(),
            "small-payload-0299-nearlane"
        );

        // 4. Send text payload (no file created on receiver §5.4)
        let mut bob_text_ev = bob_daemon.engine.subscribe_events();
        let text_resp = alice_cli
            .call(&IpcRequest::SendText {
                target_addr: bob_addr.to_string(),
                fleet_spki_hex: Some(bob_spki),
                text: "Hello Nearlane Text!".into(),
                is_clipboard: false,
            })
            .await
            .unwrap();
        assert!(matches!(text_resp, IpcResponse::SendOutcome(_)));
        let mut saw_text = false;
        for _ in 0..10 {
            if let Ok(CoreEvent::TextReceived { text, .. }) =
                tokio::time::timeout(std::time::Duration::from_secs(1), bob_text_ev.recv())
                    .await
                    .unwrap()
            {
                assert_eq!(text, "Hello Nearlane Text!");
                saw_text = true;
                break;
            }
        }
        assert!(saw_text);

        // 5. Export diagnostics bundle and confirm it is valid English JSON
        let diag_path = tmp.path().join("diag.json");
        let diag_resp = alice_cli
            .call(&IpcRequest::DiagExport {
                output_path: diag_path.to_string_lossy().into_owned(),
            })
            .await
            .unwrap();
        assert!(matches!(diag_resp, IpcResponse::DiagExported { .. }));
        let diag_json: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&diag_path).unwrap()).unwrap();
        assert_eq!(diag_json["locale"], "en");
        assert_eq!(diag_json["redacted"], true);

        drop(alice_daemon);
        drop(bob_daemon);
    }

    #[tokio::test]
    async fn multipath_secondary_binding_and_primary_control_failover() {
        let srv_key = Arc::new(SoftwareIdentityKey::generate(KeyStorageKind::EphemeralMemory));
        let cli_key = Arc::new(SoftwareIdentityKey::generate(KeyStorageKind::EphemeralMemory));
        let tuning = EndpointTuning::default();

        let server = create_server_endpoint(
            "127.0.0.1:0".parse().unwrap(),
            srv_key.clone(),
            "Srv",
            TrustPolicy::PinExact(cli_key.spki_hash()),
            vec![ALPN_TRANSFER.to_vec()],
            &tuning,
        )
        .unwrap();
        let srv_addr = server.local_addr().unwrap();

        let client = create_client_endpoint(
            Some("127.0.0.1:0".parse().unwrap()),
            cli_key.clone(),
            "Cli",
            TrustPolicy::PinExact(srv_key.spki_hash()),
            vec![ALPN_TRANSFER.to_vec()],
            &tuning,
        )
        .unwrap();

        let srv_task = tokio::spawn(async move {
            let c1 = server.accept().await.unwrap().await.unwrap();
            let IncomingConnectionKind::Primary {
                conn,
                mut send,
                recv,
                hello,
                peer_spki_hash,
                tls_exporter,
            } = classify_incoming_connection(c1).await.unwrap()
            else {
                panic!("expected primary");
            };
            let reply = nearlane_proto::Hello {
                proto_major: 1,
                proto_minor: 0,
                caps: caps::DEFAULT_V1,
                link_id: hello.link_id,
                device_name: "Srv".into(),
            };
            nearlane_proto::write_envelope_async(
                &mut send,
                nearlane_proto::frame_type::HELLO,
                &reply,
                nearlane_proto::MAX_CONTROL_FRAME_BYTES,
            )
            .await
            .unwrap();
            let link = MultiPathLink::from_accepted_primary(
                hello.link_id,
                peer_spki_hash,
                hello.device_name,
                caps::DEFAULT_V1,
                Arc::new(nearlane_transport::PathHandle {
                    path_id: 0,
                    connection: conn,
                    control_send: tokio::sync::Mutex::new(send),
                    control_recv: tokio::sync::Mutex::new(recv),
                    tls_exporter,
                    metrics: parking_lot::RwLock::new(nearlane_transport::PathMetrics::new(
                        0,
                        "lo0".into(),
                    )),
                }),
            );

            // Accept secondary connection & verify HMAC PathAttach binding (§5.3)
            let c2 = server.accept().await.unwrap().await.unwrap();
            let IncomingConnectionKind::Secondary {
                conn: c2,
                send: s2,
                recv: r2,
                attach,
            } = classify_incoming_connection(c2).await.unwrap()
            else {
                panic!("expected secondary PathAttach");
            };
            let pid = link
                .verify_and_accept_secondary(c2, s2, r2, &attach, "lo1".into())
                .unwrap();
            assert_eq!(pid, 1);

            // Receive ControlResume on promoted secondary path when primary drops!
            let promoted = link.get_path(1).unwrap();
            let f = promoted.recv_control().await.unwrap().unwrap();
            assert!(matches!(f, nearlane_proto::WireFrame::ControlResume(_)));
        });

        let c1 = client.connect(srv_addr, "nearlane.local").unwrap().await.unwrap();
        let link = MultiPathLink::initiate_primary(c1, "Cli".into(), caps::DEFAULT_V1, "lo0".into())
            .await
            .unwrap();
        let c2 = client.connect(srv_addr, "nearlane.local").unwrap().await.unwrap();
        let sec_id = link.attach_secondary(c2, "lo1".into()).await.unwrap();
        assert_eq!(sec_id, 1);
        assert_eq!(link.live_paths().len(), 2);

        // Inject Primary path failure -> Secondary path 1 MUST promote to primary and send ControlResume!
        let promoted = link.mark_path_down(0).await.unwrap();
        assert_eq!(promoted, Some(1));
        assert_eq!(link.primary_path().unwrap().path_id, 1);

        srv_task.await.unwrap();
    }

    #[tokio::test]
    async fn offline_queue_delivers_when_peer_comes_online_and_catches_staleness() {
        let tmp = TempDir::new().unwrap();
        let alice = NearlaneEngine::start(EngineConfig {
            data_dir: tmp.path().join("a"),
            bind_ip: "127.0.0.1".parse().unwrap(),
            listen_port: Some(0),
            device_name: Some("Alice".into()),
            enable_mdns: false,
            enable_keepalive: false,
            space_reserve_bytes: 0,
        })
        .await
        .unwrap();

        let bob = NearlaneEngine::start(EngineConfig {
            data_dir: tmp.path().join("b"),
            bind_ip: "127.0.0.1".parse().unwrap(),
            listen_port: Some(0),
            device_name: Some("Bob".into()),
            enable_mdns: false,
            enable_keepalive: false,
            space_reserve_bytes: 0,
        })
        .await
        .unwrap();

        let bob_dst = tmp.path().join("bob_dst");
        {
            let mut pol = bob.policy.write();
            pol.default_root = bob_dst.clone();
            pol.delivery_roots[0].path = bob_dst.clone();
        }

        let qr = bob.open_pairing_window().encode_uri();
        alice.pair_via_qr(&qr, Some(bob.listen_addr)).await.unwrap();

        let f_ok = tmp.path().join("queued_ok.txt");
        fs::write(&f_ok, b"queued-content").unwrap();
        alice
            .enqueue_offline_transfer(bob.spki_hash(), "Bob".into(), vec![f_ok])
            .unwrap();

        let f_mut = tmp.path().join("queued_mut.txt");
        fs::write(&f_mut, b"v1").unwrap();
        alice
            .enqueue_offline_transfer(bob.spki_hash(), "Bob".into(), vec![f_mut.clone()])
            .unwrap();
        // Mutate second file before Bob comes online -> MUST be caught as stale (§7.1)!
        fs::write(&f_mut, b"v2-modified").unwrap();

        let delivered = alice
            .flush_offline_queue_for_peer(bob.spki_hash(), bob.listen_addr)
            .await
            .unwrap();
        assert_eq!(delivered, 1);
        assert_eq!(fs::read(bob_dst.join("queued_ok.txt")).unwrap(), b"queued-content");
        assert!(!bob_dst.join("queued_mut.txt").exists());
    }
}
