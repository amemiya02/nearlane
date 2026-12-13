import SwiftUI
import Network
import Photos
import PhotosUI
import UniformTypeIdentifiers
import Intents
import ActivityKit
import BackgroundTasks
import UIKit

private var isZhHans: Bool {
    Locale.preferredLanguages.first?.lowercased().hasPrefix("zh") == true
}

private func tr(_ en: String, _ zh: String) -> String {
    isZhHans ? zh : en
}

private func formatBinaryBytes(_ bytes: UInt64) -> String {
    let f = Double(bytes)
    if f >= 1024 * 1024 * 1024 { return String(format: "%.2f GiB", f / (1024 * 1024 * 1024)) }
    if f >= 1024 * 1024 { return String(format: "%.2f MiB", f / (1024 * 1024)) }
    if f >= 1024 { return String(format: "%.1f KiB", f / 1024) }
    return "\(bytes) B"
}

// MARK: - Rust FFI DTOs & Thread-Safe C ABI Bridge

struct MobilePeerDTO: Decodable, Identifiable, Sendable {
    var id: String { instance_id }
    let instance_id: String
    let device_name: String?
    let is_fleet_hint: Bool
    let known_spki_hash: String?
    let addresses: [String]

    var preferredAddress: String? {
        addresses.first(where: { !$0.lowercased().hasPrefix("[fe80:") }) ?? addresses.first
    }
}

struct MobileGuestOfferDTO: Decodable, Identifiable, Sendable {
    var id: String { offer_id }
    let offer_id: String
    let peer_name: String
    let sas_code: String
    let total_entries: UInt64
    let total_bytes: UInt64
    let top_level_names: [String]
    let has_executable: Bool
}

struct MobileReceivedTextDTO: Decodable, Identifiable, Sendable {
    var id: String { transfer_id_hex }
    let transfer_id_hex: String
    let peer_name: String
    let kind: String
    let text: String
    let timestamp_ms: Int64
}

struct MobileActiveTransferDTO: Decodable, Identifiable, Sendable {
    var id: String { transfer_id_hex }
    let transfer_id_hex: String
    let direction: String
    let peer_name: String
    let item_names: [String]
    let status: String
    let bytes_transferred: UInt64
    let total_bytes: UInt64
    let entries_completed: UInt64
    let total_entries: UInt64
    let speed_bytes_per_sec: UInt64
    let error_message: String?

    var isActive: Bool {
        status == "connecting" || status == "waiting_approval" || status == "transferring" || status == "committing"
    }
}

struct MobileInterfaceDTO: Decodable, Sendable {
    let name: String
    let ip: String
    let is_link_local_v6: Bool?
}

struct MobileStatusDTO: Decodable, Sendable {
    let running: Bool?
    let version: String?
    let device_name: String?
    let device_id: String?
    let spki_hash: String?
    let listen_port: UInt16?
    let visibility: String?
    let receive_dir: String?
    let fleet_count: Int?
    let peers: [MobilePeerDTO]?
    let pending_guest_offers: [MobileGuestOfferDTO]?
    let recent_texts: [MobileReceivedTextDTO]?
    let transfers: [MobileActiveTransferDTO]?
    let interfaces: [MobileInterfaceDTO]?
}

struct MobileActionResultDTO: Decodable, Sendable {
    let ok: Bool
    let error: String?
    let committed: UInt64?
    let bytes_sent: UInt64?
    let device_name: String?
}

/// Thread-safe Swift 6 wrapper around the embedded Rust `nearlane-ffi` QUIC mTLS 1.3 engine.
final class NearlaneMobileFfi: @unchecked Sendable {
    private let lock = NSLock()
    private var handle: OpaquePointer?

    var isRunning: Bool {
        lock.withLock { handle != nil }
    }

    func start(dataDir: String, receiveDir: String, deviceName: String) -> Bool {
        lock.withLock {
            if handle != nil { return true }
            let ptr: OpaquePointer? = dataDir.withCString { dPtr in
                receiveDir.withCString { rPtr in
                    deviceName.withCString { nPtr in
                        nearlane_mobile_start_with_dirs(dPtr, rPtr, nPtr, true)
                    }
                }
            }
            handle = ptr
            return ptr != nil
        }
    }

    func stop() {
        let old: OpaquePointer? = lock.withLock {
            let cur = handle
            handle = nil
            return cur
        }
        if let old {
            nearlane_mobile_stop(old)
        }
    }

    func status() -> MobileStatusDTO? {
        let cur = lock.withLock { handle }
        guard let cur, let rawPtr = nearlane_mobile_status_json(cur) else { return nil }
        defer { nearlane_mobile_free_string(rawPtr) }
        let json = String(cString: rawPtr)
        return try? JSONDecoder().decode(MobileStatusDTO.self, from: Data(json.utf8))
    }

    func setVisibility(_ mode: String) -> Bool {
        let cur = lock.withLock { handle }
        guard let cur else { return false }
        return mode.withCString { nearlane_mobile_set_visibility(cur, $0) }
    }

    func respondGuest(offerId: String, accept: Bool, block: Bool) -> Bool {
        let cur = lock.withLock { handle }
        guard let cur else { return false }
        return offerId.withCString { nearlane_mobile_guest_respond(cur, $0, accept, block) }
    }

    func pairOpen() -> String? {
        let cur = lock.withLock { handle }
        guard let cur, let ptr = nearlane_mobile_pair_open(cur) else { return nil }
        defer { nearlane_mobile_free_string(ptr) }
        return String(cString: ptr)
    }

    func pairJoin(qrUri: String, overrideAddr: String? = nil) -> MobileActionResultDTO {
        let cur = lock.withLock { handle }
        guard let cur else {
            return MobileActionResultDTO(ok: false, error: "Engine not running", committed: nil, bytes_sent: nil, device_name: nil)
        }
        let rawPtr: UnsafeMutablePointer<CChar>? = qrUri.withCString { uPtr in
            if let ov = overrideAddr, !ov.isEmpty {
                return ov.withCString { oPtr in nearlane_mobile_pair_join(cur, uPtr, oPtr) }
            }
            return nearlane_mobile_pair_join(cur, uPtr, nil)
        }
        guard let rawPtr else {
            return MobileActionResultDTO(ok: false, error: "Null response", committed: nil, bytes_sent: nil, device_name: nil)
        }
        defer { nearlane_mobile_free_string(rawPtr) }
        let json = String(cString: rawPtr)
        return (try? JSONDecoder().decode(MobileActionResultDTO.self, from: Data(json.utf8)))
            ?? MobileActionResultDTO(ok: false, error: json, committed: nil, bytes_sent: nil, device_name: nil)
    }

    func sendFiles(targetAddr: String, fleetSpki: String?, paths: [String]) -> MobileActionResultDTO {
        let cur = lock.withLock { handle }
        guard let cur,
              let jsonData = try? JSONEncoder().encode(paths),
              let pathsJson = String(data: jsonData, encoding: .utf8)
        else {
            return MobileActionResultDTO(ok: false, error: "Engine not running", committed: nil, bytes_sent: nil, device_name: nil)
        }
        let rawPtr: UnsafeMutablePointer<CChar>? = targetAddr.withCString { aPtr in
            pathsJson.withCString { pPtr in
                if let spki = fleetSpki, !spki.isEmpty {
                    return spki.withCString { sPtr in nearlane_mobile_send_files(cur, aPtr, sPtr, pPtr) }
                }
                return nearlane_mobile_send_files(cur, aPtr, nil, pPtr)
            }
        }
        guard let rawPtr else {
            return MobileActionResultDTO(ok: false, error: "Null response", committed: nil, bytes_sent: nil, device_name: nil)
        }
        defer { nearlane_mobile_free_string(rawPtr) }
        let json = String(cString: rawPtr)
        return (try? JSONDecoder().decode(MobileActionResultDTO.self, from: Data(json.utf8)))
            ?? MobileActionResultDTO(ok: false, error: json, committed: nil, bytes_sent: nil, device_name: nil)
    }

    func sendText(targetAddr: String, fleetSpki: String?, text: String, isClipboard: Bool) -> MobileActionResultDTO {
        let cur = lock.withLock { handle }
        guard let cur else {
            return MobileActionResultDTO(ok: false, error: "Engine not running", committed: nil, bytes_sent: nil, device_name: nil)
        }
        let rawPtr: UnsafeMutablePointer<CChar>? = targetAddr.withCString { aPtr in
            text.withCString { tPtr in
                if let spki = fleetSpki, !spki.isEmpty {
                    return spki.withCString { sPtr in nearlane_mobile_send_text(cur, aPtr, sPtr, tPtr, isClipboard) }
                }
                return nearlane_mobile_send_text(cur, aPtr, nil, tPtr, isClipboard)
            }
        }
        guard let rawPtr else {
            return MobileActionResultDTO(ok: false, error: "Null response", committed: nil, bytes_sent: nil, device_name: nil)
        }
        defer { nearlane_mobile_free_string(rawPtr) }
        let json = String(cString: rawPtr)
        return (try? JSONDecoder().decode(MobileActionResultDTO.self, from: Data(json.utf8)))
            ?? MobileActionResultDTO(ok: false, error: json, committed: nil, bytes_sent: nil, device_name: nil)
    }

    func dismissText(_ transferIdHex: String) {
        let cur = lock.withLock { handle }
        guard let cur else { return }
        transferIdHex.withCString { nearlane_mobile_dismiss_text(cur, $0) }
    }

    func dismissTransfer(_ transferIdHex: String) {
        let cur = lock.withLock { handle }
        guard let cur else { return }
        transferIdHex.withCString { nearlane_mobile_dismiss_transfer(cur, $0) }
    }
}

// MARK: - Media Transferable & Staged Queue Types

/// Streams picked photos and videos directly to a temporary file URL (no full-RAM buffering).
struct PickedMediaTransferable: Transferable, Sendable {
    let fileURL: URL
    let isVideo: Bool

    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(importedContentType: .movie) { received in
            let ext = received.file.pathExtension.isEmpty ? "mov" : received.file.pathExtension
            let dest = NearlaneAppGroup.containerURL()
                .appendingPathComponent("Staging", isDirectory: true)
                .appendingPathComponent("media-\(UUID().uuidString.prefix(8)).\(ext)")
            try FileManager.default.createDirectory(at: dest.deletingLastPathComponent(), withIntermediateDirectories: true)
            if FileManager.default.fileExists(atPath: dest.path) {
                try FileManager.default.removeItem(at: dest)
            }
            try FileManager.default.copyItem(at: received.file, to: dest)
            return Self(fileURL: dest, isVideo: true)
        }
        FileRepresentation(importedContentType: .image) { received in
            let ext = received.file.pathExtension.isEmpty ? "jpg" : received.file.pathExtension
            let dest = NearlaneAppGroup.containerURL()
                .appendingPathComponent("Staging", isDirectory: true)
                .appendingPathComponent("media-\(UUID().uuidString.prefix(8)).\(ext)")
            try FileManager.default.createDirectory(at: dest.deletingLastPathComponent(), withIntermediateDirectories: true)
            if FileManager.default.fileExists(atPath: dest.path) {
                try FileManager.default.removeItem(at: dest)
            }
            try FileManager.default.copyItem(at: received.file, to: dest)
            return Self(fileURL: dest, isVideo: false)
        }
    }
}

enum iOSStagedKind: Sendable, Equatable {
    case file(URL, bytes: UInt64)
    case folder(URL, fileCount: Int, bytes: UInt64)
    case media(URL, isVideo: Bool, bytes: UInt64)
    case text(String, isClipboard: Bool)
}

struct iOSStagedSendItem: Identifiable, Sendable, Equatable {
    let id = UUID()
    let displayName: String
    let kind: iOSStagedKind

    var iconName: String {
        switch kind {
        case .file: return "doc.fill"
        case .folder: return "folder.fill"
        case .media(_, let isVideo, _): return isVideo ? "video.fill" : "photo.fill"
        case .text(_, let isClip): return isClip ? "clipboard.fill" : "text.alignleft"
        }
    }

    var badge: String {
        switch kind {
        case .file(_, let bytes): return "\(tr("File", "文件")) · \(formatBinaryBytes(bytes))"
        case .folder(_, let count, let bytes): return "\(tr("Folder", "文件夹")) · \(count) \(tr("files", "项")) · \(formatBinaryBytes(bytes))"
        case .media(_, let isVideo, let bytes):
            let tag = isVideo ? tr("Video", "视频") : tr("Photo", "照片")
            return "\(tag) · \(formatBinaryBytes(bytes))"
        case .text(_, let isClip):
            return isClip ? tr("Clipboard", "剪贴板") : tr("Text", "文本")
        }
    }

    var byteSize: UInt64 {
        switch kind {
        case .file(_, let b): return b
        case .folder(_, _, let b): return b
        case .media(_, _, let b): return b
        case .text(let s, _): return UInt64(s.utf8.count)
        }
    }

    var stagedURL: URL? {
        switch kind {
        case .file(let u, _), .folder(let u, _, _), .media(let u, _, _): return u
        case .text: return nil
        }
    }
}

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

// MARK: - Live Mobile Engine Coordinator

@MainActor
final class NearlaneMobileCoordinator: ObservableObject {
    @Published var isListeningForeground = false
    @Published var listenPort: UInt16 = 53318
    @Published var localLanAddress: String = ""
    @Published var deviceName: String = UIDevice.current.name
    @Published var visibilityMode: String = "Everyone"
    @Published var fleetCount: Int = 1
    @Published var discoveredPeers: [MobilePeerDTO] = []
    @Published var guestOffers: [MobileGuestOfferDTO] = []
    @Published var receivedTexts: [MobileReceivedTextDTO] = []
    @Published var activeTransfers: [MobileActiveTransferDTO] = []
    @Published var fleetMembers: [FleetPeerSnapshot] = []
    @Published var pendingHandoffs: [ShareOutboxHandoff] = []
    @Published var stagedItems: [iOSStagedSendItem] = []
    @Published var manualTargetAddr: String = ""
    @Published var pairingUri: String = ""
    @Published var pairJoinInput: String = ""
    @Published var statusBanner: String = ""
    @Published var isImportingMedia: Bool = false
    @Published var isSending: Bool = false
    @Published var isCheckingUpdate: Bool = false
    @Published var updateMessage: String?
    @Published var updateReleaseURL: URL = URL(string: "https://github.com/amemiya02/nearlane/releases/latest")!

    private let ffi = NearlaneMobileFfi()
    private var browser: NWBrowser?
    private var pollTask: Task<Void, Never>?
    private var activeActivity: Activity<NearlaneTransferAttributes>?

    var currentVersion: String {
        (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String) ?? "0.1.1"
    }

    var receiveDirectoryURL: URL {
        let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        return docs.appendingPathComponent("Nearlane", isDirectory: true)
    }

    /// §4.2: iOS starts the embedded Rust QUIC mTLS 1.3 engine in foreground (D8) and saves
    /// received files into `Documents/Nearlane` (visible directly in Apple Files app).
    func startForegroundListening() {
        let fm = FileManager.default
        let appSupport = fm.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? fm.temporaryDirectory
        let dataDir = appSupport.appendingPathComponent("Nearlane", isDirectory: true)
        let recvDir = receiveDirectoryURL
        try? fm.createDirectory(at: dataDir, withIntermediateDirectories: true)
        try? fm.createDirectory(at: recvDir, withIntermediateDirectories: true)

        let devName = UIDevice.current.name
        let ffi = self.ffi

        if !ffi.isRunning {
            Task.detached {
                let started = ffi.start(dataDir: dataDir.path, receiveDir: recvDir.path, deviceName: devName)
                await MainActor.run {
                    self.isListeningForeground = started
                    if !started {
                        self.statusBanner = tr("Failed to start local QUIC engine.", "本地 QUIC 引擎启动失败。")
                    } else {
                        self.refreshFromEngine()
                    }
                }
            }
        } else {
            isListeningForeground = true
            refreshFromEngine()
        }

        // Trigger iOS Local Network permission prompt cleanly via NWBrowser
        if browser == nil {
            let params = NWParameters()
            params.includePeerToPeer = false
            let b = NWBrowser(for: .bonjour(type: "_nearlane._udp", domain: nil), using: params)
            b.start(queue: .main)
            self.browser = b
        }

        if pollTask == nil {
            pollTask = Task { [weak self] in
                while !Task.isCancelled {
                    let fast = self?.activeTransfers.contains(where: \.isActive) == true || self?.isSending == true
                    try? await Task.sleep(for: fast ? .milliseconds(500) : .seconds(2))
                    guard let self else { break }
                    self.refreshFromEngine()
                }
            }
        }

        publishReadOnlyFleetSnapshot()
    }

    func refreshFromEngine() {
        let ffi = self.ffi
        Task.detached {
            guard let st = ffi.status() else { return }
            let port = st.listen_port ?? 53318
            let ip = st.interfaces?
                .first(where: { $0.ip.contains(".") && !$0.ip.hasPrefix("127.") })?
                .ip ?? ""
            await MainActor.run {
                self.isListeningForeground = st.running ?? true
                self.listenPort = port
                self.deviceName = st.device_name ?? UIDevice.current.name
                self.visibilityMode = st.visibility ?? "Everyone"
                self.fleetCount = st.fleet_count ?? 1
                self.discoveredPeers = st.peers ?? []
                self.guestOffers = st.pending_guest_offers ?? []
                self.receivedTexts = st.recent_texts ?? []
                self.activeTransfers = st.transfers ?? []
                if !ip.isEmpty {
                    self.localLanAddress = "\(ip):\(port)"
                }
            }
        }
    }

    func setVisibility(_ mode: String) {
        visibilityMode = mode
        let ffi = self.ffi
        Task.detached {
            _ = ffi.setVisibility(mode)
            await MainActor.run { self.refreshFromEngine() }
        }
    }

    func respondGuestOffer(offerId: String, accept: Bool, block: Bool = false) {
        let ffi = self.ffi
        Task.detached {
            _ = ffi.respondGuest(offerId: offerId, accept: accept, block: block)
            await MainActor.run {
                self.statusBanner = accept
                    ? tr("Accepted incoming transfer — saving to Files/Nearlane.", "已接受传入传输，文件将保存至「文件」App 的 Nearlane 目录。")
                    : tr("Declined incoming transfer.", "已拒绝该传入传输。")
                self.refreshFromEngine()
            }
        }
    }

    func openPairingWindow() {
        let ffi = self.ffi
        Task.detached {
            let uri = ffi.pairOpen() ?? ""
            await MainActor.run {
                self.pairingUri = uri
                if !uri.isEmpty {
                    self.statusBanner = tr("Pairing window open (120s).", "配对窗口已开启（120 秒有效）。")
                }
            }
        }
    }

    func joinPairingUri() {
        let uri = pairJoinInput.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !uri.isEmpty else { return }
        let ffi = self.ffi
        isSending = true
        Task.detached {
            let res = ffi.pairJoin(qrUri: uri)
            await MainActor.run {
                self.isSending = false
                if res.ok {
                    self.pairJoinInput = ""
                    self.statusBanner = tr("Paired with \(res.device_name ?? "device").", "已与「\(res.device_name ?? "设备")」配对成功。")
                } else {
                    self.statusBanner = tr("Pairing failed: \(res.error ?? "unknown")", "配对失败：\(res.error ?? "未知错误")")
                }
                self.refreshFromEngine()
            }
        }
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

    // MARK: - 5-Category Staging (Files / Folder / Media / Text / Clipboard)

    private func stagingDirectory() -> URL {
        let dir = NearlaneAppGroup.containerURL().appendingPathComponent("Staging", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    func stageImportedFiles(_ urls: [URL]) {
        let fm = FileManager.default
        let stagingRoot = stagingDirectory()
        var added = 0
        for url in urls {
            let scoped = url.startAccessingSecurityScopedResource()
            defer { if scoped { url.stopAccessingSecurityScopedResource() } }

            let name = url.lastPathComponent.isEmpty ? "file-\(UUID().uuidString.prefix(6))" : url.lastPathComponent
            let destDir = stagingRoot.appendingPathComponent(UUID().uuidString, isDirectory: true)
            try? fm.createDirectory(at: destDir, withIntermediateDirectories: true)
            let dest = destDir.appendingPathComponent(name)
            do {
                try fm.copyItem(at: url, to: dest)
                let size = (try? fm.attributesOfItem(atPath: dest.path)[.size] as? NSNumber)?.uint64Value ?? 0
                stagedItems.append(iOSStagedSendItem(displayName: name, kind: .file(dest, bytes: size)))
                added += 1
            } catch {
                statusBanner = tr("Failed to import \(name): \(error.localizedDescription)", "导入「\(name)」失败：\(error.localizedDescription)")
            }
        }
        if added > 0 {
            statusBanner = tr("Staged \(added) file(s). Tap a device to send.", "已添加 \(added) 个文件到待发送队列，请点选设备发送。")
        }
    }

    func stageImportedFolder(_ url: URL) {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }

        let fm = FileManager.default
        let folderName = url.lastPathComponent.isEmpty ? "folder" : url.lastPathComponent
        let destParent = stagingDirectory().appendingPathComponent(UUID().uuidString, isDirectory: true)
        let destFolder = destParent.appendingPathComponent(folderName, isDirectory: true)
        do {
            try fm.createDirectory(at: destParent, withIntermediateDirectories: true)
            try fm.copyItem(at: url, to: destFolder)
            var fileCount = 0
            var totalBytes: UInt64 = 0
            if let enumerator = fm.enumerator(at: destFolder, includingPropertiesForKeys: [.isRegularFileKey, .fileSizeKey]) {
                for case let itemURL as URL in enumerator {
                    let values = try? itemURL.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey])
                    if values?.isRegularFile == true {
                        fileCount += 1
                        totalBytes += UInt64(values?.fileSize ?? 0)
                    }
                }
            }
            stagedItems.append(iOSStagedSendItem(displayName: folderName, kind: .folder(destFolder, fileCount: fileCount, bytes: totalBytes)))
            statusBanner = tr("Staged folder \(folderName) (\(fileCount) files).", "已添加文件夹「\(folderName)」（\(fileCount) 个文件）。")
        } catch {
            statusBanner = tr("Failed to import folder: \(error.localizedDescription)", "导入文件夹失败：\(error.localizedDescription)")
        }
    }

    func stagePhotoPickerItems(_ items: [PhotosPickerItem]) {
        guard !items.isEmpty else { return }
        isImportingMedia = true
        statusBanner = tr("Preparing \(items.count) media item(s)…", "正在读取 \(items.count) 项照片/视频…")

        Task {
            var added = 0
            for item in items {
                do {
                    if let transferred = try await item.loadTransferable(type: PickedMediaTransferable.self) {
                        let size = (try? FileManager.default.attributesOfItem(atPath: transferred.fileURL.path)[.size] as? NSNumber)?.uint64Value ?? 0
                        let name = transferred.fileURL.lastPathComponent
                        self.stagedItems.append(
                            iOSStagedSendItem(
                                displayName: name,
                                kind: .media(transferred.fileURL, isVideo: transferred.isVideo, bytes: size)
                            )
                        )
                        added += 1
                    }
                } catch {
                    self.statusBanner = tr("Media import failed: \(error.localizedDescription)", "读取媒体失败：\(error.localizedDescription)")
                }
            }
            self.isImportingMedia = false
            if added > 0 {
                self.statusBanner = tr("Staged \(added) photo/video item(s).", "已添加 \(added) 项照片/视频到待发送队列。")
            }
        }
    }

    func stageText(_ text: String, isClipboard: Bool) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        let singleLine = trimmed.replacingOccurrences(of: "\n", with: " ")
        let preview = singleLine.count > 42 ? String(singleLine.prefix(42)) + "…" : singleLine
        stagedItems.append(iOSStagedSendItem(displayName: preview, kind: .text(trimmed, isClipboard: isClipboard)))
        statusBanner = isClipboard
            ? tr("Staged clipboard text.", "已读取剪贴板文本并加入待发送队列。")
            : tr("Staged text snippet.", "已添加文本到待发送队列。")
    }

    func stageFromClipboard() {
        let pb = UIPasteboard.general
        if pb.hasImages, let image = pb.image, let png = image.pngData() {
            let fileName = "clipboard-\(Int(Date().timeIntervalSince1970)).png"
            let dest = stagingDirectory().appendingPathComponent(fileName)
            do {
                try png.write(to: dest, options: .atomic)
                stagedItems.append(
                    iOSStagedSendItem(
                        displayName: fileName,
                        kind: .media(dest, isVideo: false, bytes: UInt64(png.count))
                    )
                )
                statusBanner = tr("Staged clipboard image.", "已读取剪贴板图片并加入待发送队列。")
                return
            } catch {
                statusBanner = error.localizedDescription
                return
            }
        }
        if pb.hasURLs, let url = pb.url {
            stageText(url.absoluteString, isClipboard: true)
            return
        }
        if let str = pb.string?.trimmingCharacters(in: .whitespacesAndNewlines), !str.isEmpty {
            stageText(str, isClipboard: true)
            return
        }
        statusBanner = tr("Clipboard is empty.", "当前剪贴板为空（支持文本、链接或图片）。")
    }

    func removeStagedItem(_ item: iOSStagedSendItem) {
        if let url = item.stagedURL {
            try? FileManager.default.removeItem(at: url)
        }
        stagedItems.removeAll { $0.id == item.id }
    }

    func clearStagedItems() {
        for item in stagedItems {
            if let url = item.stagedURL {
                try? FileManager.default.removeItem(at: url)
            }
        }
        stagedItems.removeAll()
    }

    /// Send all staged items (files, folders, photos/videos, text, clipboard) over real QUIC mTLS 1.3.
    func sendStagedItems(to targetAddr: String, displayName: String, fleetSpkiHex: String? = nil) {
        let trimmed = targetAddr.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !stagedItems.isEmpty else {
            statusBanner = tr("Select content and a target device first.", "请先选择要发送的内容和目标设备。")
            return
        }
        let snapshot = stagedItems
        let totalBytes = snapshot.reduce(UInt64(0)) { $0 + $1.byteSize }
        let transferId = UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
        startTransferLiveActivity(transferId: transferId, peerName: displayName, totalBytes: totalBytes, totalItems: snapshot.count)

        var filePaths: [String] = []
        var stagedURLs: [URL] = []
        var textItems: [(String, Bool)] = []
        for item in snapshot {
            switch item.kind {
            case .file(let u, _), .folder(let u, _, _), .media(let u, _, _):
                filePaths.append(u.path)
                stagedURLs.append(u)
            case .text(let body, let isClip):
                textItems.append((body, isClip))
            }
        }

        let ffi = self.ffi
        isSending = true
        statusBanner = tr("Sending \(snapshot.count) item(s) to \(displayName)…", "正在向「\(displayName)」发送 \(snapshot.count) 项…")

        Task.detached {
            var totalCommitted: UInt64 = 0
            var bytesSent: UInt64 = 0
            var firstError: String?

            if !filePaths.isEmpty {
                let res = ffi.sendFiles(targetAddr: trimmed, fleetSpki: fleetSpkiHex, paths: filePaths)
                if res.ok {
                    totalCommitted += res.committed ?? UInt64(filePaths.count)
                    bytesSent += res.bytes_sent ?? 0
                } else {
                    firstError = res.error ?? "Transfer failed"
                }
            }

            if firstError == nil {
                for (body, isClip) in textItems {
                    let res = ffi.sendText(targetAddr: trimmed, fleetSpki: fleetSpkiHex, text: body, isClipboard: isClip)
                    if res.ok {
                        totalCommitted += 1
                        bytesSent += res.bytes_sent ?? UInt64(body.utf8.count)
                    } else {
                        firstError = res.error ?? "Text transfer failed"
                        break
                    }
                }
            }

            await MainActor.run {
                self.isSending = false
                if let err = firstError {
                    self.statusBanner = tr("Send failed: \(err)", "发送失败：\(err)")
                } else {
                    for u in stagedURLs {
                        try? FileManager.default.removeItem(at: u)
                    }
                    let sentIds = Set(snapshot.map(\.id))
                    self.stagedItems.removeAll { sentIds.contains($0.id) }
                    self.statusBanner = tr(
                        "Sent \(totalCommitted) item(s) (\(formatBinaryBytes(bytesSent))) to \(displayName).",
                        "发送完成：\(totalCommitted) 项（\(formatBinaryBytes(bytesSent))）→ \(displayName)。"
                    )
                }
                self.refreshFromEngine()
            }
        }
    }

    func dismissReceivedText(_ id: String) {
        receivedTexts.removeAll { $0.transfer_id_hex == id }
        let ffi = self.ffi
        Task.detached {
            ffi.dismissText(id)
            await MainActor.run { self.refreshFromEngine() }
        }
    }

    func dismissTransfer(_ id: String) {
        activeTransfers.removeAll { $0.transfer_id_hex == id && !$0.isActive }
        let ffi = self.ffi
        Task.detached {
            ffi.dismissTransfer(id)
            await MainActor.run { self.refreshFromEngine() }
        }
    }

    func copyText(_ text: String, label: String? = nil) {
        UIPasteboard.general.string = text
        if let label {
            statusBanner = tr("Copied \(label): \(text)", "已复制\(label)：\(text)")
        } else {
            statusBanner = tr("Copied to clipboard.", "已复制到系统剪贴板。")
        }
    }

    /// Manual user-triggered GitHub Releases check (zero automatic background calls).
    func checkForUpdatesManual() {
        guard !isCheckingUpdate else { return }
        isCheckingUpdate = true
        updateMessage = tr("Checking GitHub Releases…", "正在检查 GitHub 最新版本…")
        let current = currentVersion

        Task {
            do {
                guard let url = URL(string: "https://api.github.com/repos/amemiya02/nearlane/releases/latest") else {
                    throw URLError(.badURL)
                }
                var req = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 10)
                req.setValue("application/vnd.github+json", forHTTPHeaderField: "Accept")
                req.setValue("Nearlane-iOS/\(current)", forHTTPHeaderField: "User-Agent")
                let (data, resp) = try await URLSession.shared.data(for: req)
                if let http = resp as? HTTPURLResponse, !(200...299).contains(http.statusCode) {
                    throw NSError(domain: "app.nearlane.updater", code: http.statusCode, userInfo: [NSLocalizedDescriptionKey: "HTTP \(http.statusCode)"])
                }
                struct GHRelease: Decodable { let tag_name: String; let html_url: String }
                let rel = try JSONDecoder().decode(GHRelease.self, from: data)
                let latest = rel.tag_name.hasPrefix("v") ? String(rel.tag_name.dropFirst()) : rel.tag_name
                if let html = URL(string: rel.html_url) {
                    self.updateReleaseURL = html
                }
                self.isCheckingUpdate = false
                if Self.compareSemver(latest, current) > 0 {
                    self.updateMessage = tr("New version v\(latest) available (current v\(current)).", "发现新版本 v\(latest)（当前 v\(current)）。")
                } else {
                    self.updateMessage = tr("Up to date (v\(current)).", "当前已是最新版本（v\(current)）。")
                }
            } catch {
                self.isCheckingUpdate = false
                self.updateMessage = tr("Check failed: \(error.localizedDescription)", "检查更新失败：\(error.localizedDescription)")
            }
        }
    }

    private static func compareSemver(_ a: String, _ b: String) -> Int {
        func parts(_ s: String) -> [Int] {
            let clean = s.hasPrefix("v") ? String(s.dropFirst()) : s
            return clean.split(separator: ".").map { Int($0.prefix(while: \.isNumber)) ?? 0 }
        }
        let pa = parts(a), pb = parts(b)
        for i in 0..<max(pa.count, pb.count) {
            let va = i < pa.count ? pa[i] : 0
            let vb = i < pb.count ? pb[i] : 0
            if va != vb { return va < vb ? -1 : 1 }
        }
        return 0
    }

    /// §4.2 & D13 (iOS 26+): Register `BGContinuedProcessingTask` when leaving foreground during active transfer.
    func scheduleContinuedProcessingIfNeeded() {
        guard !pendingHandoffs.isEmpty || activeTransfers.contains(where: \.isActive) else { return }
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
        opts.isNetworkAccessAllowed = false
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

private extension Color {
    static let nearlaneVermilion = Color(red: 217.0 / 255.0, green: 59.0 / 255.0, blue: 24.0 / 255.0)
    static let nearlaneVermilionLight = Color(red: 240.0 / 255.0, green: 84.0 / 255.0, blue: 50.0 / 255.0)
}

/// Canonical Near Dock vector mark (17-anchor C1-tangent bridge, normalized to 256×256).
struct NearDockMark: Shape {
    func path(in rect: CGRect) -> Path {
        let s = min(rect.width, rect.height) / 256.0
        let ox = rect.minX + (rect.width - 256.0 * s) / 2.0
        let oy = rect.minY + (rect.height - 256.0 * s) / 2.0
        func pt(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
            CGPoint(x: ox + x * s, y: oy + y * s)
        }
        var p = Path()
        p.move(to: pt(46, 124))
        p.addLine(to: pt(98, 124))
        p.addArc(center: pt(98, 98), radius: 26 * s, startAngle: .degrees(90), endAngle: .degrees(0), clockwise: true)
        p.addLine(to: pt(124, 46))
        p.addArc(center: pt(144, 46), radius: 20 * s, startAngle: .degrees(180), endAngle: .degrees(270), clockwise: false)
        p.addLine(to: pt(210, 26))
        p.addArc(center: pt(210, 46), radius: 20 * s, startAngle: .degrees(270), endAngle: .degrees(0), clockwise: false)
        p.addLine(to: pt(230, 112))
        p.addArc(center: pt(210, 112), radius: 20 * s, startAngle: .degrees(0), endAngle: .degrees(90), clockwise: false)
        p.addLine(to: pt(158, 132))
        p.addArc(center: pt(158, 158), radius: 26 * s, startAngle: .degrees(270), endAngle: .degrees(180), clockwise: true)
        p.addLine(to: pt(132, 210))
        p.addArc(center: pt(112, 210), radius: 20 * s, startAngle: .degrees(0), endAngle: .degrees(90), clockwise: false)
        p.addLine(to: pt(46, 230))
        p.addArc(center: pt(46, 210), radius: 20 * s, startAngle: .degrees(90), endAngle: .degrees(180), clockwise: false)
        p.addLine(to: pt(26, 144))
        p.addArc(center: pt(46, 144), radius: 20 * s, startAngle: .degrees(180), endAngle: .degrees(270), clockwise: false)
        p.closeSubpath()
        return p
    }
}

struct iOSSendCategoryTile: View {
    let icon: String
    let title: String

    var body: some View {
        VStack(spacing: 6) {
            Image(systemName: icon)
                .font(.system(size: 20, weight: .semibold))
                .foregroundStyle(Color.nearlaneVermilionLight)
            Text(title)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(.primary)
                .lineLimit(1)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 14)
        .background(Color(.secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(Color.nearlaneVermilionLight.opacity(0.22), lineWidth: 1)
        )
    }
}

struct NearlaneiOSRootView: View {
    @ObservedObject var coordinator: NearlaneMobileCoordinator
    @State private var showFileImporter = false
    @State private var showFolderImporter = false
    @State private var showTextSheet = false
    @State private var selectedPhotoItems: [PhotosPickerItem] = []

    var body: some View {
        NavigationStack {
            List {
                // Local Node Header
                Section {
                    HStack(spacing: 14) {
                        ZStack {
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .fill(Color.nearlaneVermilion)
                                .frame(width: 48, height: 48)
                            NearDockMark()
                                .fill(.white)
                                .frame(width: 30, height: 30)
                        }
                        VStack(alignment: .leading, spacing: 3) {
                            HStack(spacing: 6) {
                                Text(coordinator.deviceName).font(.headline)
                                Text("UDP \(String(coordinator.listenPort))")
                                    .font(.caption2.monospaced())
                                    .padding(.horizontal, 6).padding(.vertical, 2)
                                    .background(Color.nearlaneVermilionLight.opacity(0.18), in: Capsule())
                                    .foregroundStyle(Color.nearlaneVermilionLight)
                            }
                            if !coordinator.localLanAddress.isEmpty {
                                Button {
                                    coordinator.copyText(coordinator.localLanAddress, label: tr("LAN address", "本机地址"))
                                } label: {
                                    Label(coordinator.localLanAddress, systemImage: "doc.on.doc")
                                        .font(.caption.monospaced())
                                }
                                .buttonStyle(.plain)
                                .foregroundStyle(.secondary)
                            } else {
                                Text(String(localized: "device-ios-open-required"))
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }
                        Spacer()
                        Circle()
                            .fill(coordinator.isListeningForeground ? Color.green : Color.orange)
                            .frame(width: 10, height: 10)
                    }
                    .padding(.vertical, 4)

                    Picker("Visibility", selection: Binding(
                        get: { coordinator.visibilityMode },
                        set: { coordinator.setVisibility($0) }
                    )) {
                        Text(String(localized: "visibility-everyone")).tag("Everyone")
                        Text(String(localized: "visibility-fleet-only")).tag("FleetOnly")
                        Text(String(localized: "visibility-stealth")).tag("Stealth")
                    }
                    .pickerStyle(.segmented)

                    Text(tr("Received files are saved in Files → On My iPhone → Nearlane", "接收文件自动保存至「文件」App → 我的 iPhone → Nearlane"))
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }

                if !coordinator.statusBanner.isEmpty {
                    Section {
                        HStack(spacing: 8) {
                            Image(systemName: "info.circle.fill")
                                .foregroundStyle(Color.nearlaneVermilionLight)
                            Text(coordinator.statusBanner)
                                .font(.footnote)
                            Spacer()
                            Button {
                                coordinator.statusBanner = ""
                            } label: {
                                Image(systemName: "xmark")
                                    .font(.caption.bold())
                                    .foregroundStyle(.secondary)
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }

                // Live Transfer Progress & Errors
                if !coordinator.activeTransfers.isEmpty {
                    Section(tr("Transfers", "实时传输进度")) {
                        ForEach(coordinator.activeTransfers.prefix(4)) { t in
                            let isFailed = t.status == "failed"
                            let isDone = t.status == "completed"
                            let pct = t.total_bytes > 0
                                ? min(1.0, Double(t.bytes_transferred) / Double(t.total_bytes))
                                : (isDone ? 1.0 : 0.0)
                            VStack(alignment: .leading, spacing: 6) {
                                HStack {
                                    Image(systemName: t.direction == "send" ? "arrow.up.circle.fill" : "arrow.down.circle.fill")
                                        .foregroundStyle(isFailed ? .red : (isDone ? .green : Color.nearlaneVermilionLight))
                                    Text("\(t.direction == "send" ? "→" : "←") \(t.peer_name)")
                                        .font(.subheadline.weight(.semibold))
                                    Spacer()
                                    Text(t.status)
                                        .font(.caption2.monospaced())
                                        .foregroundStyle(.secondary)
                                    if !t.isActive {
                                        Button {
                                            coordinator.dismissTransfer(t.transfer_id_hex)
                                        } label: {
                                            Image(systemName: "xmark")
                                                .font(.caption)
                                                .foregroundStyle(.secondary)
                                        }
                                        .buttonStyle(.plain)
                                    }
                                }
                                if t.isActive || isDone {
                                    ProgressView(value: pct)
                                        .tint(isDone ? .green : Color.nearlaneVermilionLight)
                                    HStack {
                                        Text("\(formatBinaryBytes(t.bytes_transferred)) / \(formatBinaryBytes(t.total_bytes))")
                                            .font(.caption2.monospaced())
                                            .foregroundStyle(.secondary)
                                        Spacer()
                                        if t.speed_bytes_per_sec > 0 && t.isActive {
                                            Text("\(formatBinaryBytes(t.speed_bytes_per_sec))/s")
                                                .font(.caption2.monospaced())
                                                .foregroundStyle(Color.nearlaneVermilionLight)
                                        }
                                    }
                                }
                                if let err = t.error_message, !err.isEmpty {
                                    Text(err)
                                        .font(.caption)
                                        .foregroundStyle(.red)
                                }
                            }
                            .padding(.vertical, 2)
                        }
                    }
                }

                // Pending Incoming Guest Offers (6-digit SAS verification)
                if !coordinator.guestOffers.isEmpty {
                    Section(tr("Incoming Guest Transfers", "待确认的传入传输")) {
                        ForEach(coordinator.guestOffers) { offer in
                            VStack(alignment: .leading, spacing: 8) {
                                HStack {
                                    Text(offer.peer_name).font(.headline)
                                    Spacer()
                                    Text("SAS \(offer.sas_code)")
                                        .font(.caption.monospaced().bold())
                                        .padding(.horizontal, 8).padding(.vertical, 3)
                                        .background(Color.nearlaneVermilionLight.opacity(0.18), in: Capsule())
                                        .foregroundStyle(Color.nearlaneVermilionLight)
                                }
                                Text("\(offer.total_entries) \(tr("items", "项")) (\(formatBinaryBytes(offer.total_bytes))) · \(offer.top_level_names.joined(separator: ", "))")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                HStack(spacing: 10) {
                                    Button(String(localized: "guest-accept")) {
                                        coordinator.respondGuestOffer(offerId: offer.offer_id, accept: true)
                                    }
                                    .buttonStyle(.borderedProminent)
                                    Button(String(localized: "guest-decline")) {
                                        coordinator.respondGuestOffer(offerId: offer.offer_id, accept: false)
                                    }
                                    .buttonStyle(.bordered)
                                }
                            }
                            .padding(.vertical, 4)
                        }
                    }
                }

                // Received Text / Clipboard Inbox
                if !coordinator.receivedTexts.isEmpty {
                    Section(tr("Received Text & Clipboard", "收到的文本与剪贴板")) {
                        ForEach(coordinator.receivedTexts) { item in
                            VStack(alignment: .leading, spacing: 8) {
                                HStack {
                                    Text(item.peer_name).font(.subheadline.bold())
                                    Text(item.kind == "clipboard" ? tr("Clipboard", "剪贴板") : tr("Text", "文本"))
                                        .font(.caption2.bold())
                                        .padding(.horizontal, 6).padding(.vertical, 2)
                                        .background(Color.nearlaneVermilionLight.opacity(0.16), in: Capsule())
                                        .foregroundStyle(Color.nearlaneVermilionLight)
                                    Spacer()
                                    Button(tr("Copy", "复制")) {
                                        coordinator.copyText(item.text)
                                    }
                                    .buttonStyle(.borderedProminent)
                                    .controlSize(.mini)
                                    Button {
                                        coordinator.dismissReceivedText(item.transfer_id_hex)
                                    } label: {
                                        Image(systemName: "xmark")
                                            .foregroundStyle(.secondary)
                                    }
                                    .buttonStyle(.plain)
                                }
                                Text(item.text)
                                    .font(.system(.footnote, design: .monospaced))
                                    .textSelection(.enabled)
                            }
                            .padding(.vertical, 2)
                        }
                    }
                }

                // 5-Category Send Selector (Files · Folder · Media · Text · Clipboard)
                Section(tr("Select Content to Send", "选择要发送的内容")) {
                    VStack(spacing: 10) {
                        HStack(spacing: 10) {
                            Button {
                                showFileImporter = true
                            } label: {
                                iOSSendCategoryTile(icon: "doc.fill", title: tr("Files", "文件"))
                            }
                            .buttonStyle(.plain)

                            Button {
                                showFolderImporter = true
                            } label: {
                                iOSSendCategoryTile(icon: "folder.fill", title: tr("Folder", "文件夹"))
                            }
                            .buttonStyle(.plain)

                            PhotosPicker(
                                selection: $selectedPhotoItems,
                                maxSelectionCount: 50,
                                matching: .any(of: [.images, .videos]),
                                photoLibrary: .shared()
                            ) {
                                iOSSendCategoryTile(icon: "photo.on.rectangle.angled", title: tr("Media", "媒体"))
                            }
                            .buttonStyle(.plain)
                        }

                        HStack(spacing: 10) {
                            Button {
                                showTextSheet = true
                            } label: {
                                iOSSendCategoryTile(icon: "text.alignleft", title: tr("Text", "文本"))
                            }
                            .buttonStyle(.plain)

                            Button {
                                coordinator.stageFromClipboard()
                            } label: {
                                iOSSendCategoryTile(icon: "clipboard.fill", title: tr("Clipboard", "剪贴板"))
                            }
                            .buttonStyle(.plain)
                        }

                        if coordinator.isImportingMedia || coordinator.isSending {
                            HStack(spacing: 8) {
                                ProgressView().controlSize(.small)
                                Text(coordinator.isImportingMedia
                                     ? tr("Importing selected photos & videos…", "正在读取已选照片与视频…")
                                     : tr("Transferring over QUIC mTLS 1.3…", "正在通过 QUIC mTLS 1.3 传输…"))
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                            .padding(.top, 2)
                        }
                    }
                    .listRowInsets(EdgeInsets(top: 10, leading: 12, bottom: 10, trailing: 12))
                    .listRowBackground(Color.clear)
                }

                // Staged Selection Queue
                if !coordinator.stagedItems.isEmpty {
                    Section {
                        ForEach(coordinator.stagedItems) { item in
                            HStack(spacing: 10) {
                                Image(systemName: item.iconName)
                                    .foregroundStyle(Color.nearlaneVermilionLight)
                                    .frame(width: 22)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(item.displayName)
                                        .font(.subheadline.weight(.medium))
                                        .lineLimit(1)
                                    Text(item.badge)
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                }
                                Spacer()
                                Button {
                                    coordinator.removeStagedItem(item)
                                } label: {
                                    Image(systemName: "xmark.circle.fill")
                                        .foregroundStyle(.secondary)
                                }
                                .buttonStyle(.plain)
                            }
                        }

                        HStack(spacing: 10) {
                            TextField(
                                tr("Direct IP:Port (e.g. 192.168.40.214:53318)", "直连目标 IP:端口（如 192.168.40.214:53318）"),
                                text: $coordinator.manualTargetAddr
                            )
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                            Button(tr("Send", "发送")) {
                                let target = coordinator.manualTargetAddr.trimmingCharacters(in: .whitespacesAndNewlines)
                                if !target.isEmpty {
                                    coordinator.sendStagedItems(to: target, displayName: target)
                                }
                            }
                            .buttonStyle(.borderedProminent)
                            .disabled(coordinator.manualTargetAddr.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || coordinator.isSending)
                        }
                    } header: {
                        HStack {
                            Text(tr("Selection (\(coordinator.stagedItems.count))", "待发送队列（\(coordinator.stagedItems.count) 项）"))
                            Spacer()
                            Button(tr("Clear", "清空")) {
                                coordinator.clearStagedItems()
                            }
                            .font(.caption)
                        }
                    }
                }

                // Nearby Discovered Devices (real Rust mDNS)
                Section(tr("Nearby Devices (LAN)", "附近发现的设备（局域网）")) {
                    if coordinator.discoveredPeers.isEmpty {
                        Label(String(localized: "doctor-no-peers"), systemImage: "wifi")
                            .foregroundStyle(.secondary)
                    } else {
                        ForEach(coordinator.discoveredPeers) { peer in
                            HStack {
                                Image(systemName: peer.is_fleet_hint ? "checkmark.shield.fill" : "laptopcomputer")
                                    .foregroundStyle(Color.nearlaneVermilionLight)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(peer.device_name ?? peer.instance_id).font(.body.weight(.medium))
                                    Text(peer.preferredAddress ?? "")
                                        .font(.caption.monospaced())
                                        .foregroundStyle(.secondary)
                                }
                                Spacer()
                                if let addr = peer.preferredAddress, !coordinator.stagedItems.isEmpty {
                                    Button(tr("Send (\(coordinator.stagedItems.count))", "发送（\(coordinator.stagedItems.count)）")) {
                                        coordinator.manualTargetAddr = addr
                                        coordinator.sendStagedItems(
                                            to: addr,
                                            displayName: peer.device_name ?? addr,
                                            fleetSpkiHex: peer.known_spki_hash
                                        )
                                    }
                                    .buttonStyle(.borderedProminent)
                                    .controlSize(.small)
                                    .disabled(coordinator.isSending)
                                } else {
                                    Button(tr("Select", "选为目标")) {
                                        if let addr = peer.preferredAddress {
                                            coordinator.manualTargetAddr = addr
                                            coordinator.statusBanner = tr("Selected \(peer.device_name ?? addr)", "已选定目标：\(peer.device_name ?? addr)")
                                        }
                                    }
                                    .buttonStyle(.bordered)
                                    .controlSize(.small)
                                }
                            }
                        }
                    }
                }

                // Fleet Pairing (Open 120s + Join URI)
                Section(String(localized: "mode-fleet")) {
                    Label {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("ECDSA P-256 · TLS 1.3 mTLS · \(coordinator.fleetCount)")
                                .font(.subheadline.weight(.medium))
                            Text(String(localized: "device-key-hardware"))
                                .font(.caption).foregroundStyle(.secondary)
                        }
                    } icon: {
                        Image(systemName: "lock.shield.fill").foregroundStyle(Color.nearlaneVermilionLight)
                    }

                    HStack {
                        Button(tr("Open 120s Pairing", "生成配对链接")) {
                            coordinator.openPairingWindow()
                        }
                        .buttonStyle(.bordered)
                        if !coordinator.pairingUri.isEmpty {
                            Button(tr("Copy URI", "复制链接")) {
                                coordinator.copyText(coordinator.pairingUri, label: tr("pairing URI", "配对链接"))
                            }
                            .buttonStyle(.borderedProminent)
                        }
                    }

                    if !coordinator.pairingUri.isEmpty {
                        Text(coordinator.pairingUri)
                            .font(.caption2.monospaced())
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                    }

                    HStack {
                        TextField(tr("Paste nearlane://pair?... URI", "粘贴对方 nearlane://pair?... 链接"), text: $coordinator.pairJoinInput)
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                        Button(tr("Join", "加入")) {
                            coordinator.joinPairingUri()
                        }
                        .buttonStyle(.borderedProminent)
                        .disabled(!coordinator.pairJoinInput.trimmingCharacters(in: .whitespaces).hasPrefix("nearlane://") || coordinator.isSending)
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

                Section(tr("Updates", "版本更新")) {
                    HStack {
                        Text(tr("Current Version", "当前版本"))
                        Spacer()
                        Text("v\(coordinator.currentVersion)")
                            .font(.callout.monospaced())
                            .foregroundStyle(.secondary)
                    }
                    Button {
                        coordinator.checkForUpdatesManual()
                    } label: {
                        HStack {
                            Label(
                                coordinator.isCheckingUpdate ? tr("Checking…", "正在检查…") : String(localized: "action-check-updates"),
                                systemImage: "arrow.down.circle"
                            )
                            Spacer()
                            if coordinator.isCheckingUpdate {
                                ProgressView().controlSize(.small)
                            }
                        }
                    }
                    .disabled(coordinator.isCheckingUpdate)

                    if let msg = coordinator.updateMessage {
                        Text(msg)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }

                    Button {
                        UIApplication.shared.open(coordinator.updateReleaseURL)
                    } label: {
                        Label(tr("Open GitHub Releases", "打开 GitHub Releases"), systemImage: "safari")
                    }
                }
            }
            .navigationTitle(String(localized: "app-name"))
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        coordinator.refreshFromEngine()
                    } label: {
                        Image(systemName: "arrow.clockwise")
                    }
                }
            }
        }
        .tint(Color.nearlaneVermilionLight)
        .fileImporter(
            isPresented: $showFileImporter,
            allowedContentTypes: [.item],
            allowsMultipleSelection: true
        ) { result in
            if case .success(let urls) = result {
                coordinator.stageImportedFiles(urls)
            }
        }
        .fileImporter(
            isPresented: $showFolderImporter,
            allowedContentTypes: [.folder],
            allowsMultipleSelection: false
        ) { result in
            if case .success(let urls) = result, let folderURL = urls.first {
                coordinator.stageImportedFolder(folderURL)
            }
        }
        .onChange(of: selectedPhotoItems) { _, newItems in
            guard !newItems.isEmpty else { return }
            coordinator.stagePhotoPickerItems(newItems)
            selectedPhotoItems = []
        }
        .sheet(isPresented: $showTextSheet) {
            iOSTextComposerSheet(coordinator: coordinator, isPresented: $showTextSheet)
        }
    }
}

struct iOSTextComposerSheet: View {
    @ObservedObject var coordinator: NearlaneMobileCoordinator
    @Binding var isPresented: Bool
    @State private var draft: String = ""

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 12) {
                TextEditor(text: $draft)
                    .font(.body)
                    .padding(8)
                    .background(Color(.secondarySystemBackground), in: RoundedRectangle(cornerRadius: 12))
                    .frame(minHeight: 180)

                HStack {
                    Button {
                        if let str = UIPasteboard.general.string, !str.isEmpty {
                            draft = str
                        }
                    } label: {
                        Label(tr("Paste Clipboard", "粘贴剪贴板"), systemImage: "doc.on.clipboard")
                    }
                    .buttonStyle(.bordered)
                    Spacer()
                }
                Spacer()
            }
            .padding()
            .navigationTitle(tr("Send Text", "发送文本"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(tr("Cancel", "取消")) {
                        isPresented = false
                    }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(tr("Add", "添加到队列")) {
                        coordinator.stageText(draft, isClipboard: false)
                        isPresented = false
                    }
                    .disabled(draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
        }
        .presentationDetents([.medium, .large])
    }
}
