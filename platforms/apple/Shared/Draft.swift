import SwiftUI
import UniformTypeIdentifiers

/// What the user is about to send.
struct Draft: Equatable {
    var files: [URL] = []
    var message = ""
    /// Whether something was left out because it could not be read.
    var isIncomplete = false

    var trimmedMessage: String { message.trimmingCharacters(in: .whitespacesAndNewlines) }
    var isEmpty: Bool { files.isEmpty && trimmedMessage.isEmpty }

    mutating func add(_ urls: [URL]) {
        for url in urls where url.isFileURL && !files.contains(url) { files.append(url) }
    }

    mutating func add(_ other: Draft) {
        add(other.files)
        if !other.message.isEmpty { message += (message.isEmpty ? "" : "\n") + other.message }
    }
}

extension NSItemProvider {
    /// Files, pictures or text from the clipboard, a drop or another app.
    @MainActor
    static func draft(from providers: [NSItemProvider]) async -> Draft {
        var draft = Draft()
        for provider in providers {
            if provider.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier),
               let url = await provider.fileURL() {
                draft.add([url])
            } else if provider.canLoadObject(ofClass: String.self), !provider.hasItemConformingToTypeIdentifier(UTType.image.identifier),
                      let text = await provider.text() {
                draft.add(Draft(message: text))
            } else if let url = await provider.copiedFile() {
                draft.add([url])
            } else {
                draft.isIncomplete = true
            }
        }
        return draft
    }

    @MainActor private func fileURL() async -> URL? {
        await withCheckedContinuation { continuation in
            _ = loadObject(ofClass: URL.self) { url, _ in
                #if os(iOS)
                // Access ends with this call.
                continuation.resume(returning: url.flatMap { try? Outgoing.copy($0) })
                #else
                continuation.resume(returning: url)
                #endif
            }
        }
    }

    @MainActor private func text() async -> String? {
        await withCheckedContinuation { continuation in
            _ = loadObject(ofClass: String.self) { text, _ in continuation.resume(returning: text) }
        }
    }

    @MainActor private func copiedFile() async -> URL? {
        await withCheckedContinuation { continuation in
            loadFileRepresentation(forTypeIdentifier: UTType.item.identifier) { url, _ in
                continuation.resume(returning: url.flatMap { try? Outgoing.copy($0) })
            }
        }
    }
}
