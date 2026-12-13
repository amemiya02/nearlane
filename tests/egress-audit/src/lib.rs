//! CI Gate §8.1 #4: Zero Public Internet Egress Static & Runtime Audit.

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet, VecDeque};
    use std::process::Command;

    use nearlane_discovery::{NetworkFingerprint, UnicastProbeCache, is_local_or_private_ip};
    use nearlane_identity::SpkiHash;

    const BANNED_HTTP_CLIENTS: &[&str] = &[
        "reqwest",
        "ureq",
        "surf",
        "isahc",
        "awc",
        "curl",
        "curl-sys",
        "hyper-tls",
        "hyper-rustls",
    ];

    const ZERO_EGRESS_PACKAGES: &[&str] = &[
        "nearlane-proto",
        "nearlane-identity",
        "nearlane-discovery",
        "nearlane-transport",
        "nearlane-storage",
        "nearlane-core",
        "nearlane-ipc",
        "nearlane-daemon",
        "nearlane-ffi",
        "nearlane-thumb",
    ];

    #[test]
    fn static_dependency_audit_bans_http_clients_outside_updater() {
        let output = Command::new("cargo")
            .args(["metadata", "--format-version", "1", "--no-deps"])
            .output()
            .expect("cargo metadata runs");
        assert!(output.status.success());

        let full_out = Command::new("cargo")
            .args(["metadata", "--format-version", "1"])
            .output()
            .expect("cargo metadata full");
        assert!(full_out.status.success());

        let meta: serde_json::Value = serde_json::from_slice(&full_out.stdout).unwrap();
        let packages = meta["packages"].as_array().unwrap();
        let mut id_to_name: HashMap<String, String> = HashMap::new();
        for p in packages {
            id_to_name.insert(
                p["id"].as_str().unwrap().to_string(),
                p["name"].as_str().unwrap().to_string(),
            );
        }

        let nodes = meta["resolve"]["nodes"].as_array().unwrap();
        let mut adj: HashMap<String, Vec<String>> = HashMap::new();
        for n in nodes {
            let id = n["id"].as_str().unwrap().to_string();
            let deps: Vec<String> = n["dependencies"]
                .as_array()
                .unwrap()
                .iter()
                .map(|d| d.as_str().unwrap().to_string())
                .collect();
            adj.insert(id, deps);
        }

        for pkg_name in ZERO_EGRESS_PACKAGES {
            let Some((root_id, _)) = id_to_name.iter().find(|(_, n)| n.as_str() == *pkg_name) else {
                panic!("package {pkg_name} missing from workspace metadata");
            };
            let mut visited = HashSet::new();
            let mut q = VecDeque::new();
            q.push_back(root_id.clone());
            visited.insert(root_id.clone());

            while let Some(cur) = q.pop_front() {
                if let Some(name) = id_to_name.get(&cur) {
                    assert!(
                        !BANNED_HTTP_CLIENTS.contains(&name.as_str()),
                        "EGRESS AUDIT VIOLATION: banned HTTP client '{name}' found in dependency tree of '{pkg_name}'"
                    );
                    assert_ne!(
                        name.as_str(),
                        "nearlane-updater",
                        "EGRESS AUDIT VIOLATION: nearlane-updater leaked into '{pkg_name}'"
                    );
                }
                if let Some(children) = adj.get(&cur) {
                    for ch in children {
                        if visited.insert(ch.clone()) {
                            q.push_back(ch.clone());
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn runtime_filters_all_public_routable_ips() {
        for pub_ip in [
            "1.1.1.1",
            "8.8.8.8",
            "93.184.216.34",
            "142.250.190.46",
            "2606:4700:4700::1111",
            "2001:4860:4860::8888",
        ] {
            assert!(
                !is_local_or_private_ip(pub_ip.parse().unwrap()),
                "public IP {pub_ip} must be rejected"
            );
        }

        let mut cache = UnicastProbeCache::default();
        let fp = NetworkFingerprint {
            gateway_mac: Some("aa:bb:cc:dd:ee:01".into()),
            ssid: Some("OfficeLAN".into()),
        };
        cache.record(
            fp.clone(),
            SpkiHash([1; 32]),
            vec!["8.8.8.8:53318".parse().unwrap()],
            1000,
        );
        assert!(cache.probe_candidates(&fp).is_empty());
    }
}
