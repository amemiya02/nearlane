import SwiftUI

/// What to show right away, for pictures: "pairing", "settings", "activity" or "device".
enum Launch {
    #if DEBUG
    static let screen = ProcessInfo.processInfo.environment["NEARLANE_OPEN"]
    /// Then nothing may cover the interface.
    static let isRecording = ProcessInfo.processInfo.environment["NEARLANE_FIXTURE"] != nil
    #else
    static let screen: String? = nil
    static let isRecording = false
    #endif
}

#if DEBUG
/// Shows a snapshot from tests/ui-states instead of a running engine, to look at every state of the
/// interface. `NEARLANE_DARK` changes the appearance.
struct Recording: Engine {
    let file: String

    init?() {
        guard let file = ProcessInfo.processInfo.environment["NEARLANE_FIXTURE"] else { return nil }
        self.file = file
    }

    @MainActor
    static func model(or engine: any Engine) -> AppModel {
        guard let recording = Recording() else { return AppModel(engine: engine) }
        let model = AppModel(engine: recording)
        model.showsPairing = Launch.screen == "pairing"
        #if os(macOS)
        if ProcessInfo.processInfo.environment["NEARLANE_DARK"] != nil { NSApplication.shared.appearance = NSAppearance(named: .darkAqua) }
        #endif
        return model
    }

    func prepare() async throws {}

    func exchange(_ request: Data) async throws -> Data {
        let method = try JSONSerialization.jsonObject(with: request) as? [String: Any]
        switch method?["method"] as? String {
        case "snapshot":
            return try Data("{\"ok\":".utf8) + Data(contentsOf: URL(filePath: file)) + Data("}".utf8)
        case "wait":
            try await Task.sleep(for: .seconds(3600))
            return Data("{\"ok\":null}".utf8)
        default:
            return Data("{\"ok\":null}".utf8)
        }
    }
}
#endif
