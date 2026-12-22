import CoreTransferable
import SwiftUI
import UniformTypeIdentifiers

/// Copies of things that are not files of their own, such as photos or a pasted picture. They stay
/// until their transfer is done, even across restarts, so that it can be repeated.
@MainActor
final class Outgoing {
    static let shared = Outgoing()

    /// Each program has its own, so that none removes what another one still needs.
    nonisolated private static let folder = URL.applicationSupportDirectory
        .appending(path: Bundle.main.bundleIdentifier ?? "Nearlane")
        .appending(path: "Outgoing", directoryHint: .isDirectory)
    private static let key = "outgoing"

    /// The copies that a transfer needs, where they were when it started.
    private var used = UserDefaults.standard.dictionary(forKey: key) as? [Transfer.ID: [String]] ?? [:]
    private var isFirst = true

    /// Where to put a new file with this name.
    nonisolated static func place(_ name: String) throws -> URL {
        let place = folder.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: place, withIntermediateDirectories: true)
        return place.appending(path: name)
    }

    nonisolated static func copy(_ file: URL) throws -> URL {
        let copy = try place(file.lastPathComponent)
        let isScoped = file.startAccessingSecurityScopedResource()
        defer { if isScoped { file.stopAccessingSecurityScopedResource() } }
        try FileManager.default.copyItem(at: file, to: copy)
        return copy
    }

    func transfer(_ id: Transfer.ID, uses files: [URL]) {
        let copies = files.filter(Self.isCopy)
        guard !copies.isEmpty else { return }
        used[id] = copies.map { $0.path(percentEncoded: false) }
        save()
    }

    /// The copies of a transfer, if iOS has moved them, as it can with every update of the app. The
    /// engine still looks at the old place, so they are for a new transfer and this one forgets them.
    func takeMoved(from id: Transfer.ID) -> [URL]? {
        let folder = Self.folder.path(percentEncoded: false)
        guard let paths = used[id], !paths.allSatisfy({ $0.hasPrefix(folder) }) else { return nil }
        used[id] = nil
        save()
        return paths.map(Self.current)
    }

    /// Removes a copy that was not sent after all.
    func discard(_ file: URL) {
        if Self.isCopy(file) { Self.remove(file) }
    }

    /// Removes copies that were never sent before the app ended. Those in a draft look the same.
    func removeLeftovers() {
        let needed = Set(used.values.joined().map { Self.current($0).deletingLastPathComponent().lastPathComponent })
        let all = (try? FileManager.default.contentsOfDirectory(atPath: Self.folder.path(percentEncoded: false))) ?? []
        for name in all where !needed.contains(name) {
            try? FileManager.default.removeItem(at: Self.folder.appending(path: name))
        }
    }

    /// For the share extensions, which never learn when their copies have been sent. The
    /// engine gives up on a transfer after a week, so nobody waits for them after two.
    static func removeOld() {
        let places = (try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: [.creationDateKey])) ?? []
        for place in places {
            guard let created = try? place.resourceValues(forKeys: [.creationDateKey]).creationDate else { continue }
            if created < .now.addingTimeInterval(-14 * 24 * 3600) { try? FileManager.default.removeItem(at: place) }
        }
    }

    func clean(before: [Transfer], after: [Transfer]) {
        let left = Dictionary(uniqueKeysWithValues: after.map { ($0.id, $0) })
        var done = Set(before.map(\.id)).subtracting(left.keys)
        done.formUnion(after.lazy.filter { $0.status == .completed || ($0.isOver && !$0.canRetry) }.map(\.id))
        if isFirst { done.formUnion(Set(used.keys).subtracting(left.keys)) }
        isFirst = false
        let paths = done.compactMap { used.removeValue(forKey: $0) }.joined()
        guard !paths.isEmpty else { return }
        for path in paths { Self.remove(Self.current(path)) }
        save()
    }

    private func save() {
        UserDefaults.standard.set(used, forKey: Self.key)
    }

    private static func isCopy(_ file: URL) -> Bool {
        file.deletingLastPathComponent().deletingLastPathComponent().standardizedFileURL == folder.standardizedFileURL
    }

    /// Each copy has a folder of its own, which is all that stays the same when iOS moves them.
    private static func current(_ path: String) -> URL {
        URL(filePath: path).pathComponents.suffix(2).reduce(folder) { $0.appending(path: $1) }
    }

    private static func remove(_ copy: URL) {
        try? FileManager.default.removeItem(at: copy.deletingLastPathComponent())
    }
}

/// Anything that another app hands over, as a file.
struct PickedFile: Transferable {
    let url: URL

    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(importedContentType: .item) { received in
            PickedFile(url: try Outgoing.copy(received.file))
        }
    }
}
