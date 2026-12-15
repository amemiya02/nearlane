import SwiftUI
import Observation
import Network
import Photos
import PhotosUI
import UniformTypeIdentifiers
import Intents
import ActivityKit
import BackgroundTasks
import UIKit

// MARK: - Localization & Formatting Helpers

var isZhHans: Bool {
    Locale.preferredLanguages.first?.lowercased().hasPrefix("zh") == true
}

func tr(_ en: String, _ zh: String) -> String {
    isZhHans ? zh : en
}

func formatBinaryBytes(_ bytes: UInt64) -> String {
    let f = Double(bytes)
    if f >= 1024 * 1024 * 1024 { return String(format: "%.2f GiB", f / (1024 * 1024 * 1024)) }
    if f >= 1024 * 1024 { return String(format: "%.2f MiB", f / (1024 * 1024)) }
    if f >= 1024 { return String(format: "%.1f KiB", f / 1024) }
    return "\(bytes) B"
}

func formatSasCode(_ raw: String) -> String {
    let digits = raw.filter(\.isNumber)
    if digits.count == 6 {
        return "\(digits.prefix(3)) \(digits.suffix(3))"
    }
    return raw
}

// MARK: - Rust FFI DTOs (Equatable + Sendable for Diff-Guarded @Observable Updates)

struct MobilePeerDTO: Decodable, Identifiable, Equatable, Hashable, Sendable {
    var id: String { instance_id }
    let instance_id: String
    let device_name: String?
    let is_fleet_hint: Bool
    let known_spki_hash: String?
    let addresses: [String]

    var preferredAddress: String? {
        addresses.first(where: { !$0.lowercased().hasPrefix("[fe80:") }) ?? addresses.first
    }

    var displayName: String {
        if let name = device_name, !name.isEmpty { return name }
        return instance_id
    }

    var isPhoneLike: Bool {
        let n = displayName.lowercased()
        return n.contains("iphone") || n.contains("pixel") || n.contains("android")
            || n.contains("galaxy") || n.contains("xiaomi") || n.contains("oppo")
            || n.contains("vivo") || n.contains("oneplus") || n.contains("pkx")
    }
}

struct MobileGuestOfferDTO: Decodable, Identifiable, Equatable, Sendable {
    var id: String { offer_id }
    let offer_id: String
    let peer_name: String
    let sas_code: String
    let total_entries: UInt64
    let total_bytes: UInt64
    let top_level_names: [String]
    let has_executable: Bool
    let is_pairing_request: Bool?

    var isPairing: Bool { is_pairing_request == true }
}

struct MobileFleetMemberDTO: Decodable, Identifiable, Equatable, Sendable {
    var id: String { spki_hash }
    let spki_hash: String
    let device_name: String
    let added_at_ms: Int64?

    var shortId: String { String(spki_hash.prefix(8)) }
}

struct MobileReceivedTextDTO: Decodable, Identifiable, Equatable, Sendable {
    var id: String { transfer_id_hex }
    let transfer_id_hex: String
    let peer_name: String
    let kind: String
    let text: String
    let timestamp_ms: Int64
}

struct MobileActiveTransferDTO: Decodable, Identifiable, Equatable, Sendable {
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

    var isDeclined: Bool {
        guard status == "failed", let msg = error_message else { return false }
        let lower = msg.lowercased()
        return lower.contains("declined") || lower.contains("cancel") || msg.contains("拒绝") || msg.contains("取消")
    }

    var progressFraction: Double {
        if total_bytes > 0 {
            return min(1.0, max(0.0, Double(bytes_transferred) / Double(total_bytes)))
        }
        return status == "completed" ? 1.0 : 0.0
    }
}

struct MobileInterfaceDTO: Decodable, Equatable, Sendable {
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

    var isMedia: Bool {
        let ext = url.pathExtension.lowercased()
        return ["jpg", "jpeg", "png", "heic", "webp", "gif", "mp4", "mov", "m4v"].contains(ext)
    }

    var isArchive: Bool {
        let ext = url.pathExtension.lowercased()
        return ["zip", "tar", "gz", "7z", "rar", "dmg", "ipa", "apk"].contains(ext)
    }
}

enum ToastKind: Equatable, Sendable {
    case info
    case success
    case warning
    case error
}

struct iOSToastMessage: Identifiable, Equatable, Sendable {
    let id = UUID()
    let text: String
    let kind: ToastKind
}

// MARK: - Thread-Safe C ABI Bridge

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

struct DirectSendTarget: Equatable, Sendable {
    let address: String
    let displayName: String
    let spkiHex: String?
}

// MARK: - Modern @Observable Mobile Engine Coordinator

@Observable
@MainActor
final class NearlaneMobileCoordinator {
    var isListeningForeground = false
    var listenPort: UInt16 = 53318
    var localLanAddress: String = ""
    var deviceName: String = UIDevice.current.name
    var visibilityMode: String = "Everyone"
    var fleetCount: Int = 1
    var pairedDevices: [MobileFleetMemberDTO] = []
    var discoveredPeers: [MobilePeerDTO] = []
    var guestOffers: [MobileGuestOfferDTO] = []
    var receivedTexts: [MobileReceivedTextDTO] = []
    var receivedFiles: [iOSReceivedFileItem] = []
    var activeTransfers: [MobileActiveTransferDTO] = []
    var fleetMembers: [FleetPeerSnapshot] = []
    var pendingHandoffs: [ShareOutboxHandoff] = []
    var stagedItems: [iOSStagedSendItem] = []
    var pairingUri: String = ""
    var toast: iOSToastMessage?
    var isImportingMedia: Bool = false
    var isSending: Bool = false
    var isCheckingUpdate: Bool = false
    var updateHasNewer: Bool = false
    var updateMessage: String?
    var updateReleaseURL: URL = URL(string: "https://github.com/amemiya02/nearlane/releases/latest")!
    var completionFeedbackCounter: Int = 0

    @ObservationIgnored private let ffi = NearlaneMobileFfi()
    @ObservationIgnored private let isPreviewMode: Bool
    @ObservationIgnored private var browser: NWBrowser?
    @ObservationIgnored private var pollTask: Task<Void, Never>?
    @ObservationIgnored private var toastTask: Task<Void, Never>?
    @ObservationIgnored private var activeActivity: Activity<NearlaneTransferAttributes>?
    @ObservationIgnored private var seenCompletedIds: Set<String> = []

    init(isPreviewMode: Bool = false) {
        self.isPreviewMode = isPreviewMode
    }

    var sortedPeers: [MobilePeerDTO] {
        discoveredPeers.sorted { lhs, rhs in
            if lhs.is_fleet_hint != rhs.is_fleet_hint {
                return lhs.is_fleet_hint
            }
            return lhs.displayName.localizedCaseInsensitiveCompare(rhs.displayName) == .orderedAscending
        }
    }

    var currentVersion: String {
        (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String) ?? "0.1.4"
    }

    var receiveDirectoryURL: URL {
        let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        return docs.appendingPathComponent("Nearlane", isDirectory: true)
    }

    func showToast(_ text: String, kind: ToastKind = .info) {
        toastTask?.cancel()
        withAnimation(.snappy(duration: 0.22)) {
            toast = iOSToastMessage(text: text, kind: kind)
        }
        toastTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(2.6))
            guard !Task.isCancelled else { return }
            await MainActor.run {
                withAnimation(.easeOut(duration: 0.2)) {
                    self?.toast = nil
                }
            }
        }
    }

    func startForegroundListening() {
        guard !isPreviewMode else { return }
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
                        self.showToast(tr("Failed to start local QUIC engine.", "本地 QUIC 引擎启动失败"), kind: .error)
                    } else {
                        self.refreshFromEngine()
                    }
                }
            }
        } else {
            if !isListeningForeground { isListeningForeground = true }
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
        guard !isPreviewMode else { return }
        let ffi = self.ffi
        let recvDir = self.receiveDirectoryURL
        Task.detached {
            let st = ffi.status()
            let files = Self.scanReceivedFiles(in: recvDir)
            await MainActor.run {
                // Diff-guard EVERY property so polling only triggers SwiftUI redraws on real changes!
                if self.receivedFiles != files { self.receivedFiles = files }
                guard let st else { return }

                let running = st.running ?? true
                if self.isListeningForeground != running { self.isListeningForeground = running }

                let port = st.listen_port ?? 53318
                if self.listenPort != port { self.listenPort = port }

                let name = st.device_name ?? UIDevice.current.name
                if self.deviceName != name { self.deviceName = name }

                let vis = st.visibility ?? "Everyone"
                if self.visibilityMode != vis { self.visibilityMode = vis }

                let count = st.fleet_count ?? 1
                if self.fleetCount != count { self.fleetCount = count }

                let selfSpki = (st.spki_hash ?? "").lowercased()
                let paired = (st.fleet_members ?? []).filter { $0.spki_hash.lowercased() != selfSpki }
                if self.pairedDevices != paired { self.pairedDevices = paired }

                let peers = st.peers ?? []
                if self.discoveredPeers != peers { self.discoveredPeers = peers }

                let offers = st.pending_guest_offers ?? []
                if self.guestOffers != offers { self.guestOffers = offers }

                let texts = st.recent_texts ?? []
                if self.receivedTexts != texts { self.receivedTexts = texts }

                let transfers = st.transfers ?? []
                if self.activeTransfers != transfers {
                    for t in transfers where t.status == "completed" && !self.seenCompletedIds.contains(t.transfer_id_hex) {
                        self.seenCompletedIds.insert(t.transfer_id_hex)
                        self.completionFeedbackCounter += 1
                    }
                    self.activeTransfers = transfers
                }

                let ip = st.interfaces?
                    .first(where: { $0.ip.contains(".") && !$0.ip.hasPrefix("127.") })?
                    .ip ?? ""
                if !ip.isEmpty {
                    let formatted = "\(ip):\(port)"
                    if self.localLanAddress != formatted { self.localLanAddress = formatted }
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
        return Array(out.sorted(by: { $0.modifiedAt > $1.modifiedAt }).prefix(30))
    }

    func setVisibility(_ mode: String) {
        visibilityMode = mode
        guard !isPreviewMode else { return }
        let ffi = self.ffi
        Task.detached {
            _ = ffi.setVisibility(mode)
            await MainActor.run { self.refreshFromEngine() }
        }
    }

    func respondGuestOffer(offerId: String, accept: Bool, isPairing: Bool = false, block: Bool = false) {
        if isPreviewMode {
            guestOffers.removeAll { $0.offer_id == offerId }
            return
        }
        let ffi = self.ffi
        Task.detached {
            _ = ffi.respondGuest(offerId: offerId, accept: accept, block: block)
            await MainActor.run {
                if isPairing {
                    self.showToast(
                        accept
                            ? tr("Paired as My Fleet (auto-accept enabled)", "已确认配对为自有设备（互传免弹窗）")
                            : tr("Declined pairing request", "已拒绝配对请求"),
                        kind: accept ? .success : .warning
                    )
                } else {
                    self.showToast(
                        accept
                            ? tr("Accepted — saving to Files/Nearlane", "已接受，正在保存至「文件/Nearlane」")
                            : tr("Declined transfer", "已拒绝该传入传输"),
                        kind: accept ? .info : .warning
                    )
                }
                self.refreshFromEngine()
            }
        }
    }

    func requestSasPairing(to targetAddr: String, displayName: String) {
        let addr = targetAddr.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !addr.isEmpty else { return }
        guard !isPreviewMode else {
            showToast(tr("Pairing request sent to \(displayName)", "已向「\(displayName)」发起配对"), kind: .info)
            return
        }
        let ffi = self.ffi
        showToast(tr("Pairing sent to \(displayName) — confirm 6-digit SAS on peer", "已向「\(displayName)」发起配对，请在对方确认 6 位验证码"), kind: .info)
        Task.detached {
            let res = ffi.pairRequest(targetAddr: addr)
            await MainActor.run {
                if res.ok {
                    self.completionFeedbackCounter += 1
                    self.showToast(tr("Paired with \(res.device_name ?? displayName)", "已将「\(res.device_name ?? displayName)」设为自有设备（互传免确认）"), kind: .success)
                } else {
                    self.showToast(tr("Pairing not completed: \(res.error ?? "error")", "配对未完成：\(res.error ?? "未知错误")"), kind: .warning)
                }
                self.refreshFromEngine()
            }
        }
    }

    func revokeFleetMember(_ member: MobileFleetMemberDTO) {
        if isPreviewMode {
            pairedDevices.removeAll { $0.spki_hash == member.spki_hash }
            return
        }
        let ffi = self.ffi
        let spki = member.spki_hash
        let name = member.device_name
        Task.detached {
            let res = ffi.revokeFleetMember(spkiHex: spki)
            await MainActor.run {
                if res.ok {
                    self.showToast(tr("Removed \(name) from My Fleet", "已移除自有设备「\(name)」"), kind: .info)
                } else {
                    self.showToast(tr("Remove failed: \(res.error ?? "error")", "移除失败：\(res.error ?? "未知错误")"), kind: .error)
                }
                self.refreshFromEngine()
            }
        }
    }

    func openPairingWindow() {
        if isPreviewMode {
            pairingUri = "nearlane://pair?v=1&id=demo&ip=192.168.40.10:53318"
            return
        }
        let ffi = self.ffi
        Task.detached {
            let uri = ffi.pairOpen() ?? ""
            await MainActor.run { self.pairingUri = uri }
        }
    }

    func joinPairingUri(_ rawUri: String) {
        let uri = rawUri.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !uri.isEmpty, !isPreviewMode else { return }
        let ffi = self.ffi
        isSending = true
        Task.detached {
            let res = ffi.pairJoin(qrUri: uri)
            await MainActor.run {
                self.isSending = false
                if res.ok {
                    self.completionFeedbackCounter += 1
                    self.showToast(tr("Paired with \(res.device_name ?? "device")", "已配对「\(res.device_name ?? "设备")」（互传免确认）"), kind: .success)
                } else {
                    self.showToast(tr("Pairing failed: \(res.error ?? "unknown")", "配对失败：\(res.error ?? "未知错误")"), kind: .error)
                }
                self.refreshFromEngine()
            }
        }
    }

    func publishReadOnlyFleetSnapshot() {
        guard !isPreviewMode else { return }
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
        guard !isPreviewMode else { return }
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

    // MARK: - 5-Category Staging & Instant Direct Send

    private func stagingDirectory() -> URL {
        let dir = NearlaneAppGroup.containerURL().appendingPathComponent("Staging", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    func stageImportedFiles(_ urls: [URL], directTarget: DirectSendTarget? = nil) {
        let fm = FileManager.default
        let stagingRoot = stagingDirectory()
        var newlyAdded: [iOSStagedSendItem] = []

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
                newlyAdded.append(iOSStagedSendItem(displayName: name, kind: .file(dest, bytes: size)))
            } catch {
                showToast(tr("Failed to import \(name)", "导入「\(name)」失败"), kind: .error)
            }
        }
        guard !newlyAdded.isEmpty else { return }
        if let target = directTarget {
            sendItems(newlyAdded, to: target, removeFromQueue: false)
        } else {
            stagedItems.append(contentsOf: newlyAdded)
            showToast(tr("Added \(newlyAdded.count) file(s) — tap a peer to send", "已加入 \(newlyAdded.count) 个文件，点上方设备发送"), kind: .info)
        }
    }

    func stageImportedFolder(_ url: URL, directTarget: DirectSendTarget? = nil) {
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
            let item = iOSStagedSendItem(displayName: folderName, kind: .folder(destFolder, fileCount: fileCount, bytes: totalBytes))
            if let target = directTarget {
                sendItems([item], to: target, removeFromQueue: false)
            } else {
                stagedItems.append(item)
                showToast(tr("Added folder \(folderName)", "已添加文件夹「\(folderName)」"), kind: .info)
            }
        } catch {
            showToast(tr("Failed to import folder", "导入文件夹失败"), kind: .error)
        }
    }

    func stagePhotoPickerItems(_ items: [PhotosPickerItem], directTarget: DirectSendTarget? = nil) {
        guard !items.isEmpty else { return }
        isImportingMedia = true
        Task {
            var newlyAdded: [iOSStagedSendItem] = []
            for item in items {
                do {
                    if let transferred = try await item.loadTransferable(type: PickedMediaTransferable.self) {
                        let size = (try? FileManager.default.attributesOfItem(atPath: transferred.fileURL.path)[.size] as? NSNumber)?.uint64Value ?? 0
                        let name = transferred.fileURL.lastPathComponent
                        newlyAdded.append(
                            iOSStagedSendItem(
                                displayName: name,
                                kind: .media(transferred.fileURL, isVideo: transferred.isVideo, bytes: size)
                            )
                        )
                    }
                } catch {
                    self.showToast(tr("Media import failed", "读取媒体失败"), kind: .error)
                }
            }
            self.isImportingMedia = false
            guard !newlyAdded.isEmpty else { return }
            if let target = directTarget {
                self.sendItems(newlyAdded, to: target, removeFromQueue: false)
            } else {
                self.stagedItems.append(contentsOf: newlyAdded)
                self.showToast(tr("Added \(newlyAdded.count) media item(s)", "已加入 \(newlyAdded.count) 项照片/视频"), kind: .info)
            }
        }
    }

    func stageText(_ text: String, isClipboard: Bool) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        let singleLine = trimmed.replacingOccurrences(of: "\n", with: " ")
        let preview = singleLine.count > 28 ? String(singleLine.prefix(28)) + "…" : singleLine
        stagedItems.append(iOSStagedSendItem(displayName: preview, kind: .text(trimmed, isClipboard: isClipboard)))
        showToast(
            isClipboard ? tr("Clipboard staged — tap a peer to send", "已读取剪贴板，点上方设备发送") : tr("Text staged", "已添加文本到队列"),
            kind: .info
        )
    }

    func handleClipboard(directTarget: DirectSendTarget? = nil) {
        let pb = UIPasteboard.general
        if pb.hasImages, let image = pb.image, let png = image.pngData() {
            let fileName = "clipboard-\(Int(Date().timeIntervalSince1970)).png"
            let dest = stagingDirectory().appendingPathComponent(fileName)
            do {
                try png.write(to: dest, options: .atomic)
                let item = iOSStagedSendItem(
                    displayName: fileName,
                    kind: .media(dest, isVideo: false, bytes: UInt64(png.count))
                )
                if let target = directTarget {
                    sendItems([item], to: target, removeFromQueue: false)
                } else {
                    stagedItems.append(item)
                    showToast(tr("Clipboard image staged", "已读取剪贴板图片"), kind: .info)
                }
                return
            } catch {
                showToast(error.localizedDescription, kind: .error)
                return
            }
        }
        if pb.hasURLs, let url = pb.url {
            if let target = directTarget {
                sendTextDirectly(to: target.address, displayName: target.displayName, fleetSpkiHex: target.spkiHex, text: url.absoluteString, isClipboard: true)
            } else {
                stageText(url.absoluteString, isClipboard: true)
            }
            return
        }
        if let str = pb.string?.trimmingCharacters(in: .whitespacesAndNewlines), !str.isEmpty {
            if let target = directTarget {
                sendTextDirectly(to: target.address, displayName: target.displayName, fleetSpkiHex: target.spkiHex, text: str, isClipboard: true)
            } else {
                stageText(str, isClipboard: true)
            }
            return
        }
        showToast(tr("Clipboard is empty", "当前剪贴板为空"), kind: .warning)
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

    func sendTextDirectly(to targetAddr: String, displayName: String, fleetSpkiHex: String?, text: String, isClipboard: Bool = false) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !targetAddr.isEmpty, !trimmed.isEmpty, !isPreviewMode else { return }
        let ffi = self.ffi
        isSending = true
        Task.detached {
            let res = ffi.sendText(targetAddr: targetAddr, fleetSpki: fleetSpkiHex, text: trimmed, isClipboard: isClipboard)
            await MainActor.run {
                self.isSending = false
                if res.ok {
                    self.completionFeedbackCounter += 1
                    self.showToast(
                        isClipboard
                            ? tr("Clipboard sent to \(displayName)", "剪贴板已发送至 \(displayName)")
                            : tr("Text sent to \(displayName)", "文本已发送至 \(displayName)"),
                        kind: .success
                    )
                } else {
                    self.showToast(tr("Send failed: \(res.error ?? "error")", "发送失败：\(res.error ?? "未知错误")"), kind: .error)
                }
                self.refreshFromEngine()
            }
        }
    }

    func sendStagedItems(to targetAddr: String, displayName: String, fleetSpkiHex: String? = nil) {
        guard !stagedItems.isEmpty else {
            showToast(tr("Select content first", "请先选择要发送的内容"), kind: .warning)
            return
        }
        sendItems(stagedItems, to: DirectSendTarget(address: targetAddr, displayName: displayName, spkiHex: fleetSpkiHex), removeFromQueue: true)
    }

    private func sendItems(_ snapshot: [iOSStagedSendItem], to target: DirectSendTarget, removeFromQueue: Bool) {
        let trimmed = target.address.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !snapshot.isEmpty, !isPreviewMode else { return }

        let totalBytes = snapshot.reduce(UInt64(0)) { $0 + $1.byteSize }
        let transferId = UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
        startTransferLiveActivity(transferId: transferId, peerName: target.displayName, totalBytes: totalBytes, totalItems: snapshot.count)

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
        let spki = target.spkiHex
        isSending = true

        Task.detached {
            var totalCommitted: UInt64 = 0
            var bytesSent: UInt64 = 0
            var firstError: String?

            if !filePaths.isEmpty {
                let res = ffi.sendFiles(targetAddr: trimmed, fleetSpki: spki, paths: filePaths)
                if res.ok {
                    totalCommitted += res.committed ?? UInt64(filePaths.count)
                    bytesSent += res.bytes_sent ?? 0
                } else {
                    firstError = res.error ?? "Transfer failed"
                }
            }

            if firstError == nil {
                for (body, isClip) in textItems {
                    let res = ffi.sendText(targetAddr: trimmed, fleetSpki: spki, text: body, isClipboard: isClip)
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
                    self.showToast(tr("Send failed: \(err)", "发送失败：\(err)"), kind: .error)
                } else {
                    self.completionFeedbackCounter += 1
                    for u in stagedURLs {
                        try? FileManager.default.removeItem(at: u)
                    }
                    if removeFromQueue {
                        let sentIds = Set(snapshot.map(\.id))
                        self.stagedItems.removeAll { sentIds.contains($0.id) }
                    }
                    self.showToast(
                        tr(
                            "Sent \(totalCommitted) item(s) (\(formatBinaryBytes(bytesSent)))",
                            "已发送 \(totalCommitted) 项 (\(formatBinaryBytes(bytesSent)))"
                        ),
                        kind: .success
                    )
                }
                self.refreshFromEngine()
            }
        }
    }

    func dismissReceivedText(_ id: String) {
        receivedTexts.removeAll { $0.transfer_id_hex == id }
        guard !isPreviewMode else { return }
        let ffi = self.ffi
        Task.detached {
            ffi.dismissText(id)
            await MainActor.run { self.refreshFromEngine() }
        }
    }

    func dismissTransfer(_ id: String) {
        activeTransfers.removeAll { $0.transfer_id_hex == id && !$0.isActive }
        guard !isPreviewMode else { return }
        let ffi = self.ffi
        Task.detached {
            ffi.dismissTransfer(id)
            await MainActor.run { self.refreshFromEngine() }
        }
    }

    func copyText(_ text: String, label: String? = nil) {
        UIPasteboard.general.string = text
        if let label {
            showToast(tr("Copied \(label)", "已复制\(label)"), kind: .success)
        } else {
            showToast(tr("Copied to clipboard", "已复制到剪贴板"), kind: .success)
        }
    }

    func checkForUpdatesManual() {
        guard !isCheckingUpdate, !isPreviewMode else { return }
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
        guard !isPreviewMode, !pendingHandoffs.isEmpty || activeTransfers.contains(where: \.isActive) else { return }
        let req = BGContinuedProcessingTaskRequest(
            identifier: "app.nearlane.ios.transfer.continued",
            title: String(localized: "app-name"),
            subtitle: String(localized: "transfer-status-transferring")
        )
        try? BGTaskScheduler.shared.submit(req)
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

    static func previewMock() -> NearlaneMobileCoordinator {
        let mock = NearlaneMobileCoordinator(isPreviewMode: true)
        mock.isListeningForeground = true
        mock.deviceName = "iPhone 17 Pro"
        mock.localLanAddress = "192.168.40.102:53318"
        mock.visibilityMode = "Everyone"
        mock.discoveredPeers = [
            MobilePeerDTO(
                instance_id: "nl-mac-01",
                device_name: "MacBook Air",
                is_fleet_hint: true,
                known_spki_hash: "a1b2c3d4e5f60708",
                addresses: ["192.168.40.214:53318"]
            ),
            MobilePeerDTO(
                instance_id: "nl-android-02",
                device_name: "Pixel 10 Pro",
                is_fleet_hint: false,
                known_spki_hash: nil,
                addresses: ["192.168.40.205:53318"]
            )
        ]
        mock.pairedDevices = [
            MobileFleetMemberDTO(spki_hash: "a1b2c3d4e5f60708", device_name: "MacBook Air", added_at_ms: nil)
        ]
        mock.receivedTexts = [
            MobileReceivedTextDTO(
                transfer_id_hex: "txt01",
                peer_name: "MacBook Air",
                kind: "clipboard",
                text: "https://github.com/amemiya02/nearlane",
                timestamp_ms: 0
            )
        ]
        return mock
    }
}
