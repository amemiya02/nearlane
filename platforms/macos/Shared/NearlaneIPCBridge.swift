import Foundation

/// Thread-safe Swift bridge calling the unified Rust `nearlane-ipc` C ABI (§4.4).
/// No postcard/framing code is duplicated in Swift.
public final class NearlaneIPCClient: Sendable {
    public static let shared = NearlaneIPCClient()

    private let endpointOverride: String?

    public init(endpointOverride: String? = nil) {
        self.endpointOverride = endpointOverride
    }

    public func defaultEndpoint() -> String {
        guard let ptr = nearlane_ipc_default_endpoint() else { return "" }
        defer { nearlane_ipc_free_string(ptr) }
        return String(cString: ptr)
    }

    public func callRaw(requestJSON: String) -> String {
        let ep = endpointOverride ?? ""
        let rawPtr: UnsafeMutablePointer<CChar>? = ep.withCString { epPtr in
            requestJSON.withCString { reqPtr in
                nearlane_ipc_call_json(ep.isEmpty ? nil : epPtr, reqPtr)
            }
        }
        guard let rawPtr else {
            return #"{"kind":"Error","data":{"code":500,"message":"null IPC response"}}"#
        }
        defer { nearlane_ipc_free_string(rawPtr) }
        return String(cString: rawPtr)
    }

    public func call<T: Decodable & Sendable>(method: String, params: [String: Any]? = nil, as type: T.Type) throws -> T {
        var envelope: [String: Any] = ["method": method]
        if let params {
            envelope["params"] = params
        }
        let reqData = try JSONSerialization.data(withJSONObject: envelope)
        let reqStr = String(decoding: reqData, as: UTF8.self)
        let respStr = callRaw(requestJSON: reqStr)
        let respData = Data(respStr.utf8)
        let parsed = try JSONDecoder().decode(IPCEnvelopeResponse<T>.self, from: respData)
        if let err = parsed.errorMessage {
            throw NSError(domain: "app.nearlane.ipc", code: parsed.errorCode ?? 500, userInfo: [NSLocalizedDescriptionKey: err])
        }
        guard let value = parsed.data else {
            throw NSError(domain: "app.nearlane.ipc", code: 500, userInfo: [NSLocalizedDescriptionKey: "Missing IPC data payload"])
        }
        return value
    }

    public func callVoid(method: String, params: [String: Any]? = nil) throws {
        var envelope: [String: Any] = ["method": method]
        if let params {
            envelope["params"] = params
        }
        let reqData = try JSONSerialization.data(withJSONObject: envelope)
        let respStr = callRaw(requestJSON: String(decoding: reqData, as: UTF8.self))
        if respStr.contains("\"kind\":\"Error\"") {
            throw NSError(domain: "app.nearlane.ipc", code: 500, userInfo: [NSLocalizedDescriptionKey: respStr])
        }
    }
}

public struct IPCEnvelopeResponse<T: Decodable>: Decodable, Sendable where T: Sendable {
    public let kind: String
    public let data: T?
    public let errorCode: Int?
    public let errorMessage: String?

    enum CodingKeys: String, CodingKey {
        case kind, data
    }

    struct ErrorPayload: Decodable {
        let code: Int
        let message: String
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.kind = try c.decode(String.self, forKey: .kind)
        if kind == "Error" {
            let err = try c.decode(ErrorPayload.self, forKey: .data)
            self.data = nil
            self.errorCode = err.code
            self.errorMessage = err.message
        } else {
            self.data = try c.decodeIfPresent(T.self, forKey: .data)
            self.errorCode = nil
            self.errorMessage = nil
        }
    }
}

public struct DaemonStatusDTO: Decodable, Sendable {
    public let version: String
    public let device_name: String
    public let device_id: String
    public let spki_hash: String
    public let key_storage: String
    public let listen_port: UInt16
    public let visibility: String
    public let fleet_count: Int
    public let discovered_count: Int
    public let pending_guest_count: Int
    public let offline_queue_count: Int
}

public struct DiscoveredPeerDTO: Decodable, Identifiable, Sendable {
    public var id: String { instance_id }
    public let instance_id: String
    public let device_name: String?
    public let is_fleet_hint: Bool
    public let known_spki_hash: String?
    public let addresses: [String]
}

public struct FleetMemberDTO: Decodable, Identifiable, Sendable {
    public var id: String { spki_hash }
    public let spki_hash: String
    public let device_name: String
    public let added_at_ms: Int64
}

public struct PendingGuestOfferDTO: Decodable, Identifiable, Sendable {
    public var id: String { offer_id }
    public let offer_id: String
    public let peer_name: String
    public let peer_spki_hex: String
    public let sas_code: String
    public let total_entries: UInt64
    public let total_bytes: UInt64
    public let top_level_names: [String]
    public let has_executable: Bool
    public let is_pairing_request: Bool?
}

public struct PairingStartedDTO: Decodable, Sendable {
    public let qr_uri: String
    public let spki_hash: String
    public let expires_in_secs: UInt64
}

public struct SendOutcomeDTO: Decodable, Sendable {
    public let transfer_id_hex: String
    public let committed_entries: UInt64
    public let rejected_total: UInt64
    public let skipped_local: UInt64
    public let bytes_sent: UInt64
    public let elapsed_secs: Double
}

public struct HistoryRecordDTO: Decodable, Identifiable, Sendable {
    public var id: String { "\(timestamp_ms)-\(transfer_id_hex)" }
    public let transfer_id_hex: String
    public let direction: String
    public let peer_name: String
    public let trust_mode: String
    public let status: String
    public let total_bytes: UInt64
    public let committed_entries: UInt64
    public let rejected_entries: UInt64
    public let timestamp_ms: Int64
    public let dest_path: String?
}

public struct ReceivedTextDTO: Decodable, Identifiable, Sendable {
    public var id: String { transfer_id_hex }
    public let transfer_id_hex: String
    public let peer_name: String
    public let kind: String
    public let text: String
    public let timestamp_ms: Int64
}

public struct ActiveTransferDTO: Decodable, Identifiable, Sendable {
    public var id: String { transfer_id_hex }
    public let transfer_id_hex: String
    public let direction: String
    public let peer_name: String
    public let item_names: [String]
    public let status: String
    public let bytes_transferred: UInt64
    public let total_bytes: UInt64
    public let entries_completed: UInt64
    public let total_entries: UInt64
    public let speed_bytes_per_sec: UInt64
    public let error_message: String?
    public let updated_at_ms: Int64

    public var isActive: Bool {
        status == "connecting" || status == "waiting_approval" || status == "transferring" || status == "committing"
    }
}

public struct LocalInterfaceDTO: Decodable, Identifiable, Sendable {
    public var id: String { "\(name)-\(ip)" }
    public let name: String
    public let index: UInt32
    public let ip: String
    public let kind: String
    public let is_link_local_v6: Bool
}

public struct DoctorIssueDTO: Decodable, Identifiable, Sendable {
    public var id: String { i18n_key }
    public let i18n_key: String
    public let fix_action: String?
}

public struct LinkDoctorDTO: Decodable, Sendable {
    public let listen_port: UInt16
    public let interfaces: [LocalInterfaceDTO]
    public let discovered_peer_count: Int
    public let issues: [DoctorIssueDTO]
}

/// Display-side spoofing guard mirroring `nearlane-storage::path_rules` (§6.4):
/// escapes Unicode bidi controls while preserving ZWJ emoji sequences.
public func sanitizeDisplayFilename(_ raw: String) -> String {
    var out = ""
    for scalar in raw.unicodeScalars {
        let v = scalar.value
        let isBidi = (0x202A...0x202E).contains(v)
            || (0x2066...0x2069).contains(v)
            || v == 0x200E || v == 0x200F || v == 0x061C
        if isBidi {
            out += String(format: "[U+%04X]", v)
        } else {
            out.unicodeScalars.append(scalar)
        }
    }
    return out
}

public func formatBinaryBytes(_ bytes: UInt64) -> String {
    let f = Double(bytes)
    if f >= 1024 * 1024 * 1024 { return String(format: "%.2f GiB", f / (1024 * 1024 * 1024)) }
    if f >= 1024 * 1024 { return String(format: "%.2f MiB", f / (1024 * 1024)) }
    if f >= 1024 { return String(format: "%.1f KiB", f / 1024) }
    return "\(bytes) B"
}
