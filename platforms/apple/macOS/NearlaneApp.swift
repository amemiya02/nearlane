import ServiceManagement
import SwiftUI

@main
struct NearlaneApp: App {
    @NSApplicationDelegateAdaptor private var delegate: AppDelegate

    var body: some Scene {
        Window(Words.appName, id: "main") {
            MainWindow()
                .environment(delegate.model)
        }
        .defaultSize(width: 820, height: 600)
        .windowResizability(.contentMinSize)
        .commands { AppCommands(model: delegate.model) }

        Settings {
            SettingsWindow()
                .environment(delegate.model)
        }

        MenuBarExtra {
            StatusMenu(model: delegate.model)
        } label: {
            StatusIcon(model: delegate.model, delegate: delegate)
        }
    }
}

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    private let service = Service()
    let model: AppModel
    private var notifier: Notifier?
    /// Opens the window, whatever state it is in.
    var showWindow: () -> Void = {}
    /// The app only gets ready to receive when it opens with the session.
    private(set) var isLoginItem = false

    override init() {
        #if DEBUG
        model = Recording.model(or: service)
        #else
        model = AppModel(engine: service)
        #endif
        super.init()
    }

    func applicationWillFinishLaunching(_ notification: Notification) {
        let event = NSAppleEventManager.shared().currentAppleEvent
        isLoginItem = event?.paramDescriptor(forKeyword: keyAEPropData)?.enumCodeValue == keyAELaunchedAsLogInItem
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        let notifier = Notifier(model: model) { [weak self] files in
            if files.isEmpty { self?.show() } else { NSWorkspace.shared.activateFileViewerSelecting(files) }
        }
        self.notifier = notifier
        model.onChange = { before, _ in notifier.update(before: before) }
        NSApp.servicesProvider = self
        Task { await model.follow() }
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ app: NSApplication) -> Bool { false }

    func applicationWillTerminate(_ notification: Notification) {
        service.stop()
    }

    /// Files dropped on the icon in the Dock, and links.
    func application(_ application: NSApplication, open urls: [URL]) {
        model.open(urls)
        show()
    }

    /// “Send with Nearlane” in the Services menu.
    @objc func handleServicesSend(_ board: NSPasteboard, userData: String, error: AutoreleasingUnsafeMutablePointer<NSString>) {
        model.open(board.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL] ?? [])
        show()
    }

    private func show() {
        showWindow()
        NSApp.activate()
    }
}

private struct AppCommands: Commands {
    @Environment(\.openWindow) private var openWindow
    let model: AppModel

    var body: some Commands {
        CommandGroup(replacing: .newItem) {
            Button(Words.composeAddFiles) {
                openWindow(id: "main")
                model.picksFiles = true
            }
            .keyboardShortcut("o")
            Button(Words.pairTitle) {
                openWindow(id: "main")
                model.openPairing()
            }
            .keyboardShortcut("n")
        }
        CommandGroup(after: .newItem) {
            Divider()
            Button(Words.actionShowReceived) { model.showReceived() }
                .keyboardShortcut("r", modifiers: [.command, .shift])
            Button(Words.actionClearFinished) { model.clearFinished() }
                .keyboardShortcut("k")
                .disabled(!model.hasFinished)
        }
    }
}

extension AppModel {
    func showReceived() {
        guard let folder = thisDevice?.receiveDir else { return }
        NSWorkspace.shared.open(URL(filePath: folder, directoryHint: .isDirectory))
    }
}

/// Shows at a glance whether something is going on.
private struct StatusIcon: View {
    @Environment(\.openWindow) private var openWindow
    let model: AppModel
    let delegate: AppDelegate

    var body: some View {
        HStack {
            Image(nsImage: Self.mark)
            if !model.approvals.isEmpty {
                Text(verbatim: "\(model.approvals.count)")
            } else if model.runningCount > 0 {
                Image(systemName: "arrow.up.arrow.down")
            }
        }
        .accessibilityLabel(Words.appName)
        .onAppear { delegate.showWindow = { openWindow(id: "main") } }
    }

    private static let mark: NSImage = {
        let image = NSImage(size: NSSize(width: 18, height: 18), flipped: true) { rect in
            NSColor.black.setFill()
            NSBezierPath(cgPath: BrandMark().path(in: rect).cgPath).fill()
            return true
        }
        image.isTemplate = true
        return image
    }()
}

private struct StatusMenu: View {
    @Environment(\.openWindow) private var openWindow
    let model: AppModel

    var body: some View {
        if model.connection != .running {
            Text(Words.problemEngine)
        } else if let device = model.thisDevice {
            Text(device.addresses.isEmpty ? Words.problemNetwork : Words.notifyReady)
        }
        ForEach(model.approvals) { approval in
            Button(approval.title, action: show)
        }
        Divider()
        Button(Words.actionOpen, action: show)
        Button(Words.actionShowReceived) { model.showReceived() }
        SettingsLink { Text(Words.actionSettings) }
        Divider()
        Button(Words.actionQuit) { NSApp.terminate(nil) }
    }

    private func show() {
        openWindow(id: "main")
        NSApp.activate()
    }
}

private struct SettingsWindow: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if let device = model.thisDevice {
            SettingsForm(device: device)
                .frame(width: 480)
                .fixedSize(horizontal: false, vertical: true)
        } else {
            ProblemList().padding().frame(width: 480)
        }
    }
}

/// Whether the app opens with the session. The system keeps this setting, so there is no copy of it.
struct LoginToggle: View {
    @State private var isOn = SMAppService.mainApp.status == .enabled

    var body: some View {
        Toggle(isOn: $isOn) {
            Text(Words.settingsLogin)
            Text(Words.settingsLoginHint)
        }
        .onChange(of: isOn) { _, isOn in
            do {
                if isOn { try SMAppService.mainApp.register() } else { try SMAppService.mainApp.unregister() }
            } catch {
                SMAppService.openSystemSettingsLoginItems()
            }
            self.isOn = SMAppService.mainApp.status == .enabled
        }
    }
}
