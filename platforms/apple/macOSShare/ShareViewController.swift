import AppKit

/// Passes shared files on to the app, which asks for the device.
final class ShareViewController: NSViewController {
    override func loadView() {
        view = NSView()
    }

    override func viewDidAppear() {
        super.viewDidAppear()
        Outgoing.removeOld()
        let items = extensionContext?.inputItems as? [NSExtensionItem] ?? []
        let providers = items.flatMap { $0.attachments ?? [] }
        Task {
            let draft = await NSItemProvider.draft(from: providers)
            // The app contains this extension in Contents/PlugIns.
            let app = Bundle.main.bundleURL.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            do {
                guard !draft.files.isEmpty else { throw CocoaError(.fileReadUnknown) }
                _ = try await NSWorkspace.shared.open(draft.files, withApplicationAt: app, configuration: NSWorkspace.OpenConfiguration())
                if draft.isIncomplete { throw CocoaError(.fileReadUnknown) }
                extensionContext?.completeRequest(returningItems: nil)
            } catch {
                extensionContext?.cancelRequest(withError: error)
            }
        }
    }
}
