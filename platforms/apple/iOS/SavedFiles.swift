import QuickLook
import SwiftUI

struct SavedFilesButton: View {
    let files: [URL]
    @State private var preview: URL?

    var body: some View {
        Button(Words.actionOpen, systemImage: "eye") { preview = files.first }
            .quickLookPreview($preview, in: files)
    }
}

struct SavedFilesMenu: View {
    let files: [URL]

    var body: some View {
        ShareLink(items: files) { Label(Words.actionShare, systemImage: "square.and.arrow.up") }
        Button(Words.actionShowInFolder, systemImage: "folder") {
            // The Files app opens paths with this scheme.
            guard var url = files.first.flatMap({ URLComponents(url: $0.deletingLastPathComponent(), resolvingAgainstBaseURL: false) }) else { return }
            url.scheme = "shareddocuments"
            if let url = url.url { UIApplication.shared.open(url) }
        }
    }
}
