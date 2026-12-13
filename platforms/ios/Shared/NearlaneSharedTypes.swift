import Foundation
import ActivityKit

/// Constants shared across iOS Main App, Share Extension, and Widget Extension (§3.1, §4.2).
public enum NearlaneAppGroup {
    public static let identifier = "group.app.nearlane.shared"
    public static let keychainAccessGroup = "app.nearlane.keys"
    public static let shareDirectMaxBytes: UInt64 = 1024 * 1024 * 1024 // 1 GiB (S1 calibration)
    public static let shareDirectMaxItems: Int = 200

    public static func containerURL() -> URL {
        FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: identifier)
            ?? FileManager.default.temporaryDirectory.appendingPathComponent("nearlane-appgroup", isDirectory: true)
    }

    public static func outboxDirectoryURL() -> URL {
        containerURL().appendingPathComponent("Outbox", isDirectory: true)
    }

    public static func fleetSnapshotURL() -> URL {
        containerURL().appendingPathComponent("fleet_snapshot.json")
    }
}

/// Read-only Fleet snapshot written atomically by Main App and read by Share Extension (§4.2).
/// Share Extension NEVER opens `redb` directly!
public struct FleetSnapshot: Codable, Sendable {
    public let schema_version: Int
    public let local_device_name: String
    public let updated_at_ms: Int64
    public let members: [FleetPeerSnapshot]
}

public struct FleetPeerSnapshot: Codable, Identifiable, Sendable {
    public var id: String { spki_hex }
    public let device_name: String
    public let spki_hex: String
    public let last_known_addrs: [String]
}

/// Independent handoff / direct-send progress file placed in `Outbox/` (§4.2).
public struct ShareOutboxHandoff: Codable, Identifiable, Sendable {
    public var id: String { transfer_id_hex }
    public let transfer_id_hex: String
    public let target_spki_hex: String?
    public let target_device_name: String
    public let staged_relative_paths: [String]
    public let total_bytes: UInt64
    public let completed: Bool
    public let created_at_ms: Int64
}

/// ActivityKit attributes for Foreground-Started Live Activity (§4.2).
public struct NearlaneTransferAttributes: ActivityAttributes, Sendable {
    public struct ContentState: Codable, Hashable, Sendable {
        public var bytesTransferred: UInt64
        public var totalBytes: UInt64
        public var itemsCompleted: Int
        public var totalItems: Int
        public var speedBytesPerSec: UInt64
        public var statusKey: String

        public init(
            bytesTransferred: UInt64,
            totalBytes: UInt64,
            itemsCompleted: Int,
            totalItems: Int,
            speedBytesPerSec: UInt64,
            statusKey: String
        ) {
            self.bytesTransferred = bytesTransferred
            self.totalBytes = totalBytes
            self.itemsCompleted = itemsCompleted
            self.totalItems = totalItems
            self.speedBytesPerSec = speedBytesPerSec
            self.statusKey = statusKey
        }
    }

    public var transferId: String
    public var peerName: String
    public var direction: String

    public init(transferId: String, peerName: String, direction: String) {
        self.transferId = transferId
        self.peerName = peerName
        self.direction = direction
    }
}

/// Evaluate whether Share Extension should send directly in-place or hand off via APFS clone (§4.2).
public func shouldDirectSendInShareExtension(targetReachable: Bool, itemCount: Int, totalBytes: UInt64) -> Bool {
    targetReachable
        && itemCount > 0
        && itemCount <= NearlaneAppGroup.shareDirectMaxItems
        && totalBytes <= NearlaneAppGroup.shareDirectMaxBytes
}
