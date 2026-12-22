import Foundation

// What the engine tells. Mirrors crates/nearlane-core/src/api.rs, where everything is explained.

struct Snapshot: Decodable, Sendable {
    let revision: UInt64
    let version: String
    let thisDevice: ThisDevice
    let devices: [Device]
    let approvals: [Approval]
    let transfers: [Transfer]
    let texts: [ReceivedText]
    let pairing: Pairing
}

struct ThisDevice: Decodable, Equatable, Sendable {
    struct Address: Decodable, Equatable, Sendable {
        let interface: String
        let ip: String
    }

    let id: String
    let name: String
    let visibility: Visibility
    let receiveDir: String
    let port: Int
    let addresses: [Address]
    let vpnActive: Bool
    let discoveryError: EngineError?
}

enum Visibility: String, Decodable, CaseIterable, Identifiable, Sendable {
    case everyone, fleetOnly = "fleet_only", stealth
    var id: Self { self }
}

struct Device: Decodable, Equatable, Identifiable, Sendable {
    let id: String
    let name: String
    let trusted: Bool
    let online: Bool
    let address: String?
}

struct Approval: Decodable, Equatable, Identifiable, Sendable {
    enum Kind: String, Decodable, Sendable { case files, text, pairing }

    let id: String
    let kind: Kind
    let peerName: String
    /// Empty if the other device is too old to compare one safely. Elsewhere it is nil then.
    let code: String
    let items: [String]
    let entriesTotal: Int
    let bytesTotal: Int64
    let hasExecutable: Bool
    let text: String?
    let expiresAtMs: Int64
}

struct Transfer: Decodable, Equatable, Identifiable, Sendable {
    enum Direction: String, Decodable, Sendable { case send, receive }
    enum Kind: String, Decodable, Sendable { case files, text }
    enum Status: String, Decodable, Sendable {
        case queued, connecting, waiting, transferring, finishing, completed, failed, cancelled
    }

    let id: String
    let direction: Direction
    let kind: Kind
    let peerId: String
    let peerName: String
    let trusted: Bool
    let status: Status
    let error: EngineError?
    let items: [String]
    let entriesDone: Int
    let entriesTotal: Int
    let bytesDone: Int64
    let bytesTotal: Int64
    let bytesPerSec: Int64
    let rejected: Int
    let skipped: Int
    let saved: [String]
    let code: String?
    let canRetry: Bool
    let createdAtMs: Int64
}

struct ReceivedText: Decodable, Equatable, Identifiable, Sendable {
    let id: String
    let peerName: String
    let text: String
}

struct Pairing: Decodable, Equatable, Sendable {
    struct Invitation: Decodable, Equatable, Sendable {
        let uri: String
        let expiresAtMs: Int64
    }

    struct Attempt: Decodable, Equatable, Sendable {
        enum Status: String, Decodable, Sendable { case connecting, comparing, waiting, paired, failed }

        let peerName: String
        let code: String?
        let status: Status
        let error: EngineError?
    }

    let invitation: Invitation?
    let attempt: Attempt?
}

struct EngineError: Error, Decodable, Equatable, Sendable {
    let code: String
    let detail: String

    var words: String { Words.error(code) }
}

extension Date {
    init(milliseconds: Int64) {
        self.init(timeIntervalSince1970: Double(milliseconds) / 1000)
    }
}
