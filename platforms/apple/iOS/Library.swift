import Foundation

/// The engine as a library inside the app. iOS does not let it run on its own.
final class Library: Engine {
    private let deviceName: String

    init(deviceName: String) {
        self.deviceName = deviceName
    }

    /// Visible in the Files app.
    static let receivedFolder = URL.documentsDirectory.appending(path: "Nearlane", directoryHint: .isDirectory)

    /// iOS moves the app's folders with every update, so stored paths become outdated.
    static func current(_ path: String) -> URL {
        guard let inside = path.range(of: "/Documents/Nearlane/") else { return URL(filePath: path) }
        return receivedFolder.appending(path: path[inside.upperBound...])
    }

    func prepare() async throws {
        let data = URL.applicationSupportDirectory.appending(path: "Nearlane", directoryHint: .isDirectory)
        let config = try JSONEncoder().encode([
            "data_dir": data.path(percentEncoded: false),
            "receive_dir": Self.receivedFolder.path(percentEncoded: false),
            "device_name": deviceName,
        ])
        let reply = try await blocking { try Self.take(nearlane_start(String(decoding: config, as: UTF8.self))) }
        struct Failure: Decodable { let error: EngineError? }
        if let error = try JSONDecoder().decode(Failure.self, from: reply).error { throw error }
    }

    func exchange(_ request: Data) async throws -> Data {
        try await blocking { try Self.take(nearlane_call(String(decoding: request, as: UTF8.self))) }
    }

    /// Returns once everything is stored and the network is free.
    func stop() async {
        try? await blocking { nearlane_stop() }
    }

    private static func take(_ reply: UnsafeMutablePointer<CChar>?) throws -> Data {
        guard let reply else { throw EngineError(code: "internal", detail: "no reply") }
        defer { nearlane_free_string(reply) }
        return Data(bytes: reply, count: strlen(reply))
    }
}

extension AppModel {
    /// Sends files again that the engine cannot find because iOS has moved them.
    func sendMovedFiles() {
        for transfer in transfers where transfer.error?.code == "source_unreadable" {
            guard let files = Outgoing.shared.takeMoved(from: transfer.id) else { continue }
            send(Draft(files: files), to: transfer.peerId)
            dismiss(transfer)
        }
    }
}
