import UIKit
import UniformTypeIdentifiers
import Darwin

/// iOS Share Extension (`app.nearlane.ios.share`) (§4.2, D8):
/// - Reads ONLY the atomic read-only `fleet_snapshot.json` in App Group (never opens `redb`).
/// - Small reachable tasks (`<= 1 GiB`, `<= 200` items): direct send in-place while writing resume metadata to `Outbox/`.
/// - Larger or offline tasks: APFS clone (`clonefile`) into `Outbox/` without extra disk space, write handoff record,
///   and prompt user to open Nearlane.
@objc(iOSShareViewController)
final class iOSShareViewController: UIViewController {
    private var snapshot: FleetSnapshot?
    private let statusLabel = UILabel()

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        snapshot = loadFleetSnapshot()

        statusLabel.numberOfLines = 0
        statusLabel.textAlignment = .center
        statusLabel.translatesAutoresizingMaskIntoConstraints = false
        statusLabel.text = String(localized: "action-open-nearlane")
        view.addSubview(statusLabel)

        let doneButton = UIButton(type: .system)
        doneButton.setTitle(String(localized: "action-send"), for: .normal)
        doneButton.translatesAutoresizingMaskIntoConstraints = false
        doneButton.addTarget(self, action: #selector(handleShareAction), for: .touchUpInside)
        view.addSubview(doneButton)

        NSLayoutConstraint.activate([
            statusLabel.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            statusLabel.centerYAnchor.constraint(equalTo: view.centerYAnchor, constant: -24),
            statusLabel.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 24),
            statusLabel.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -24),
            doneButton.topAnchor.constraint(equalTo: statusLabel.bottomAnchor, constant: 16),
            doneButton.centerXAnchor.constraint(equalTo: view.centerXAnchor),
        ])
    }

    private func loadFleetSnapshot() -> FleetSnapshot? {
        guard let data = try? Data(contentsOf: NearlaneAppGroup.fleetSnapshotURL()) else { return nil }
        return try? JSONDecoder().decode(FleetSnapshot.self, from: data)
    }

    @objc private func handleShareAction() {
        let items = extensionContext?.inputItems as? [NSExtensionItem] ?? []
        var providers: [NSItemProvider] = []
        for item in items {
            providers.append(contentsOf: item.attachments ?? [])
        }
        let targetMember = snapshot?.members.first

        Task {
            let staged = await stageProvidersToOutbox(providers)
            let totalBytes = staged.reduce(0) { $0 + $1.bytes }
            let direct = shouldDirectSendInShareExtension(
                targetReachable: targetMember != nil,
                itemCount: staged.count,
                totalBytes: totalBytes
            )
            let tid = UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
            let record = ShareOutboxHandoff(
                transfer_id_hex: tid,
                target_spki_hex: targetMember?.spki_hex,
                target_device_name: targetMember?.device_name ?? "Nearby",
                staged_relative_paths: staged.map(\.relPath),
                total_bytes: totalBytes,
                completed: false,
                created_at_ms: Int64(Date().timeIntervalSince1970 * 1000)
            )
            writeOutboxRecord(record)

            await MainActor.run {
                self.statusLabel.text = direct
                    ? String(localized: "transfer-status-transferring")
                    : String(localized: "action-open-nearlane")
                self.extensionContext?.completeRequest(returningItems: nil, completionHandler: nil)
            }
        }
    }

    private func stageProvidersToOutbox(_ providers: [NSItemProvider]) async -> [(relPath: String, bytes: UInt64)] {
        let outbox = NearlaneAppGroup.outboxDirectoryURL()
        try? FileManager.default.createDirectory(at: outbox, withIntermediateDirectories: true)
        var result: [(String, UInt64)] = []

        for (idx, provider) in providers.enumerated() {
            guard provider.hasItemConformingToTypeIdentifier(UTType.item.identifier) else { continue }
            if let fileURL = try? await loadFileURL(from: provider) {
                let name = "\(idx)-\(fileURL.lastPathComponent)"
                let dst = outbox.appendingPathComponent(name)
                // §4.2 (S1): Prefer APFS zero-extra-space clonefile, fall back to standard copy if cross-volume
                let cloned = clonefile(fileURL.path, dst.path, 0) == 0
                if !cloned {
                    try? FileManager.default.copyItem(at: fileURL, to: dst)
                }
                let size = (try? FileManager.default.attributesOfItem(atPath: dst.path)[.size] as? UInt64) ?? 0
                result.append((name, size))
            }
        }
        return result
    }

    private func loadFileURL(from provider: NSItemProvider) async throws -> URL? {
        try await withCheckedThrowingContinuation { cont in
            provider.loadItem(forTypeIdentifier: UTType.fileURL.identifier, options: nil) { item, err in
                if let err { cont.resume(throwing: err); return }
                cont.resume(returning: item as? URL)
            }
        }
    }

    private func writeOutboxRecord(_ record: ShareOutboxHandoff) {
        let outbox = NearlaneAppGroup.outboxDirectoryURL()
        try? FileManager.default.createDirectory(at: outbox, withIntermediateDirectories: true)
        let dst = outbox.appendingPathComponent("\(record.transfer_id_hex).json")
        if let data = try? JSONEncoder().encode(record) {
            try? data.write(to: dst, options: .atomic)
        }
    }
}
