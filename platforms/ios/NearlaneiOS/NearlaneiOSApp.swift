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

private func formatSasCode(_ raw: String) -> String {
    let digits = raw.filter(\.isNumber)
    if digits.count == 6 {
        return "\(digits.prefix(3)) \(digits.suffix(3))"
    }
    return raw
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
    let is_pairing_request: Bool?
}

struct MobileFleetMemberDTO: Decodable, Identifiable, Sendable {
    var id: String { spki_hash }
    let spki_hash: String
    let device_name: String
    let added_at_ms: Int64?

    var shortId: String { String(spki_hash.prefix(8)) }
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
    let fleet_members: [MobileFleetMemberDTO]?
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

struct iOSReceivedFileItem: Identifiable, Sendable, Equatable {
    var id: String { url.path }
    let url: URL
    let name: String
    let bytes: UInt64
    let modifiedAt: Date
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

    func pairRequest(targetAddr: String) -> MobileActionResultDTO {
        let cur = lock.withLock { handle }
        guard let cur else {
            return MobileActionResultDTO(ok: false, error: "Engine not running", committed: nil, bytes_sent: nil, device_name: nil)
        }
        let rawPtr: UnsafeMutablePointer<CChar>? = targetAddr.withCString { nearlane_mobile_pair_request(cur, $0) }
        guard let rawPtr else {
            return MobileActionResultDTO(ok: false, error: "Null response", committed: nil, bytes_sent: nil, device_name: nil)
        }
        defer { nearlane_mobile_free_string(rawPtr) }
        let json = String(cString: rawPtr)
        return (try? JSONDecoder().decode(MobileActionResultDTO.self, from: Data(json.utf8)))
            ?? MobileActionResultDTO(ok: false, error: json, committed: nil, bytes_sent: nil, device_name: nil)
    }

    func revokeFleetMember(spkiHex: String) -> MobileActionResultDTO {
        let cur = lock.withLock { handle }
        guard let cur else {
            return MobileActionResultDTO(ok: false, error: "Engine not running", committed: nil, bytes_sent: nil, device_name: nil)
        }
        let rawPtr: UnsafeMutablePointer<CChar>? = spkiHex.withCString { nearlane_mobile_fleet_revoke(cur, $0) }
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
    @Published var pairedDevices: [MobileFleetMemberDTO] = []
    @Published var discoveredPeers: [MobilePeerDTO] = []
    @Published var guestOffers: [MobileGuestOfferDTO] = []
    @Published var receivedTexts: [MobileReceivedTextDTO] = []
    @Published var receivedFiles: [iOSReceivedFileItem] = []
    @Published var activeTransfers: [MobileActiveTransferDTO] = []
    @Published var fleetMembers: [FleetPeerSnapshot] = []
    @Published var pendingHandoffs: [ShareOutboxHandoff] = []
    @Published var stagedItems: [iOSStagedSendItem] = []
    @Published var pairingUri: String = ""
    @Published var toastMessage: String?
    @Published var isImportingMedia: Bool = false
    @Published var isSending: Bool = false
    @Published var isCheckingUpdate: Bool = false
    @Published var updateHasNewer: Bool = false
    @Published var updateMessage: String?
    @Published var updateReleaseURL: URL = URL(string: "https://github.com/amemiya02/nearlane/releases/latest")!

    private let ffi = NearlaneMobileFfi()
    private var browser: NWBrowser?
    private var pollTask: Task<Void, Never>?
    private var toastTask: Task<Void, Never>?
    private var activeActivity: Activity<NearlaneTransferAttributes>?

    var currentVersion: String {
        (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String) ?? "0.1.3"
    }

    var receiveDirectoryURL: URL {
        let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        return docs.appendingPathComponent("Nearlane", isDirectory: true)
    }

    func showToast(_ msg: String) {
        toastTask?.cancel()
        withAnimation(.easeOut(duration: 0.2)) {
            toastMessage = msg
        }
        toastTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(2.4))
            guard !Task.isCancelled else { return }
            await MainActor.run {
                withAnimation(.easeIn(duration: 0.2)) {
                    self?.toastMessage = nil
                }
            }
        }
    }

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
                        self.showToast(tr("Failed to start local QUIC engine.", "本地 QUIC 引擎启动失败"))
                    } else {
                        self.refreshFromEngine()
                    }
                }
            }
        } else {
            isListeningForeground = true
            refreshFromEngine()
        }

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
        let recvDir = self.receiveDirectoryURL
        Task.detached {
            let st = ffi.status()
            let files = Self.scanReceivedFiles(in: recvDir)
            await MainActor.run {
                self.receivedFiles = files
                guard let st else { return }
                let port = st.listen_port ?? 53318
                let ip = st.interfaces?
                    .first(where: { $0.ip.contains(".") && !$0.ip.hasPrefix("127.") })?
                    .ip ?? ""
                self.isListeningForeground = st.running ?? true
                self.listenPort = port
                self.deviceName = st.device_name ?? UIDevice.current.name
                self.visibilityMode = st.visibility ?? "Everyone"
                self.fleetCount = st.fleet_count ?? 1
                let selfSpki = (st.spki_hash ?? "").lowercased()
                self.pairedDevices = (st.fleet_members ?? []).filter { $0.spki_hash.lowercased() != selfSpki }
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

    private nonisolated static func scanReceivedFiles(in dir: URL) -> [iOSReceivedFileItem] {
        let fm = FileManager.default
        guard let enumerator = fm.enumerator(
            at: dir,
            includingPropertiesForKeys: [.isRegularFileKey, .fileSizeKey, .contentModificationDateKey],
            options: [.skipsHiddenFiles]
        ) else { return [] }
        var out: [iOSReceivedFileItem] = []
        for case let url as URL in enumerator {
            let vals = try? url.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey, .contentModificationDateKey])
            if vals?.isRegularFile == true {
                out.append(iOSReceivedFileItem(
                    url: url,
                    name: url.lastPathComponent,
                    bytes: UInt64(vals?.fileSize ?? 0),
                    modifiedAt: vals?.contentModificationDate ?? .distantPast
                ))
            }
        }
        return Array(out.sorted(by: { $0.modifiedAt > $1.modifiedAt }).prefix(12))
    }

    func setVisibility(_ mode: String) {
        visibilityMode = mode
        let ffi = self.ffi
        Task.detached {
            _ = ffi.setVisibility(mode)
            await MainActor.run { self.refreshFromEngine() }
        }
    }

    func respondGuestOffer(offerId: String, accept: Bool, isPairing: Bool = false, block: Bool = false) {
        let ffi = self.ffi
        Task.detached {
            _ = ffi.respondGuest(offerId: offerId, accept: accept, block: block)
            await MainActor.run {
                if isPairing {
                    self.showToast(
                        accept
                            ? tr("Paired as My Fleet (auto-accept enabled)", "已确认配对为自有设备（互传免弹窗）")
                            : tr("Declined pairing request", "已拒绝配对请求")
                    )
                } else {
                    self.showToast(
                        accept
                            ? tr("Accepted — saving to Files/Nearlane", "已接受，正在保存至「文件/Nearlane」")
                            : tr("Declined transfer", "已拒绝该传入传输")
                    )
                }
                self.refreshFromEngine()
            }
        }
    }

    func requestSasPairing(to targetAddr: String, displayName: String) {
        let addr = targetAddr.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !addr.isEmpty else { return }
        let ffi = self.ffi
        showToast(tr("Pairing request sent to \(displayName) — verify 6-digit SAS", "已向「\(displayName)」发起配对，请在对方确认 6 位验证码"))
        Task.detached {
            let res = ffi.pairRequest(targetAddr: addr)
            await MainActor.run {
                if res.ok {
                    self.showToast(tr("Paired with \(res.device_name ?? displayName)", "已将「\(res.device_name ?? displayName)」设为自有设备（互传免确认）"))
                } else {
                    self.showToast(tr("Pairing failed: \(res.error ?? "error")", "配对未完成：\(res.error ?? "未知错误")"))
                }
                self.refreshFromEngine()
            }
        }
    }

    func revokeFleetMember(_ member: MobileFleetMemberDTO) {
        let ffi = self.ffi
        let spki = member.spki_hash
        let name = member.device_name
        Task.detached {
            let res = ffi.revokeFleetMember(spkiHex: spki)
            await MainActor.run {
                if res.ok {
                    self.showToast(tr("Removed \(name) from My Fleet", "已移除自有设备「\(name)」"))
                } else {
                    self.showToast(tr("Remove failed: \(res.error ?? "error")", "移除失败：\(res.error ?? "未知错误")"))
                }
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
            }
        }
    }

    func joinPairingUri(_ rawUri: String) {
        let uri = rawUri.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !uri.isEmpty else { return }
        let ffi = self.ffi
        isSending = true
        Task.detached {
            let res = ffi.pairJoin(qrUri: uri)
            await MainActor.run {
                self.isSending = false
                if res.ok {
                    self.showToast(tr("Paired with \(res.device_name ?? "device")", "已配对「\(res.device_name ?? "设备")」"))
                } else {
                    self.showToast(tr("Pairing failed: \(res.error ?? "unknown")", "配对失败：\(res.error ?? "未知错误")"))
                }
                self.refreshFromEngine()
            }
        }
    }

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

    func stageImportedFiles(_ urls: [URL], directTarget: (addr: String, name: String, spki: String?)? = nil) {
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
                showToast(tr("Failed to import \(name)", "导入「\(name)」失败"))
            }
        }
        if added > 0 {
            if let target = directTarget {
                sendStagedItems(to: target.addr, displayName: target.name, fleetSpkiHex: target.spki)
            } else {
                showToast(tr("Added \(added) file(s)", "已添加 \(added) 个文件"))
            }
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
            showToast(tr("Added folder \(folderName)", "已添加文件夹「\(folderName)」"))
        } catch {
            showToast(tr("Failed to import folder", "导入文件夹失败"))
        }
    }

    func stagePhotoPickerItems(_ items: [PhotosPickerItem]) {
        guard !items.isEmpty else { return }
        isImportingMedia = true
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
                    self.showToast(tr("Media import failed", "读取媒体失败"))
                }
            }
            self.isImportingMedia = false
            if added > 0 {
                self.showToast(tr("Added \(added) media item(s)", "已添加 \(added) 项照片/视频"))
            }
        }
    }

    func stageText(_ text: String, isClipboard: Bool) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        let singleLine = trimmed.replacingOccurrences(of: "\n", with: " ")
        let preview = singleLine.count > 28 ? String(singleLine.prefix(28)) + "…" : singleLine
        stagedItems.append(iOSStagedSendItem(displayName: preview, kind: .text(trimmed, isClipboard: isClipboard)))
        showToast(isClipboard ? tr("Clipboard staged", "已读取剪贴板") : tr("Text staged", "已添加文本"))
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
                showToast(tr("Clipboard image staged", "已读取剪贴板图片"))
                return
            } catch {
                showToast(error.localizedDescription)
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
        showToast(tr("Clipboard is empty", "当前剪贴板为空"))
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

    func sendTextDirectly(to targetAddr: String, displayName: String, fleetSpkiHex: String?, text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !targetAddr.isEmpty, !trimmed.isEmpty else { return }
        let ffi = self.ffi
        isSending = true
        Task.detached {
            let res = ffi.sendText(targetAddr: targetAddr, fleetSpki: fleetSpkiHex, text: trimmed, isClipboard: false)
            await MainActor.run {
                self.isSending = false
                if res.ok {
                    self.showToast(tr("Text sent to \(displayName)", "文本已发送至 \(displayName)"))
                } else {
                    self.showToast(tr("Send failed: \(res.error ?? "error")", "发送失败：\(res.error ?? "未知错误")"))
                }
                self.refreshFromEngine()
            }
        }
    }

    func sendStagedItems(to targetAddr: String, displayName: String, fleetSpkiHex: String? = nil) {
        let trimmed = targetAddr.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !stagedItems.isEmpty else {
            showToast(tr("Select content first", "请先选择要发送的内容"))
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
                    self.showToast(tr("Send failed: \(err)", "发送失败：\(err)"))
                } else {
                    for u in stagedURLs {
                        try? FileManager.default.removeItem(at: u)
                    }
                    let sentIds = Set(snapshot.map(\.id))
                    self.stagedItems.removeAll { sentIds.contains($0.id) }
                    self.showToast(tr(
                        "Sent \(totalCommitted) item(s) (\(formatBinaryBytes(bytesSent)))",
                        "已发送 \(totalCommitted) 项 (\(formatBinaryBytes(bytesSent)))"
                    ))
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
            showToast(tr("Copied \(label)", "已复制\(label)"))
        } else {
            showToast(tr("Copied to clipboard", "已复制到剪贴板"))
        }
    }

    func checkForUpdatesManual() {
        guard !isCheckingUpdate else { return }
        isCheckingUpdate = true
        updateHasNewer = false
        updateMessage = tr("Checking GitHub Releases…", "正在检查最新版本…")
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
                let newer = Self.compareSemver(latest, current) > 0
                self.updateHasNewer = newer
                if newer {
                    self.updateMessage = tr("New version v\(latest) available", "发现新版本 v\(latest)")
                } else {
                    self.updateMessage = tr("Up to date (v\(current))", "当前已是最新版本 (v\(current))")
                }
            } catch {
                self.isCheckingUpdate = false
                self.updateMessage = tr("Check failed: \(error.localizedDescription)", "检查失败：\(error.localizedDescription)")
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

    func donateShareSuggestion(for member: FleetPeerSnapshot) {
        let handle = INPersonHandle(value: member.spki_hex, type: .unknown)
        let person = INPerson(personHandle: handle, nameComponents: nil, displayName: member.device_name, image: nil, contactIdentifier: nil, customIdentifier: member.spki_hex)
        let intent = INSendMessageIntent(recipients: [person], outgoingMessageType: .outgoingMessageText, content: nil, speakableGroupName: INSpeakableString(spokenPhrase: member.device_name), conversationIdentifier: member.spki_hex, serviceName: "Nearlane", sender: nil, attachments: nil)
        let interaction = INInteraction(intent: intent, response: nil)
        interaction.donate(completion: nil)
    }
}

// MARK: - Brand Tokens & Mark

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

// MARK: - Root 3-Tab iOS Shell

enum iOSMainTab: Hashable {
    case receive, send, settings
}

struct NearlaneiOSRootView: View {
    @ObservedObject var coordinator: NearlaneMobileCoordinator
    @State private var selectedTab: iOSMainTab = .receive

    var body: some View {
        ZStack(alignment: .top) {
            TabView(selection: $selectedTab) {
                iOSReceiveTabView(coordinator: coordinator)
                    .tabItem {
                        Label(tr("Receive", "接收"), systemImage: "arrow.down.circle.fill")
                    }
                    .badge(coordinator.receivedTexts.count + coordinator.guestOffers.count)
                    .tag(iOSMainTab.receive)

                iOSSendTabView(coordinator: coordinator)
                    .tabItem {
                        Label(tr("Send", "发送"), systemImage: "paperplane.fill")
                    }
                    .badge(coordinator.stagedItems.count)
                    .tag(iOSMainTab.send)

                iOSSettingsTabView(coordinator: coordinator)
                    .tabItem {
                        Label(tr("Settings", "设置"), systemImage: "slider.horizontal.3")
                    }
                    .badge(coordinator.updateHasNewer ? "!" : nil)
                    .tag(iOSMainTab.settings)
            }
            .tint(Color.nearlaneVermilion)

            // Transient Top Toast Pill
            if let toast = coordinator.toastMessage {
                Text(toast)
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(.white)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
                    .background(.black.opacity(0.84), in: Capsule())
                    .shadow(radius: 8, y: 4)
                    .padding(.top, 8)
                    .transition(.move(edge: .top).combined(with: .opacity))
            }
        }
        // Floating Live Transfer Pill docked cleanly above Tab Bar
        .overlay(alignment: .bottom) {
            if let top = coordinator.activeTransfers.first {
                iOSFloatingTransferBar(transfer: top) {
                    coordinator.dismissTransfer(top.transfer_id_hex)
                }
                .padding(.horizontal, 16)
                .padding(.bottom, 62)
                .transition(.move(edge: .bottom).combined(with: .opacity))
            }
        }
        // Global Incoming Guest 6-Digit SAS Approval Sheet (active on ANY tab!)
        .sheet(item: Binding(
            get: { coordinator.guestOffers.first },
            set: { _ in }
        )) { offer in
            iOSGuestApprovalSheet(offer: offer) { accept in
                coordinator.respondGuestOffer(
                    offerId: offer.offer_id,
                    accept: accept,
                    isPairing: offer.is_pairing_request == true
                )
            }
            .interactiveDismissDisabled()
            .presentationDetents([.medium])
        }
    }
}

// MARK: - Tab 1: Receive (Calm AirDrop-Like Presence Stage)

struct iOSReceiveTabView: View {
    @ObservedObject var coordinator: NearlaneMobileCoordinator
    @State private var pulse = false

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(spacing: 24) {
                    // Calm Centered Hero Presence
                    VStack(spacing: 14) {
                        ZStack {
                            if coordinator.isListeningForeground && coordinator.visibilityMode != "Stealth" {
                                Circle()
                                    .fill(Color.nearlaneVermilion.opacity(pulse ? 0.0 : 0.22))
                                    .frame(width: 112, height: 112)
                                    .scaleEffect(pulse ? 1.38 : 0.72)
                                    .animation(.easeOut(duration: 2.2).repeatForever(autoreverses: false), value: pulse)
                            }
                            RoundedRectangle(cornerRadius: 20, style: .continuous)
                                .fill(coordinator.visibilityMode == "Stealth" ? Color(.tertiarySystemFill) : Color.nearlaneVermilion)
                                .frame(width: 68, height: 68)
                            NearDockMark()
                                .fill(coordinator.visibilityMode == "Stealth" ? Color.secondary : Color.white)
                                .frame(width: 40, height: 40)
                        }
                        .frame(width: 116, height: 116)
                        .onAppear { pulse = true }

                        VStack(spacing: 8) {
                            Text(coordinator.deviceName)
                                .font(.title2.bold())

                            Button {
                                if !coordinator.localLanAddress.isEmpty {
                                    coordinator.copyText(coordinator.localLanAddress, label: tr("LAN address", "本机地址"))
                                }
                            } label: {
                                HStack(spacing: 7) {
                                    Circle()
                                        .fill(coordinator.isListeningForeground ? Color.green : Color.orange)
                                        .frame(width: 8, height: 8)
                                    Text(coordinator.localLanAddress.isEmpty ? "UDP \(String(coordinator.listenPort))" : coordinator.localLanAddress)
                                        .font(.caption.monospaced())
                                        .foregroundStyle(.primary)
                                    if !coordinator.localLanAddress.isEmpty {
                                        Image(systemName: "doc.on.doc")
                                            .font(.caption2)
                                            .foregroundStyle(.secondary)
                                    }
                                }
                                .padding(.horizontal, 14)
                                .padding(.vertical, 7)
                                .background(Color(.secondarySystemGroupedBackground), in: Capsule())
                            }
                            .buttonStyle(.plain)
                        }

                        Picker("Visibility", selection: Binding(
                            get: { coordinator.visibilityMode },
                            set: { coordinator.setVisibility($0) }
                        )) {
                            Text(tr("Everyone", "所有人")).tag("Everyone")
                            Text(tr("Fleet", "仅自有")).tag("FleetOnly")
                            Text(tr("Stealth", "隐身")).tag("Stealth")
                        }
                        .pickerStyle(.segmented)
                        .padding(.horizontal, 12)
                    }
                    .padding(.top, 10)

                    // Received Text / Clipboard Cards
                    if !coordinator.receivedTexts.isEmpty {
                        VStack(alignment: .leading, spacing: 10) {
                            Text(tr("Received Text & Clipboard", "收到的文本与剪贴板"))
                                .font(.footnote.weight(.semibold))
                                .foregroundStyle(.secondary)
                                .padding(.leading, 4)

                            ForEach(coordinator.receivedTexts) { item in
                                VStack(alignment: .leading, spacing: 10) {
                                    HStack {
                                        Text(item.peer_name).font(.subheadline.weight(.semibold))
                                        Text(item.kind == "clipboard" ? tr("Clipboard", "剪贴板") : tr("Text", "文本"))
                                            .font(.caption2.weight(.semibold))
                                            .padding(.horizontal, 8).padding(.vertical, 2)
                                            .background(Color.nearlaneVermilion.opacity(0.14), in: Capsule())
                                            .foregroundStyle(Color.nearlaneVermilion)
                                        Spacer()
                                        Button(tr("Copy", "复制")) {
                                            coordinator.copyText(item.text)
                                        }
                                        .buttonStyle(.borderedProminent)
                                        .buttonBorderShape(.capsule)
                                        .controlSize(.small)
                                        Button {
                                            coordinator.dismissReceivedText(item.transfer_id_hex)
                                        } label: {
                                            Image(systemName: "xmark")
                                                .font(.caption.bold())
                                                .foregroundStyle(.secondary)
                                        }
                                        .buttonStyle(.plain)
                                    }
                                    Text(item.text)
                                        .font(.system(.footnote, design: .monospaced))
                                        .textSelection(.enabled)
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                }
                                .padding(14)
                                .background(Color(.secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                            }
                        }
                    }

                    // Recently Received Files (Single Grouped Card)
                    if !coordinator.receivedFiles.isEmpty {
                        VStack(alignment: .leading, spacing: 10) {
                            HStack {
                                Text(tr("Recently Received", "最近接收"))
                                    .font(.footnote.weight(.semibold))
                                    .foregroundStyle(.secondary)
                                Spacer()
                                Text(tr("Saved in Files → Nearlane", "保存于「文件」→ Nearlane"))
                                    .font(.caption2)
                                    .foregroundStyle(.secondary)
                            }
                            .padding(.horizontal, 4)

                            VStack(spacing: 0) {
                                ForEach(Array(coordinator.receivedFiles.enumerated()), id: \.element.id) { idx, file in
                                    HStack(spacing: 12) {
                                        Image(systemName: "doc.fill")
                                            .foregroundStyle(Color.nearlaneVermilion)
                                            .frame(width: 34, height: 34)
                                            .background(Color.nearlaneVermilion.opacity(0.12), in: RoundedRectangle(cornerRadius: 9))
                                        VStack(alignment: .leading, spacing: 2) {
                                            Text(file.name)
                                                .font(.subheadline.weight(.medium))
                                                .lineLimit(1)
                                            Text(formatBinaryBytes(file.bytes))
                                                .font(.caption)
                                                .foregroundStyle(.secondary)
                                        }
                                        Spacer()
                                        ShareLink(item: file.url) {
                                            Image(systemName: "square.and.arrow.up")
                                                .font(.subheadline)
                                                .foregroundStyle(.secondary)
                                        }
                                    }
                                    .padding(.horizontal, 14)
                                    .padding(.vertical, 11)

                                    if idx < coordinator.receivedFiles.count - 1 {
                                        Divider().padding(.leading, 60)
                                    }
                                }
                            }
                            .background(Color(.secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                        }
                    } else if coordinator.receivedTexts.isEmpty {
                        VStack(spacing: 6) {
                            Text(
                                coordinator.visibilityMode == "Stealth"
                                    ? tr("Stealth mode enabled — hidden from nearby devices", "隐身模式已开启，附近设备无法发现本机")
                                    : tr("Keep this screen open to receive from nearby devices", "保持此页面打开，即可接收局域网内的文件与文本")
                            )
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                            .multilineTextAlignment(.center)
                            Text(tr("Files save automatically to Files → On My iPhone → Nearlane", "文件会自动保存至「文件」→ 我的 iPhone → Nearlane"))
                                .font(.caption)
                                .foregroundStyle(.tertiary)
                                .multilineTextAlignment(.center)
                        }
                        .padding(.top, 12)
                    }
                }
                .padding(.horizontal, 20)
                .padding(.bottom, coordinator.activeTransfers.isEmpty ? 28 : 108)
            }
            .background(Color(.systemGroupedBackground))
            .navigationTitle(tr("Receive", "接收"))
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
    }
}

// MARK: - Tab 2: Send (5-Category Bento + Horizontal Queue + Nearby Peers)

struct iOSSendTabView: View {
    @ObservedObject var coordinator: NearlaneMobileCoordinator
    @State private var showFileImporter = false
    @State private var showFolderImporter = false
    @State private var showTextSheet = false
    @State private var showManualIpSheet = false
    @State private var selectedPhotoItems: [PhotosPickerItem] = []
    @State private var directFileTarget: (addr: String, name: String, spki: String?)?

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 20) {
                    // 1. Clean 5-Category Bento Grid
                    VStack(alignment: .leading, spacing: 10) {
                        Text(tr("Select Content", "选择内容"))
                            .font(.footnote.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .padding(.leading, 4)

                        HStack(spacing: 10) {
                            Button {
                                directFileTarget = nil
                                showFileImporter = true
                            } label: {
                                iOSBentoTile(icon: "doc.fill", title: tr("Files", "文件"))
                            }
                            .buttonStyle(.plain)

                            Button {
                                showFolderImporter = true
                            } label: {
                                iOSBentoTile(icon: "folder.fill", title: tr("Folder", "文件夹"))
                            }
                            .buttonStyle(.plain)

                            PhotosPicker(
                                selection: $selectedPhotoItems,
                                maxSelectionCount: 50,
                                matching: .any(of: [.images, .videos]),
                                photoLibrary: .shared()
                            ) {
                                iOSBentoTile(icon: "photo.on.rectangle.angled", title: tr("Media", "媒体"))
                            }
                            .buttonStyle(.plain)
                        }

                        HStack(spacing: 10) {
                            Button {
                                showTextSheet = true
                            } label: {
                                iOSBentoTile(icon: "text.alignleft", title: tr("Text", "文本"))
                            }
                            .buttonStyle(.plain)

                            Button {
                                coordinator.stageFromClipboard()
                            } label: {
                                iOSBentoTile(icon: "clipboard.fill", title: tr("Clipboard", "剪贴板"))
                            }
                            .buttonStyle(.plain)
                        }

                        if coordinator.isImportingMedia {
                            HStack(spacing: 8) {
                                ProgressView().controlSize(.small)
                                Text(tr("Importing photos & videos…", "正在读取照片与视频…"))
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                            .padding(.leading, 4)
                        }
                    }

                    // 2. Compact Horizontal Staged Selection Strip
                    if !coordinator.stagedItems.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            HStack {
                                Text(tr("Selected (\(coordinator.stagedItems.count)) · Tap a device below", "已选 \(coordinator.stagedItems.count) 项 · 点下方设备发送"))
                                    .font(.footnote.weight(.semibold))
                                    .foregroundStyle(Color.nearlaneVermilion)
                                Spacer()
                                Button(tr("Clear", "清空")) {
                                    coordinator.clearStagedItems()
                                }
                                .font(.caption)
                                .foregroundStyle(.secondary)
                            }
                            .padding(.horizontal, 4)

                            ScrollView(.horizontal, showsIndicators: false) {
                                HStack(spacing: 8) {
                                    ForEach(coordinator.stagedItems) { item in
                                        HStack(spacing: 6) {
                                            Image(systemName: item.iconName)
                                                .font(.caption)
                                                .foregroundStyle(Color.nearlaneVermilion)
                                            Text(item.displayName)
                                                .font(.caption.weight(.medium))
                                                .lineLimit(1)
                                                .frame(maxWidth: 140, alignment: .leading)
                                            Button {
                                                coordinator.removeStagedItem(item)
                                            } label: {
                                                Image(systemName: "xmark.circle.fill")
                                                    .font(.caption)
                                                    .foregroundStyle(.secondary)
                                            }
                                            .buttonStyle(.plain)
                                        }
                                        .padding(.horizontal, 12)
                                        .padding(.vertical, 8)
                                        .background(Color(.secondarySystemGroupedBackground), in: Capsule())
                                    }
                                }
                            }
                        }
                    }

                    // 3. Nearby Discovered Devices
                    VStack(alignment: .leading, spacing: 10) {
                        HStack {
                            Text(tr("Nearby Devices", "附近设备"))
                                .font(.footnote.weight(.semibold))
                                .foregroundStyle(.secondary)
                            Spacer()
                            Text(tr("\(coordinator.discoveredPeers.count) online", "\(coordinator.discoveredPeers.count) 台在线"))
                                .font(.caption)
                                .foregroundStyle(coordinator.discoveredPeers.isEmpty ? Color.secondary : Color.green)
                        }
                        .padding(.horizontal, 4)

                        if coordinator.discoveredPeers.isEmpty {
                            VStack(spacing: 10) {
                                Image(systemName: "wifi")
                                    .font(.title2)
                                    .foregroundStyle(.secondary)
                                Text(tr("No nearby devices found", "暂未发现附近设备"))
                                    .font(.subheadline.weight(.semibold))
                                Text(tr("Ensure both devices are on the same Wi-Fi, or tap Manual IP above.", "请确保双方连接同一 Wi-Fi，或点击右上角「手动 IP」直连。"))
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                    .multilineTextAlignment(.center)
                                Button(tr("Rescan", "重新扫描")) {
                                    coordinator.refreshFromEngine()
                                }
                                .buttonStyle(.bordered)
                                .buttonBorderShape(.capsule)
                                .controlSize(.small)
                            }
                            .frame(maxWidth: .infinity)
                            .padding(.vertical, 26)
                            .padding(.horizontal, 20)
                            .background(Color(.secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                        } else {
                            VStack(spacing: 0) {
                                ForEach(Array(coordinator.discoveredPeers.enumerated()), id: \.element.id) { idx, peer in
                                    let peerName = peer.device_name ?? peer.instance_id
                                    HStack(spacing: 10) {
                                        Button {
                                            guard let addr = peer.preferredAddress else { return }
                                            if !coordinator.stagedItems.isEmpty {
                                                coordinator.sendStagedItems(to: addr, displayName: peerName, fleetSpkiHex: peer.known_spki_hash)
                                            } else {
                                                directFileTarget = (addr, peerName, peer.known_spki_hash)
                                                showFileImporter = true
                                            }
                                        } label: {
                                            HStack(spacing: 12) {
                                                Image(systemName: peer.is_fleet_hint ? "checkmark.shield.fill" : "laptopcomputer")
                                                    .font(.body.weight(.semibold))
                                                    .foregroundStyle(peer.is_fleet_hint ? Color.nearlaneVermilion : Color.primary)
                                                    .frame(width: 42, height: 42)
                                                    .background(
                                                        (peer.is_fleet_hint ? Color.nearlaneVermilion.opacity(0.14) : Color(.tertiarySystemFill)),
                                                        in: Circle()
                                                    )
                                                VStack(alignment: .leading, spacing: 2) {
                                                    Text(peerName)
                                                        .font(.subheadline.weight(.semibold))
                                                        .foregroundStyle(.primary)
                                                        .lineLimit(1)
                                                    Text("\(peer.preferredAddress ?? "") · \(peer.is_fleet_hint ? tr("Fleet", "自有设备") : tr("Guest", "访客"))")
                                                        .font(.caption.monospaced())
                                                        .foregroundStyle(.secondary)
                                                        .lineLimit(1)
                                                }
                                                Spacer(minLength: 4)
                                            }
                                            .contentShape(Rectangle())
                                        }
                                        .buttonStyle(.plain)
                                        .disabled(coordinator.isSending)

                                        if !peer.is_fleet_hint, let addr = peer.preferredAddress {
                                            Button {
                                                coordinator.requestSasPairing(to: addr, displayName: peerName)
                                            } label: {
                                                Text(tr("Trust", "设为自有"))
                                                    .font(.caption.weight(.medium))
                                                    .foregroundStyle(Color.nearlaneVermilion)
                                                    .padding(.horizontal, 10)
                                                    .padding(.vertical, 7)
                                                    .background(Color.nearlaneVermilion.opacity(0.14), in: Capsule())
                                            }
                                            .buttonStyle(.plain)
                                            .disabled(coordinator.isSending)
                                        }

                                        Button {
                                            guard let addr = peer.preferredAddress else { return }
                                            if !coordinator.stagedItems.isEmpty {
                                                coordinator.sendStagedItems(to: addr, displayName: peerName, fleetSpkiHex: peer.known_spki_hash)
                                            } else {
                                                directFileTarget = (addr, peerName, peer.known_spki_hash)
                                                showFileImporter = true
                                            }
                                        } label: {
                                            if !coordinator.stagedItems.isEmpty {
                                                Text(tr("Send", "发送"))
                                                    .font(.caption.weight(.semibold))
                                                    .foregroundStyle(.white)
                                                    .padding(.horizontal, 14)
                                                    .padding(.vertical, 7)
                                                    .background(Color.nearlaneVermilion, in: Capsule())
                                            } else {
                                                Text(tr("Files", "发文件"))
                                                    .font(.caption.weight(.medium))
                                                    .foregroundStyle(.primary)
                                                    .padding(.horizontal, 12)
                                                    .padding(.vertical, 7)
                                                    .background(Color(.tertiarySystemFill), in: Capsule())
                                            }
                                        }
                                        .buttonStyle(.plain)
                                        .disabled(coordinator.isSending)
                                    }
                                    .padding(.horizontal, 14)
                                    .padding(.vertical, 12)

                                    if idx < coordinator.discoveredPeers.count - 1 {
                                        Divider().padding(.leading, 68)
                                    }
                                }
                            }
                            .background(Color(.secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                        }
                    }
                }
                .padding(.horizontal, 20)
                .padding(.top, 8)
                .padding(.bottom, coordinator.activeTransfers.isEmpty ? 28 : 108)
            }
            .background(Color(.systemGroupedBackground))
            .navigationTitle(tr("Send", "发送"))
            .toolbar {
                ToolbarItemGroup(placement: .topBarTrailing) {
                    Button {
                        showManualIpSheet = true
                    } label: {
                        Label(tr("Manual IP", "手动 IP"), systemImage: "number.square")
                    }
                    Button {
                        coordinator.refreshFromEngine()
                    } label: {
                        Image(systemName: "arrow.clockwise")
                    }
                }
            }
        }
        .fileImporter(isPresented: $showFileImporter, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
            let target = directFileTarget
            directFileTarget = nil
            if case .success(let urls) = result {
                coordinator.stageImportedFiles(urls, directTarget: target)
            }
        }
        .fileImporter(isPresented: $showFolderImporter, allowedContentTypes: [.folder], allowsMultipleSelection: false) { result in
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
        .sheet(isPresented: $showManualIpSheet) {
            iOSManualIpSheet(coordinator: coordinator, isPresented: $showManualIpSheet) { addr in
                if !coordinator.stagedItems.isEmpty {
                    coordinator.sendStagedItems(to: addr, displayName: addr)
                } else {
                    directFileTarget = (addr, addr, nil)
                    showFileImporter = true
                }
            }
        }
    }
}

struct iOSBentoTile: View {
    let icon: String
    let title: String

    var body: some View {
        VStack(spacing: 8) {
            Image(systemName: icon)
                .font(.system(size: 22, weight: .semibold))
                .foregroundStyle(Color.nearlaneVermilion)
            Text(title)
                .font(.subheadline.weight(.medium))
                .foregroundStyle(.primary)
                .lineLimit(1)
        }
        .frame(maxWidth: .infinity)
        .frame(height: 80)
        .background(Color(.secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }
}

// MARK: - Tab 3: Settings (Clean Grouped Inset Form)

struct iOSSettingsTabView: View {
    @ObservedObject var coordinator: NearlaneMobileCoordinator
    @State private var showPairOpenSheet = false
    @State private var showPairJoinSheet = false

    var body: some View {
        NavigationStack {
            List {
                Section(tr("My Fleet & Pairing", "自有设备与配对")) {
                    if coordinator.pairedDevices.isEmpty {
                        VStack(alignment: .leading, spacing: 3) {
                            Text(tr("No Paired Devices Yet", "暂未配对其他设备"))
                                .font(.subheadline.weight(.medium))
                            Text(tr("Tap Trust next to any nearby guest on the Send tab for 1-tap pairing.", "在「发送」页点击访客旁的「设为自有」即可一键核对验证码配对。"))
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    } else {
                        ForEach(coordinator.pairedDevices) { member in
                            HStack(spacing: 10) {
                                Image(systemName: "checkmark.shield.fill")
                                    .foregroundStyle(Color.nearlaneVermilion)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(member.device_name)
                                        .font(.subheadline.weight(.medium))
                                    Text("ID \(member.shortId) · \(tr("Auto-accept", "免确认直传"))")
                                        .font(.caption.monospaced())
                                        .foregroundStyle(.secondary)
                                }
                                Spacer()
                                Button(tr("Remove", "移除"), role: .destructive) {
                                    coordinator.revokeFleetMember(member)
                                }
                                .font(.caption)
                                .buttonStyle(.borderless)
                            }
                        }
                    }
                    Button {
                        coordinator.openPairingWindow()
                        showPairOpenSheet = true
                    } label: {
                        Label(tr("Open 120s Pairing URI", "生成配对链接（120s）"), systemImage: "qrcode")
                    }
                    Button {
                        showPairJoinSheet = true
                    } label: {
                        Label(tr("Join Existing Fleet", "加入已有配对"), systemImage: "link.badge.plus")
                    }
                }

                Section(tr("Storage & Network", "存储与网络")) {
                    VStack(alignment: .leading, spacing: 3) {
                        Text(tr("Receive Location", "接收目录"))
                        Text(tr("Files → On My iPhone → Nearlane", "「文件」App → 我的 iPhone → Nearlane"))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    HStack {
                        Text(tr("Transport", "传输通道"))
                        Spacer()
                        Text("QUIC mTLS 1.3 · UDP \(String(coordinator.listenPort))")
                            .font(.caption.monospaced())
                            .foregroundStyle(.secondary)
                    }
                    Button {
                        if let url = URL(string: UIApplication.openSettingsURLString) {
                            UIApplication.shared.open(url)
                        }
                    } label: {
                        Label(tr("Local Network Permissions", "局域网权限设置"), systemImage: "network")
                    }
                }

                Section(tr("About & Updates", "关于与更新")) {
                    HStack(spacing: 12) {
                        ZStack {
                            RoundedRectangle(cornerRadius: 10, style: .continuous)
                                .fill(Color.nearlaneVermilion)
                                .frame(width: 40, height: 40)
                            NearDockMark()
                                .fill(.white)
                                .frame(width: 24, height: 24)
                        }
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Nearlane").font(.headline)
                            Text("v\(coordinator.currentVersion) · \(tr("Zero-account offline LAN transfer", "零账号离线近场直传"))")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    }
                    .padding(.vertical, 2)

                    Button {
                        coordinator.checkForUpdatesManual()
                    } label: {
                        HStack {
                            Label(
                                coordinator.isCheckingUpdate ? tr("Checking…", "正在检查…") : tr("Check for Updates", "检查更新"),
                                systemImage: "arrow.down.circle"
                            )
                            Spacer()
                            if coordinator.isCheckingUpdate {
                                ProgressView().controlSize(.small)
                            } else if let msg = coordinator.updateMessage {
                                Text(msg)
                                    .font(.caption)
                                    .foregroundStyle(coordinator.updateHasNewer ? Color.nearlaneVermilion : .secondary)
                            }
                        }
                    }
                    .disabled(coordinator.isCheckingUpdate)

                    Button {
                        UIApplication.shared.open(coordinator.updateReleaseURL)
                    } label: {
                        Label(tr("Open GitHub Releases", "打开 GitHub Releases"), systemImage: "safari")
                    }
                }
            }
            .listStyle(.insetGrouped)
            .navigationTitle(tr("Settings", "设置"))
        }
        .sheet(isPresented: $showPairOpenSheet) {
            iOSPairOpenSheet(coordinator: coordinator, isPresented: $showPairOpenSheet)
        }
        .sheet(isPresented: $showPairJoinSheet) {
            iOSPairJoinSheet(coordinator: coordinator, isPresented: $showPairJoinSheet)
        }
    }
}

// MARK: - Global Overlays & Focused Sheets

struct iOSFloatingTransferBar: View {
    let transfer: MobileActiveTransferDTO
    let onDismiss: () -> Void

    var body: some View {
        let isFailed = transfer.status == "failed"
        let isDone = transfer.status == "completed"
        let pct = transfer.total_bytes > 0
            ? min(1.0, Double(transfer.bytes_transferred) / Double(transfer.total_bytes))
            : (isDone ? 1.0 : 0.0)

        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                Image(systemName: transfer.direction == "pair" ? "checkmark.shield.fill" : (transfer.direction == "send" ? "arrow.up.circle.fill" : "arrow.down.circle.fill"))
                    .foregroundStyle(isFailed ? .red : (isDone ? .green : Color.nearlaneVermilion))
                Text(
                    transfer.direction == "pair"
                        ? "\(tr("Pairing", "配对")) · \(transfer.peer_name)"
                        : "\(transfer.direction == "send" ? tr("To", "发送至") : tr("From", "接收自")) \(transfer.peer_name)"
                )
                    .font(.caption.weight(.semibold))
                    .lineLimit(1)
                Spacer()
                if transfer.speed_bytes_per_sec > 0 && transfer.isActive {
                    Text("\(formatBinaryBytes(transfer.speed_bytes_per_sec))/s")
                        .font(.caption2.monospaced())
                        .foregroundStyle(Color.nearlaneVermilion)
                } else {
                    Text(
                        isFailed ? tr("Failed", "失败")
                        : (isDone ? (transfer.direction == "pair" ? tr("Paired", "已配对") : tr("Done", "已完成"))
                        : (transfer.status == "waiting_approval" ? tr("Waiting", "等待确认") : transfer.status))
                    )
                        .font(.caption2.monospaced())
                        .foregroundStyle(isFailed ? .red : (isDone ? .green : .secondary))
                }
                if !transfer.isActive {
                    Button(action: onDismiss) {
                        Image(systemName: "xmark")
                            .font(.caption2.bold())
                            .foregroundStyle(.secondary)
                    }
                    .buttonStyle(.plain)
                }
            }
            if transfer.direction == "pair", let msg = transfer.item_names.first, !msg.isEmpty {
                Text(msg)
                    .font(.caption.monospaced())
                    .foregroundStyle(isDone ? .green : Color.nearlaneVermilion)
                    .lineLimit(2)
            } else if transfer.isActive || isDone {
                ProgressView(value: pct)
                    .tint(isDone ? .green : Color.nearlaneVermilion)
            }
            if let err = transfer.error_message, !err.isEmpty {
                Text(err)
                    .font(.caption2)
                    .foregroundStyle(.red)
                    .lineLimit(2)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder((isFailed ? Color.red : Color.nearlaneVermilion).opacity(0.28), lineWidth: 1)
        )
        .shadow(color: .black.opacity(0.12), radius: 10, y: 4)
    }
}

struct iOSGuestApprovalSheet: View {
    let offer: MobileGuestOfferDTO
    let onRespond: (Bool) -> Void

    var body: some View {
        let isPairing = offer.is_pairing_request == true
        VStack(spacing: 18) {
            Text(isPairing ? tr("Pairing Request", "收到配对请求") : tr("Incoming Transfer Request", "收到传输请求"))
                .font(.title3.bold())
                .padding(.top, 8)

            Text("SAS  \(formatSasCode(offer.sas_code))")
                .font(.title3.monospaced().bold())
                .foregroundStyle(Color.nearlaneVermilion)
                .padding(.horizontal, 20)
                .padding(.vertical, 8)
                .background(Color.nearlaneVermilion.opacity(0.14), in: Capsule())

            VStack(spacing: 6) {
                Text(tr("From \(offer.peer_name)", "来自 \(offer.peer_name)"))
                    .font(.headline)
                if isPairing {
                    Text(tr("Confirm the 6-digit code matches on both devices to pair as My Fleet (auto-accept transfers).", "请核对双方 6 位验证码一致。确认后互为「自有设备」，此后互传免弹窗自动接收。"))
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                } else {
                    Text("\(offer.total_entries) \(tr("item(s)", "项")) · \(formatBinaryBytes(offer.total_bytes))")
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                    if !offer.top_level_names.isEmpty {
                        Text(offer.top_level_names.joined(separator: "、"))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .multilineTextAlignment(.center)
                            .lineLimit(3)
                    }
                }
            }

            Spacer()

            HStack(spacing: 12) {
                Button {
                    onRespond(false)
                } label: {
                    Text(tr("Decline", "拒绝"))
                        .font(.headline)
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 12)
                }
                .buttonStyle(.bordered)
                .buttonBorderShape(.capsule)

                Button {
                    onRespond(true)
                } label: {
                    Text(isPairing ? tr("Confirm Pair", "确认配对") : tr("Accept", "接受"))
                        .font(.headline)
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 12)
                }
                .buttonStyle(.borderedProminent)
                .buttonBorderShape(.capsule)
                .tint(Color.nearlaneVermilion)
            }
        }
        .padding(24)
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
                    .padding(10)
                    .background(Color(.secondarySystemBackground), in: RoundedRectangle(cornerRadius: 14))
                    .frame(minHeight: 160)

                HStack {
                    Button {
                        if let str = UIPasteboard.general.string, !str.isEmpty {
                            draft = str
                        }
                    } label: {
                        Label(tr("Paste", "粘贴剪贴板"), systemImage: "doc.on.clipboard")
                    }
                    .buttonStyle(.bordered)
                    .buttonBorderShape(.capsule)
                    .controlSize(.small)
                    Spacer()
                    if let first = coordinator.discoveredPeers.first, let addr = first.preferredAddress {
                        Button(tr("Send to \(first.device_name ?? "Peer")", "发给 \(first.device_name ?? "设备")")) {
                            coordinator.sendTextDirectly(to: addr, displayName: first.device_name ?? addr, fleetSpkiHex: first.known_spki_hash, text: draft)
                            isPresented = false
                        }
                        .buttonStyle(.borderedProminent)
                        .buttonBorderShape(.capsule)
                        .controlSize(.small)
                        .disabled(draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || coordinator.isSending)
                    }
                }
                Spacer()
            }
            .padding()
            .navigationTitle(tr("Send Text", "发送文本"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(tr("Cancel", "取消")) { isPresented = false }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(tr("Stage", "加入队列")) {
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

struct iOSManualIpSheet: View {
    @ObservedObject var coordinator: NearlaneMobileCoordinator
    @Binding var isPresented: Bool
    let onConfirm: (String) -> Void
    @State private var addr: String = ""

    var body: some View {
        NavigationStack {
            Form {
                Section(tr("Target Device Address", "目标设备地址")) {
                    TextField("192.168.40.214:53318", text: $addr)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .font(.body.monospaced())
                }
            }
            .navigationTitle(tr("Manual IP", "手动输入 IP"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(tr("Cancel", "取消")) { isPresented = false }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(coordinator.stagedItems.isEmpty ? tr("Pick Files", "选文件发") : tr("Send", "发送")) {
                        let clean = addr.trimmingCharacters(in: .whitespacesAndNewlines)
                        isPresented = false
                        onConfirm(clean)
                    }
                    .disabled(!addr.contains(":"))
                }
            }
        }
        .presentationDetents([.height(220)])
    }
}

struct iOSPairOpenSheet: View {
    @ObservedObject var coordinator: NearlaneMobileCoordinator
    @Binding var isPresented: Bool

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 14) {
                Text(tr("Paste this URI on another Nearlane device within 120 seconds to pair into My Fleet:", "请在 120 秒内将下方链接粘贴到另一台 Nearlane 设备中完成配对："))
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                Text(coordinator.pairingUri.isEmpty ? tr("Generating…", "正在生成…") : coordinator.pairingUri)
                    .font(.caption.monospaced())
                    .textSelection(.enabled)
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color(.secondarySystemBackground), in: RoundedRectangle(cornerRadius: 12))
                Button {
                    coordinator.copyText(coordinator.pairingUri, label: tr("pairing URI", "配对链接"))
                } label: {
                    Label(tr("Copy Pairing URI", "复制配对链接"), systemImage: "doc.on.doc")
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 6)
                }
                .buttonStyle(.borderedProminent)
                .buttonBorderShape(.capsule)
                .disabled(coordinator.pairingUri.isEmpty)
                Spacer()
            }
            .padding()
            .navigationTitle(tr("Pairing URI", "生成配对链接"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(tr("Done", "完成")) { isPresented = false }
                }
            }
        }
        .presentationDetents([.medium])
    }
}

struct iOSPairJoinSheet: View {
    @ObservedObject var coordinator: NearlaneMobileCoordinator
    @Binding var isPresented: Bool
    @State private var uriInput: String = ""

    var body: some View {
        NavigationStack {
            Form {
                Section(tr("Pairing URI", "对方配对链接")) {
                    TextField("nearlane://pair?...", text: $uriInput)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .font(.footnote.monospaced())
                }
            }
            .navigationTitle(tr("Join Fleet", "加入配对"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(tr("Cancel", "取消")) { isPresented = false }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(tr("Join", "加入")) {
                        coordinator.joinPairingUri(uriInput)
                        isPresented = false
                    }
                    .disabled(!uriInput.trimmingCharacters(in: .whitespaces).hasPrefix("nearlane://") || coordinator.isSending)
                }
            }
        }
        .presentationDetents([.height(230)])
    }
}
