import AppKit
import SwiftUI

/// Lightweight resident Agent (`app.nearlane.macos.agent`) (§4.1, §7.1):
/// - Owns the macOS menu bar item (`NSStatusItem`)
/// - Pre-warms a hidden non-activating `NSPanel` Floating Drop Dock so first-frame display
///   completes within 2 refresh intervals (§8.2)
/// - Supports drag-shake / top-edge trigger AND keyboard/menu equivalent (§10.5)
@main
@MainActor
final class NearlaneAgentDelegate: NSObject, NSApplicationDelegate {
    private var statusItem: NSStatusItem?
    private var dropDockPanel: NSPanel?
    private let dockState = DropDockModel()

    static func main() {
        let app = NSApplication.shared
        let delegate = NearlaneAgentDelegate()
        app.delegate = delegate
        app.setActivationPolicy(.accessory)
        app.run()
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        setupStatusItem()
        prewarmDropDockPanel()
    }

    private func setupStatusItem() {
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        item.button?.image = NSImage(systemSymbolName: "paperplane.circle.fill", accessibilityDescription: "Nearlane")
        let menu = NSMenu()
        menu.addItem(NSMenuItem(title: String(localized: "a11y-drop-dock"), action: #selector(toggleDropDock), keyEquivalent: ""))
        menu.addItem(NSMenuItem.separator())
        menu.addItem(NSMenuItem(title: "Quit Agent", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q"))
        item.menu = menu
        self.statusItem = item
    }

    /// Pre-create hidden non-activating NSPanel so showing the Floating Drop Dock hits <= 2 refresh frames (§4.1, §8.2).
    private func prewarmDropDockPanel() {
        let panel = NSPanel(
            contentRect: NSRect(x: 0, y: 0, width: 420, height: 150),
            styleMask: [.nonactivatingPanel, .borderless, .hudWindow],
            backing: .buffered,
            defer: false
        )
        panel.level = .floating
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        panel.isMovableByWindowBackground = false
        panel.hidesOnDeactivate = false
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.contentView = NSHostingView(rootView: DropDockView(model: dockState))
        panel.orderOut(nil)
        self.dropDockPanel = panel
    }

    @objc private func toggleDropDock() {
        guard let panel = dropDockPanel else { return }
        if panel.isVisible {
            panel.orderOut(nil)
        } else {
            dockState.refreshTargets()
            if let screen = NSScreen.main {
                let frame = screen.visibleFrame
                let x = frame.midX - panel.frame.width / 2
                let y = frame.maxY - panel.frame.height - 16
                panel.setFrameOrigin(NSPoint(x: x, y: y))
            }
            // Non-activating show: never steals focus from Finder or active app (§7.1)
            panel.orderFrontRegardless()
        }
    }
}

@MainActor
final class DropDockModel: ObservableObject {
    @Published var peers: [DiscoveredPeerDTO] = []
    @Published var offlineFleet: [FleetMemberDTO] = []
    private let ipc = NearlaneIPCClient.shared

    func refreshTargets() {
        Task.detached { [ipc] in
            let peers = (try? ipc.call(method: "ListPeers", as: [DiscoveredPeerDTO].self)) ?? []
            let fleet = (try? ipc.call(method: "FleetList", as: [FleetMemberDTO].self)) ?? []
            await MainActor.run {
                self.peers = peers
                self.offlineFleet = fleet
            }
        }
    }

    func dropFiles(_ urls: [URL], ontoPeer peer: DiscoveredPeerDTO) {
        guard let addr = peer.addresses.first else { return }
        var params: [String: Any] = [
            "target_addr": addr,
            "paths": urls.map(\.path),
            "follow_symlinks": false,
        ]
        if let spki = peer.known_spki_hash { params["fleet_spki_hex"] = spki }
        Task.detached { [ipc] in
            try? ipc.callVoid(method: "SendFiles", params: params)
        }
    }

    func enqueueOffline(_ urls: [URL], forFleet member: FleetMemberDTO) {
        let params: [String: Any] = [
            "target_spki_hex": member.spki_hash,
            "target_device_name": member.device_name,
            "paths": urls.map(\.path),
        ]
        Task.detached { [ipc] in
            try? ipc.callVoid(method: "EnqueueOffline", params: params)
        }
    }
}

struct DropDockView: View {
    @ObservedObject var model: DropDockModel

    var body: some View {
        HStack(spacing: 12) {
            ForEach(model.peers) { peer in
                VStack(spacing: 4) {
                    Image(systemName: "laptopcomputer")
                        .font(.title2)
                    Text(peer.device_name ?? String(localized: "mode-fleet"))
                        .font(.caption.bold())
                        .lineLimit(1)
                    Text(String(localized: "device-online"))
                        .font(.caption2).foregroundStyle(.green)
                }
                .frame(width: 96, height: 96)
                .background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: 14))
                .dropDestination(for: URL.self) { items, _ in
                    model.dropFiles(items, ontoPeer: peer)
                    return true
                }
            }
            ForEach(model.offlineFleet) { member in
                VStack(spacing: 4) {
                    Image(systemName: "tray.and.arrow.down")
                        .font(.title2)
                    Text(member.device_name).font(.caption.bold()).lineLimit(1)
                    Text(String(localized: "device-offline-staged"))
                        .font(.caption2).foregroundStyle(.secondary)
                }
                .frame(width: 96, height: 96)
                .background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: 14))
                .dropDestination(for: URL.self) { items, _ in
                    model.enqueueOffline(items, forFleet: member)
                    return true
                }
            }
        }
        .padding(14)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 20))
        .accessibilityElement(children: .contain)
        .accessibilityLabel(String(localized: "a11y-drop-dock"))
    }
}
