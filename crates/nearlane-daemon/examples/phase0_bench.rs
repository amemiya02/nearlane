//! Phase 0 Calibration Benchmark Runner (S2 Transport, S3 APFS Small-File Sync, S4 P-256 Signing) (§8.2, §9).

use std::fs;
use std::sync::Arc;
use std::time::Instant;

use nearlane_identity::{IdentitySigner, KeyStorageKind, SoftwareIdentityKey, TrustPolicy};
use nearlane_proto::{ALPN_TRANSFER, ManifestEntry, caps, entry_kind};
use nearlane_storage::{
    ConflictPolicy, ReceiveStorageSession, SecurityMetadataPolicy, StorageTargetMode,
};
use nearlane_transport::{
    CongestionAlgorithm, EndpointTuning, MultiPathLink, OfferDecision, create_client_endpoint,
    create_server_endpoint, prepare_files_for_send, receive_transfer_session,
    send_transfer_session,
};

#[tokio::main]
async fn main() {
    println!("=== Nearlane Phase 0 Validation Benchmarks (macOS ARM64) ===\n");

    // --- S4: ECDSA P-256 signing latency (1000 iterations) ---
    {
        let key = SoftwareIdentityKey::generate(KeyStorageKind::EphemeralMemory);
        let msg = [0x42u8; 64];
        let mut samples_us = Vec::with_capacity(1000);
        for _ in 0..1000 {
            let t0 = Instant::now();
            let _ = key.sign_ecdsa_sha256(&msg).unwrap();
            samples_us.push(t0.elapsed().as_micros());
        }
        samples_us.sort_unstable();
        let p50 = samples_us[500];
        let p95 = samples_us[950];
        let p99 = samples_us[990];
        println!("[S4] ECDSA P-256 Signing (1000 runs): P50={p50} us, P95={p95} us, P99={p99} us (threshold: 50,000 us)");
    }

    // --- S3: APFS 10,000 x 4 KiB Small-File Staging + F_FULLFSYNC + Atomic Commit ---
    {
        let tmp = std::env::temp_dir().join(format!("nearlane-s3-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let dest = tmp.join("Nearlane");
        fs::create_dir_all(&dest).unwrap();

        let count: u32 = 10_000;
        let payload_4k = vec![0xABu8; 4096];
        let entries: Vec<ManifestEntry> = (0..count)
            .map(|i| ManifestEntry {
                index: i,
                kind: entry_kind::SMALL_FILE,
                rel_path: format!("batch10k/f_{i:05}.bin"),
                size: 4096,
                mtime_ns: 0,
                exec: false,
            })
            .collect();

        let t0 = Instant::now();
        let mut sess = ReceiveStorageSession::open_or_resume(
            [0x77; 16],
            [0x88; 32],
            dest.clone(),
            None,
            count as u64,
            (count as u64) * 4096,
            4096,
            StorageTargetMode::NativeAtomic,
            ConflictPolicy::AutoRename,
            SecurityMetadataPolicy::fleet_default(),
            0,
        )
        .unwrap();
        sess.ingest_manifest_entries(entries, [0x88; 32]).unwrap();
        // Pack into 4 MiB arenas (~1000 files per arena) just like wire transfer
        for chunk_start in (0..count).step_by(1000) {
            let batch: Vec<(u32, &[u8])> = (chunk_start..(chunk_start + 1000).min(count))
                .map(|i| (i, payload_4k.as_slice()))
                .collect();
            sess.write_verified_arena(&batch).unwrap();
        }
        let ack = sess.commit().unwrap();
        let elapsed = t0.elapsed().as_secs_f64();
        println!(
            "[S3] APFS 10,000 x 4 KiB Small Files (stage + quarantine + fsync + F_FULLFSYNC + atomic rename): {:.3} s (committed={}, SLA target <= 6.0 s)",
            elapsed, ack.committed_entries
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    // --- S2: QUIC Loopback Large-File Throughput (128 MiB Cubic vs BBR) ---
    for alg in [CongestionAlgorithm::Cubic, CongestionAlgorithm::Bbr] {
        let tmp = std::env::temp_dir().join(format!("nearlane-s2-{alg:?}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let src_file = tmp.join("payload_128m.bin");
        let dst_dir = tmp.join("dst");
        fs::create_dir_all(&dst_dir).unwrap();
        let bytes_len = 128 * 1024 * 1024usize;
        let buf = vec![0x5Au8; bytes_len];
        fs::write(&src_file, &buf).unwrap();

        let srv_key = Arc::new(SoftwareIdentityKey::generate(KeyStorageKind::EphemeralMemory));
        let cli_key = Arc::new(SoftwareIdentityKey::generate(KeyStorageKind::EphemeralMemory));
        let tuning = EndpointTuning {
            congestion: alg,
            ..Default::default()
        };

        let server = create_server_endpoint(
            "127.0.0.1:0".parse().unwrap(),
            srv_key.clone(),
            "S2-Recv",
            TrustPolicy::PinExact(cli_key.spki_hash()),
            vec![ALPN_TRANSFER.to_vec()],
            &tuning,
        )
        .unwrap();
        let srv_addr = server.local_addr().unwrap();
        let client = create_client_endpoint(
            Some("127.0.0.1:0".parse().unwrap()),
            cli_key.clone(),
            "S2-Send",
            TrustPolicy::PinExact(srv_key.spki_hash()),
            vec![ALPN_TRANSFER.to_vec()],
            &tuning,
        )
        .unwrap();

        let dst_c = dst_dir.clone();
        let srv_task = tokio::spawn(async move {
            let conn = server.accept().await.unwrap().await.unwrap();
            let (link, _) = MultiPathLink::accept_primary(
                conn,
                "S2-Recv".into(),
                caps::DEFAULT_V1,
                "lo".into(),
            )
            .await
            .unwrap();
            let nearlane_proto::WireFrame::SessionOffer(offer) =
                link.primary_path().unwrap().recv_control().await.unwrap().unwrap()
            else {
                panic!("expected offer");
            };
            let _ = receive_transfer_session(
                &link,
                offer,
                OfferDecision::Accept {
                    dest_root: dst_c,
                    private_staging_base: None,
                    target_mode: StorageTargetMode::NativeAtomic,
                    conflict_policy: ConflictPolicy::AutoRename,
                    security_policy: SecurityMetadataPolicy::fleet_default(),
                    space_reserve_bytes: 0,
                },
                None,
            )
            .await
            .unwrap();
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                link.primary_path().unwrap().connection.closed(),
            )
            .await;
        });

        let conn = client.connect(srv_addr, "nearlane.local").unwrap().await.unwrap();
        let link = MultiPathLink::initiate_primary(conn, "S2-Send".into(), caps::DEFAULT_V1, "lo".into())
            .await
            .unwrap();
        let prepared = prepare_files_for_send([0xAA; 16], &[src_file], false, None).unwrap();
        let t0 = Instant::now();
        let res = send_transfer_session(&link, &prepared, None).await.unwrap();
        let dt = t0.elapsed().as_secs_f64();
        link.close_all(b"done");
        srv_task.await.unwrap();

        let gbps = (res.bytes_sent as f64 * 8.0) / dt / 1e9;
        let mibs = (res.bytes_sent as f64) / dt / (1024.0 * 1024.0);
        println!(
            "[S2] QUIC mTLS1.3 128 MiB end-to-end ({alg:?}, incl. disk read/BLAKE3/disk write/F_FULLFSYNC): {:.3} s => {:.2} MiB/s ({:.2} Gbit/s)",
            dt, mibs, gbps
        );
        let _ = fs::remove_dir_all(&tmp);
    }
}
