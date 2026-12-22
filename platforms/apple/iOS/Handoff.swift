import Foundation

/// Where the share extension leaves things for the app, which alone can send them.
enum Handoff {
    private static var folder: URL? {
        FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: "group.app.nearlane.shared")?
            .appending(path: "Shared", directoryHint: .isDirectory)
    }

    /// The file with a shared text. Others keep their names, each in a folder of its own.
    private static let messageName = "nearlane-message.txt"

    static func leave(_ draft: Draft) throws {
        guard let folder else { throw CocoaError(.fileWriteNoPermission) }
        for file in draft.files { try FileManager.default.moveItem(at: file, to: place(in: folder, named: file.lastPathComponent)) }
        if !draft.message.isEmpty {
            try Data(draft.message.utf8).write(to: place(in: folder, named: messageName))
        }
    }

    static func take() -> Draft {
        var draft = Draft()
        guard let folder, let places = try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil) else { return draft }
        for place in places {
            for file in (try? FileManager.default.contentsOfDirectory(at: place, includingPropertiesForKeys: nil)) ?? [] {
                if file.lastPathComponent == messageName {
                    guard let message = try? String(contentsOf: file, encoding: .utf8) else { continue }
                    draft.add(Draft(message: message))
                    try? FileManager.default.removeItem(at: file)
                } else if let copy = try? Outgoing.place(file.lastPathComponent), (try? FileManager.default.moveItem(at: file, to: copy)) != nil {
                    draft.add([copy])
                }
            }
            // Only removes an empty folder. What could not be taken is still there next time.
            rmdir(place.path(percentEncoded: false))
        }
        return draft
    }

    private static func place(in folder: URL, named name: String) throws -> URL {
        let place = folder.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: place, withIntermediateDirectories: true)
        return place.appending(path: name)
    }
}
