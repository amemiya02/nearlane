import SwiftUI
import Network
import Photos
import Intents
import ActivityKit
import BackgroundTasks

@main
struct NearlaneiOSApp: App {
    @StateObject private var coordinator = NearlaneMobileCoordinator()
    @Environment(\.scenePhase) private var scenePhase

    var body: some Scene {
        WindowGroup {
            NearlaneiOSRootView(coordinator: coordinator)
                .onChange(of: scenePhase) { _, phase in
                    switch phase {
                    case .active:
                        coordinator.startForegroundListening()
                        coordinator.absorbShareOutbox()
                    case .background:
                        coordinator.scheduleContinuedProcessingIfNeeded()
                    default:
                        break
                    }
                }
        }
    }
}

@MainActor
final class NearlaneMobileCoordinator: ObservableObject {
    @Published var isListeningForeground = false
    @Published var discoveredPeers: [DiscoveredPeerInfo] = []
    @Published var fleetMembers: [FleetPeerSnapshot] = []
    @Published var pendingHandoffs: [ShareOutboxHandoff] = []
    @Published var statusBanner: String = ""

    private var browser: NWBrowser?
    private var activeActivity: Activity<NearlaneTransferAttributes>?

    struct DiscoveredPeerInfo: Identifiable, Sendable {
        let id: String
        let name: String
        let isFleetHint: Bool
    }

    /// §4.2: iOS listens and receives ONLY while the app is in the foreground (D8).
    func startForegroundListening() {
        guard !isListeningForeground else { return }
        isListeningForeground = true

        // §5.2 L1: Native Apple NWBrowser over `_nearlane._udp` (requires NSBonjourServices, no multicast entitlement)
        let params = NWParameters()
        params.includePeerToPeer = false // Phase 4 L4 opt-in (§5.2)
        let b = NWBrowser(for: .bonjour(type: "_nearlane._udp", domain: nil), using: params)
        b.browseResultsChangedHandler = { [weak self] results, _ in
            let mapped: [DiscoveredPeerInfo] = results.compactMap { res in
                if case let .service(name, _, _, _) = res.endpoint {
                    return DiscoveredPeerInfo(id: name, name: name, isFleetHint: false)
                }
                return nil
            }
            Task { @MainActor in
                self?.discoveredPeers = mapped
            }
        }
        b.start(queue: .main)
        self.browser = b

        publishReadOnlyFleetSnapshot()
    }

    /// §4.2: Write atomic read-only Fleet snapshot to App Group container so Share Extension never touches redb.
    func publishReadOnlyFleetSnapshot() {
        let snap = FleetSnapshot(
            schema_version: 1,
            local_device_name: UIDevice.current.name,
            updated_at_ms: Int64(Date().timeIntervalSince1970 * 1000),
            members: fleetMembers
        )
        let url = NearlaneAppGroup.fleetSnapshotURL()
        let tmp = url.appendingPathExtension("tmp")
        if let data = try? JSONEncoder().encode(snap) {
            try? FileManager.default.createDirectory(at: NearlaneAppGroup.containerURL(), withIntermediateDirectories: true)
            try? data.write(to: tmp, options: .atomic)
            _ = try? FileManager.default.replaceItemAt(url, withItemAt: tmp)
        }
    }

    /// §4.2: Absorb independent handoff / interrupted direct-send files written by Share Extension into `Outbox/`.
    func absorbShareOutbox() {
        let outbox = NearlaneAppGroup.outboxDirectoryURL()
        guard let urls = try? FileManager.default.contentsOfDirectory(at: outbox, includingPropertiesForKeys: nil) else {
            return
        }
        var loaded: [ShareOutboxHandoff] = []
        for file in urls where file.pathExtension == "json" {
            if let data = try? Data(contentsOf: file),
               let rec = try? JSONDecoder().decode(ShareOutboxHandoff.self, from: data) {
                loaded.append(rec)
            }
        }
        pendingHandoffs = loaded
    }

    /// §4.2 & D13 (iOS 26+): Register `BGContinuedProcessingTask` when leaving foreground during active transfer.
    func scheduleContinuedProcessingIfNeeded() {
        guard !pendingHandoffs.isEmpty else { return }
        if #available(iOS 26.0, *) {
            let req = BGContinuedProcessingTaskRequest(
                identifier: "app.nearlane.ios.transfer.continued",
                title: String(localized: "app-name"),
                subtitle: String(localized: "transfer-status-transferring")
            )
            try? BGTaskScheduler.shared.submit(req)
        }
    }

    /// §4.2: Stream photo/video directly via `PHAssetResourceManager` without creating a full temporary copy.
    func streamPhotoAsset(_ asset: PHAsset, onChunk: @escaping @Sendable (Data) -> Void, completion: @escaping @Sendable (Error?) -> Void) {
        let resources = PHAssetResource.assetResources(for: asset)
        guard let primary = resources.first else {
            completion(nil)
            return
        }
        let opts = PHAssetResourceRequestOptions()
        opts.isNetworkAccessAllowed = false // §1.1 #1: strictly offline, zero cloud download
        PHAssetResourceManager.default().requestData(for: primary, options: opts, dataReceivedHandler: onChunk, completionHandler: completion)
    }

    /// §4.2: Live Activity MUST be started in foreground via `Activity.request` (no remote push).
    func startTransferLiveActivity(transferId: String, peerName: String, totalBytes: UInt64, totalItems: Int) {
        guard ActivityAuthorizationInfo().areActivitiesEnabled else { return }
        let attrs = NearlaneTransferAttributes(transferId: transferId, peerName: peerName, direction: "send")
        let initial = NearlaneTransferAttributes.ContentState(
            bytesTransferred: 0,
            totalBytes: totalBytes,
            itemsCompleted: 0,
            totalItems: totalItems,
            speedBytesPerSec: 0,
            statusKey: "transfer-status-transferring"
        )
        activeActivity = try? Activity.request(
            attributes: attrs,
            content: .init(state: initial, staleDate: nil),
            pushType: nil
        )
    }

    /// §7.1: Donate `INSendMessageIntent` so frequent Fleet targets appear in iOS Share Sheet suggestions.
    func donateShareSuggestion(for member: FleetPeerSnapshot) {
        let handle = INPersonHandle(value: member.spki_hex, type: .unknown)
        let person = INPerson(personHandle: handle, nameComponents: nil, displayName: member.device_name, image: nil, contactIdentifier: nil, customIdentifier: member.spki_hex)
        let intent = INSendMessageIntent(recipients: [person], outgoingMessageType: .outgoingMessageText, content: nil, speakableGroupName: INSpeakableString(spokenPhrase: member.device_name), conversationIdentifier: member.spki_hex, serviceName: "Nearlane", sender: nil, attachments: nil)
        let interaction = INInteraction(intent: intent, response: nil)
        interaction.donate(completion: nil)
    }
}

struct NearlaneiOSRootView: View {
    @ObservedObject var coordinator: NearlaneMobileCoordinator
    @State private var visibility: Int = 0

    var body: some View {
        NavigationStack {
            List {
                Section {
                    HStack(spacing: 14) {
                        ZStack {
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .fill(LinearGradient(colors: [Color(red: 0.05, green: 0.09, blue: 0.17), Color(red: 0.08, green: 0.14, blue: 0.26)], startPoint: .topLeading, endPoint: .bottomTrailing))
                                .frame(width: 48, height: 48)
                            Image(systemName: coordinator.isListeningForeground ? "antenna.radiowaves.left.and.right" : "pause.circle")
                                .font(.title2)
                                .foregroundStyle(.cyan)
                        }
                        VStack(alignment: .leading, spacing: 3) {
                            HStack(spacing: 6) {
                                Text(String(localized: "app-name")).font(.headline)
                                Text("UDP 53318")
                                    .font(.caption2.monospaced())
                                    .padding(.horizontal, 6).padding(.vertical, 2)
                                    .background(Color.cyan.opacity(0.16), in: Capsule())
                                    .foregroundStyle(.cyan)
                            }
                            Text(String(localized: "device-ios-open-required"))
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                        Circle()
                            .fill(coordinator.isListeningForeground ? Color.green : Color.gray)
                            .frame(width: 10, height: 10)
                    }
                    .padding(.vertical, 4)

                    Picker("Visibility", selection: $visibility) {
                        Text(String(localized: "visibility-everyone")).tag(0)
                        Text(String(localized: "visibility-fleet-only")).tag(1)
                        Text(String(localized: "visibility-stealth")).tag(2)
                    }
                    .pickerStyle(.segmented)
                }

                Section(String(localized: "mode-fleet")) {
                    Label {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("ECDSA P-256 · TLS 1.3 mTLS")
                                .font(.subheadline.weight(.medium))
                            Text(String(localized: "device-key-hardware"))
                                .font(.caption).foregroundStyle(.secondary)
                        }
                    } icon: {
                        Image(systemName: "lock.shield.fill").foregroundStyle(.blue)
                    }
                    NavigationLink {
                        Text(String(localized: "pair-title"))
                    } label: {
                        Label(String(localized: "pair-title"), systemImage: "qrcode.viewfinder")
                    }
                }

                if !coordinator.pendingHandoffs.isEmpty {
                    Section("Outbox Handoffs") {
                        ForEach(coordinator.pendingHandoffs) { item in
                            VStack(alignment: .leading) {
                                Text(item.target_device_name).font(.headline)
                                Text("\(item.staged_relative_paths.count) items · \(item.total_bytes) B")
                                    .font(.caption).foregroundStyle(.secondary)
                            }
                        }
                    }
                }

                Section(String(localized: "mode-guest")) {
                    if coordinator.discoveredPeers.isEmpty {
                        Label(String(localized: "doctor-no-peers"), systemImage: "wifi")
                            .foregroundStyle(.secondary)
                    } else {
                        ForEach(coordinator.discoveredPeers) { peer in
                            HStack {
                                Image(systemName: "laptopcomputer")
                                Text(peer.name)
                                Spacer()
                                Text(String(localized: "device-online")).font(.caption).foregroundStyle(.green)
                            }
                        }
                    }
                }

                Section(String(localized: "doctor-title")) {
                    Button {
                        if let url = URL(string: UIApplication.openSettingsURLString) {
                            UIApplication.shared.open(url)
                        }
                    } label: {
                        Label(String(localized: "doctor-action-open-permission"), systemImage: "stethoscope")
                    }
                }
            }
            .navigationTitle(String(localized: "app-name"))
        }
    }
}
