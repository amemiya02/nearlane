import SwiftUI

enum Clipboard {
    @MainActor
    static func copy(_ text: String) {
        #if os(macOS)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
        #else
        UIPasteboard.general.string = text
        #endif
    }

    #if os(macOS)
    /// Files, a picture or text.
    @MainActor
    static func read() -> Draft {
        let board = NSPasteboard.general
        var draft = Draft()
        if let files = board.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL], !files.isEmpty {
            draft.add(files)
        } else if let text = board.string(forType: .string) {
            draft.message = text
        } else if let picture = board.data(forType: .png) ?? board.data(forType: .tiff).flatMap({ NSBitmapImageRep(data: $0)?.representation(using: .png, properties: [:]) }),
                  let file = try? Outgoing.place("\(Date.now.formatted(.iso8601.timeSeparator(.omitted))).png"),
                  (try? picture.write(to: file)) != nil {
            draft.add([file])
        }
        return draft
    }
    #endif
}
