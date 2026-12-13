//! CI Gate §8.1 Nightly #4: LocalSend v2.1 Interoperability & Fleet No-Fallback Regression (§7.3).

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;

    use nearlane_compat_ls::{
        CompatError, LocalSendFileMeta, LocalSendInfo, PrepareUploadRequest,
        PrepareUploadResponse, assert_not_fleet_fallback, start_localsend_gateway,
    };
    use nearlane_identity::{FleetRoster, KeyStorageKind, SoftwareIdentityKey};
    use parking_lot::RwLock;
    use tempfile::TempDir;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    async fn raw_http(
        addr: std::net::SocketAddr,
        method: &str,
        path: &str,
        body: &[u8],
        content_type: &str,
    ) -> (u16, String) {
        let mut s = TcpStream::connect(addr).await.unwrap();
        let req = format!(
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        s.write_all(req.as_bytes()).await.unwrap();
        s.write_all(body).await.unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).await.unwrap();
        let status = resp
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse::<u16>()
            .unwrap();
        let body_part = resp.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
        (status, body_part.to_string())
    }

    #[tokio::test]
    async fn localsend_v21_upload_uses_guest_storage_and_blocks_fleet_fallback() {
        let tmp = TempDir::new().unwrap();
        let dest = tmp.path().join("Nearlane");

        let me = SoftwareIdentityKey::generate(KeyStorageKind::EphemeralMemory);
        let fleet_peer = SoftwareIdentityKey::generate(KeyStorageKind::EphemeralMemory);
        let mut roster = FleetRoster::init_new(&me, "MyMac".into()).unwrap();
        roster
            .introduce_member(&me, fleet_peer.spki_der().to_vec(), "MyPhone".into())
            .unwrap();

        // §7.3 Guard: Fleet device MUST NEVER fall back to LocalSend!
        assert!(matches!(
            assert_not_fleet_fallback(&roster, &fleet_peer.spki_hash()),
            Err(CompatError::FleetFallbackForbidden)
        ));

        let roster_arc = Arc::new(RwLock::new(roster));
        let gw = start_localsend_gateway(
            "127.0.0.1:0".parse().unwrap(),
            "Nearlane-Host".into(),
            me.spki_hash().to_hex(),
            dest.clone(),
            Some(roster_arc),
            0,
        )
        .await
        .unwrap();

        // 1. GET /api/localsend/v2/info -> reports v2.1
        let (st, info_body) = raw_http(gw.listen_addr, "GET", "/api/localsend/v2/info", b"", "application/json").await;
        assert_eq!(st, 200);
        let info: LocalSendInfo = serde_json::from_str(&info_body).unwrap();
        assert_eq!(info.version, "2.1");

        // 2. Fleet fingerprint claiming fallback MUST receive 403 Forbidden
        let mut files_fleet = HashMap::new();
        files_fleet.insert(
            "f1".into(),
            LocalSendFileMeta {
                id: "f1".into(),
                file_name: "secret.txt".into(),
                size: 4,
                file_type: "text/plain".into(),
            },
        );
        let fleet_req = PrepareUploadRequest {
            info: LocalSendInfo {
                alias: "MyPhone".into(),
                version: "2.1".into(),
                device_model: "iPhone".into(),
                device_type: "mobile".into(),
                fingerprint: fleet_peer.spki_hash().to_hex(),
                download: false,
            },
            files: files_fleet,
        };
        let (st_fleet, _) = raw_http(
            gw.listen_addr,
            "POST",
            "/api/localsend/v2/prepare-upload",
            &serde_json::to_vec(&fleet_req).unwrap(),
            "application/json",
        )
        .await;
        assert_eq!(st_fleet, 403);

        // 3. Normal LocalSend Guest uploads valid file (while traversal file is rejected)
        let mut files = HashMap::new();
        files.insert(
            "f1".into(),
            LocalSendFileMeta {
                id: "f1".into(),
                file_name: "photo.jpg".into(),
                size: 13,
                file_type: "image/jpeg".into(),
            },
        );
        files.insert(
            "evil".into(),
            LocalSendFileMeta {
                id: "evil".into(),
                file_name: "../../pwn.sh".into(),
                size: 5,
                file_type: "text/plain".into(),
            },
        );
        let guest_req = PrepareUploadRequest {
            info: LocalSendInfo {
                alias: "Visitor".into(),
                version: "2.1".into(),
                device_model: "Pixel".into(),
                device_type: "mobile".into(),
                fingerprint: "visitor-ephemeral-fp".into(),
                download: false,
            },
            files,
        };
        let (st_prep, prep_body) = raw_http(
            gw.listen_addr,
            "POST",
            "/api/localsend/v2/prepare-upload",
            &serde_json::to_vec(&guest_req).unwrap(),
            "application/json",
        )
        .await;
        assert_eq!(st_prep, 200);
        let prep: PrepareUploadResponse = serde_json::from_str(&prep_body).unwrap();
        assert!(prep.files.contains_key("f1"));
        assert!(!prep.files.contains_key("evil"));

        let tok = &prep.files["f1"];
        let upload_path = format!(
            "/api/localsend/v2/upload?sessionId={}&fileId=f1&token={tok}",
            prep.session_id
        );
        let (st_up, _) = raw_http(
            gw.listen_addr,
            "POST",
            &upload_path,
            b"localsend-v21",
            "application/octet-stream",
        )
        .await;
        assert_eq!(st_up, 200);
        assert_eq!(std::fs::read(dest.join("photo.jpg")).unwrap(), b"localsend-v21");
    }
}
