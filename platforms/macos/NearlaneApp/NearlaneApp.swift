import SwiftUI
import CoreImage.CIFilterBuiltins
import ServiceManagement
import AppKit
import UniformTypeIdentifiers

// MARK: - Brand Tokens & Bilingual Helpers

private extension Color {
    static let nearlaneVermilion = Color(red: 217.0 / 255.0, green: 59.0 / 255.0, blue: 24.0 / 255.0)
    static let nearlaneVermilionLight = Color(red: 240.0 / 255.0, green: 84.0 / 255.0, blue: 50.0 / 255.0)
}

private var isZhHans: Bool {
    Locale.preferredLanguages.first?.lowercased().hasPrefix("zh") == true
}

private func tr(_ en: String, _ zh: String) -> String {
    isZhHans ? zh : en
}

/// Canonical Near Dock vector mark (17-anchor C1-tangent bridge, normalized to 256x256).
struct NearDockMark: Shape {
    func path(in rect: CGRect) -> Path {
        let s = min(rect.width, rect.height) / 256.0
        let ox = rect.minX + (rect.width - 256.0 * s) / 2.0
        let oy = rect.minY + (rect.height - 256.0 * s) / 2.0
        func pt(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
            CGPoint(x: ox + x * s, y: oy + y * s)
        }
        var p = Path()
        p.move(to: pt(46, 124))
        p.addLine(to: pt(98, 124))
        p.addArc(center: pt(98, 98), radius: 26 * s, startAngle: .degrees(90), endAngle: .degrees(0), clockwise: true)
        p.addLine(to: pt(124, 46))
        p.addArc(center: pt(144, 46), radius: 20 * s, startAngle: .degrees(180), endAngle: .degrees(270), clockwise: false)
        p.addLine(to: pt(210, 26))
        p.addArc(center: pt(210, 46), radius: 20 * s, startAngle: .degrees(270), endAngle: .degrees(0), clockwise: false)
        p.addLine(to: pt(230, 112))
        p.addArc(center: pt(210, 112), radius: 20 * s, startAngle: .degrees(0), endAngle: .degrees(90), clockwise: false)
        p.addLine(to: pt(158, 132))
        p.addArc(center: pt(158, 158), radius: 26 * s, startAngle: .degrees(270), endAngle: .degrees(180), clockwise: true)
        p.addLine(to: pt(132, 210))
        p.addArc(center: pt(112, 210), radius: 20 * s, startAngle: .degrees(0), endAngle: .degrees(90), clockwise: false)
        p.addLine(to: pt(46, 230))
        p.addArc(center: pt(46, 210), radius: 20 * s, startAngle: .degrees(90), endAngle: .degrees(180), clockwise: false)
        p.addLine(to: pt(26, 144))
        p.addArc(center: pt(46, 144), radius: 20 * s, startAngle: .degrees(180), endAngle: .degrees(270), clockwise: false)
        p.closeSubpath()
        return p
    }
}

/// Template menu-bar NSImage drawn from the canonical Near Dock mark (18x18 pt).
@MainActor
private func makeMenuBarNearDockImage() -> NSImage {
    let size = NSSize(width: 18, height: 18)
    let img = NSImage(size: size, flipped: true) { rect in
        let inset = rect.insetBy(dx: 1.5, dy: 1.5)
        let cgPath = NearDockMark().path(in: inset).cgPath
        guard let ctx = NSGraphicsContext.current?.cgContext else { return false }
        ctx.addPath(cgPath)
        ctx.setFillColor(NSColor.black.cgColor)
        ctx.fillPath()
        return true
    }
    img.isTemplate = true
    return img
}

// MARK: - App Entry & Menu Bar + Floating Drop Dock Controller

@MainActor
final class NearlaneAppDelegate: NSObject, NSApplicationDelegate {
    let model = NearlaneViewModel()
    private var statusItem: NSStatusItem?
    private var dropDockPanel: NSPanel?

    func applicationDidFinishLaunching(_ notification: Notification) {
        setupStatusItem()
        prewarmDropDockPanel()
        model.startLifecycle()
    }

    func applicationWillTerminate(_ notification: Notification) {
        model.stopManagedDaemonIfOwned()
    }

    private func setupStatusItem() {
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        item.button?.image = makeMenuBarNearDockImage()
        item.button?.toolTip = "Nearlane"
        let menu = NSMenu()
        let openItem = NSMenuItem(
            title: tr("Open Nearlane", "打开 Nearlane"),
            action: #selector(openMainWindow),
            keyEquivalent: ""
        )
        openItem.target = self
        menu.addItem(openItem)

        let dockItem = NSMenuItem(
            title: tr("Toggle Floating Drop Dock", "显示 / 隐藏悬浮舱"),
            action: #selector(toggleDropDock),
            keyEquivalent: "d"
        )
        dockItem.keyEquivalentModifierMask = [.command, .shift]
        dockItem.target = self
        menu.addItem(dockItem)

        menu.addItem(NSMenuItem.separator())

        let recvItem = NSMenuItem(
            title: tr("Open Received Folder", "在 Finder 中打开接收目录"),
            action: #selector(openReceiveFolder),
            keyEquivalent: ""
        )
        recvItem.target = self
        menu.addItem(recvItem)

        let restartItem = NSMenuItem(
            title: tr("Restart Local Daemon", "重启后台引擎"),
            action: #selector(restartDaemon),
            keyEquivalent: ""
        )
        restartItem.target = self
        menu.addItem(restartItem)

        menu.addItem(NSMenuItem.separator())
        menu.addItem(NSMenuItem(title: tr("Quit Nearlane", "退出 Nearlane"), action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q"))
        item.menu = menu
        self.statusItem = item
    }

    private func prewarmDropDockPanel() {
        let panel = NSPanel(
            contentRect: NSRect(x: 0, y: 0, width: 460, height: 156),
            styleMask: [.nonactivatingPanel, .borderless, .hudWindow],
            backing: .buffered,
            defer: false
        )
        panel.level = .floating
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        panel.isMovableByWindowBackground = true
        panel.hidesOnDeactivate = false
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.contentView = NSHostingView(rootView: FloatingDropDockView(model: model) { [weak panel] in
            panel?.orderOut(nil)
        })
        panel.orderOut(nil)
        self.dropDockPanel = panel
    }

    @objc func openMainWindow() {
        NSApp.activate(ignoringOtherApps: true)
        NSApp.windows.first(where: { !($0 is NSPanel) })?.makeKeyAndOrderFront(nil)
    }

    @objc func toggleDropDock() {
        guard let panel = dropDockPanel else { return }
        if panel.isVisible {
            panel.orderOut(nil)
        } else {
            model.refreshAll()
            if let screen = NSScreen.main {
                let frame = screen.visibleFrame
                let x = frame.midX - panel.frame.width / 2
                let y = frame.maxY - panel.frame.height - 16
                panel.setFrameOrigin(NSPoint(x: x, y: y))
            }
            panel.orderFrontRegardless()
        }
    }

    @objc func openReceiveFolder() {
        model.openReceiveDirectory()
    }

    @objc func restartDaemon() {
        model.restartDaemon()
    }
}

@main
struct NearlaneMacApp: App {
    @NSApplicationDelegateAdaptor(NearlaneAppDelegate.self) private var delegate

    var body: some Scene {
        WindowGroup {
            MainDashboardView(model: delegate.model) {
                delegate.toggleDropDock()
            }
            .frame(minWidth: 840, minHeight: 580)
            .tint(Color.nearlaneVermilion)
        }
        .commands {
            CommandGroup(replacing: .appSettings) {
                Button(tr("Export Diagnostics Bundle", "导出诊断包")) {
                    delegate.model.exportDiagnostics()
                }
            }
        }
    }
}

// MARK: - ViewModel & Automatic Daemon Lifecycle

enum SidebarSection: Hashable {
    case devices, guestOffers, pairing, history, doctor, settings
}

enum BannerKind {
    case info, success, warning, error
}

enum StagedSendPayload: Equatable {
    case file(URL, isTemporary: Bool)
    case folder(URL)
    case text(String, isClipboard: Bool)
}

struct StagedSendItem: Identifiable, Equatable {
    let id = UUID()
    let payload: StagedSendPayload

    var title: String {
        switch payload {
        case .file(let url, _):
            return sanitizeDisplayFilename(url.lastPathComponent)
        case .folder(let url):
            return sanitizeDisplayFilename(url.lastPathComponent)
        case .text(let body, let isClip):
            let singleLine = body
                .replacingOccurrences(of: "\n", with: " ")
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let preview = singleLine.count > 44 ? String(singleLine.prefix(44)) + "…" : singleLine
            return isClip ? tr("Clipboard: \(preview)", "剪贴板：\(preview)") : preview
        }
    }

    var badge: String {
        switch payload {
        case .file(_, let isTemp):
            return isTemp ? tr("Clip Image", "剪贴板图片") : tr("File", "文件")
        case .folder:
            return tr("Folder", "文件夹")
        case .text(_, let isClip):
            return isClip ? tr("Clipboard", "剪贴板") : tr("Text", "文本")
        }
    }

    var iconName: String {
        switch payload {
        case .file(_, let isTemp):
            return isTemp ? "photo" : "doc.fill"
        case .folder:
            return "folder.fill"
        case .text(_, let isClip):
            return isClip ? "clipboard.fill" : "text.alignleft"
        }
    }
}

@MainActor
final class NearlaneViewModel: ObservableObject {
    @Published var status: DaemonStatusDTO?
    @Published var peers: [DiscoveredPeerDTO] = []
    @Published var fleet: [FleetMemberDTO] = []
    @Published var guestOffers: [PendingGuestOfferDTO] = []
    @Published var history: [HistoryRecordDTO] = []
    @Published var recentTexts: [ReceivedTextDTO] = []
    @Published var activeTransfers: [ActiveTransferDTO] = []
    @Published var stagedItems: [StagedSendItem] = []
    @Published var doctor: LinkDoctorDTO?
    @Published var pairing: PairingStartedDTO?
    @Published var joinQRInput: String = ""
    @Published var joinAddrOverride: String = ""
    @Published var manualTargetAddr: String = ""
    @Published var textToSend: String = ""
    @Published var bannerMessage: String?
    @Published var bannerKind: BannerKind = .info
    @Published var isStartingDaemon: Bool = false
    @Published var isSending: Bool = false
    @Published var launchAtLogin: Bool = false
    @Published var isCheckingUpdate: Bool = false
    @Published var updateStatusText: String?
    @Published var updateHasNewer: Bool = false
    @Published var updateDownloadURL: URL?
    @Published var updateReleaseURL: URL = URL(string: "https://github.com/amemiya02/nearlane/releases/latest")!

    var currentAppVersion: String {
        (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String) ?? status?.version ?? "0.1.4"
    }

    private let ipc = NearlaneIPCClient.shared
    private var managedDaemon: Process?
    private var pollTask: Task<Void, Never>?
    private var bannerAutoClearTask: Task<Void, Never>?
    private var lifecycleStarted = false
    private var hasCompletedInitialPoll = false
    private var notifiedTransferStates: [String: String] = [:]

    var receiveDirectoryURL: URL {
        FileManager.default.urls(for: .downloadsDirectory, in: .userDomainMask).first?
            .appendingPathComponent("Nearlane", isDirectory: true)
            ?? FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Downloads/Nearlane", isDirectory: true)
    }

    var primaryLanAddress: String? {
        guard let port = status?.listen_port else { return nil }
        if let iface = doctor?.interfaces.first(where: { !$0.is_link_local_v6 }) ?? doctor?.interfaces.first {
            if iface.ip.contains(":") {
                return "[\(iface.ip)]:\(port)"
            }
            return "\(iface.ip):\(port)"
        }
        return "127.0.0.1:\(port)"
    }

    func startLifecycle() {
        guard !lifecycleStarted else { return }
        lifecycleStarted = true
        ensureDaemonAndConnect()
        pollTask = Task { [weak self] in
            while !Task.isCancelled {
                let fast = self?.activeTransfers.contains(where: \.isActive) == true || self?.isSending == true
                try? await Task.sleep(for: fast ? .milliseconds(500) : .seconds(2))
                guard let self else { break }
                if !self.isStartingDaemon {
                    self.refreshAll(silentDisconnect: false)
                }
            }
        }
    }

    func stopManagedDaemonIfOwned() {
        pollTask?.cancel()
        pollTask = nil
        if let proc = managedDaemon, proc.isRunning {
            proc.terminate()
        }
        managedDaemon = nil
    }

    private func locateNearlanedBinary() -> URL? {
        let fm = FileManager.default
        var candidates: [URL] = []
        if let execDir = Bundle.main.executableURL?.deletingLastPathComponent() {
            candidates.append(execDir.appendingPathComponent("nearlaned"))
        }
        candidates.append(URL(fileURLWithPath: "/Applications/Nearlane.app/Contents/MacOS/nearlaned"))
        candidates.append(URL(fileURLWithPath: "/opt/homebrew/bin/nearlaned"))
        candidates.append(URL(fileURLWithPath: "/usr/local/bin/nearlaned"))
        for url in candidates where fm.isExecutableFile(atPath: url.path) {
            return url
        }
        return nil
    }

    func ensureDaemonAndConnect() {
        isStartingDaemon = true
        bannerMessage = nil

        let ipc = self.ipc
        let binURL = locateNearlanedBinary()
        let endpoint = ipc.defaultEndpoint()
        let deviceName = Host.current().localizedName ?? ProcessInfo.processInfo.hostName

        Task {
            // 1. Check if nearlaned is already running
            let alreadyUp = await Task.detached {
                (try? ipc.call(method: "Status", as: DaemonStatusDTO.self)) != nil
            }.value

            if alreadyUp {
                self.isStartingDaemon = false
                self.refreshAll()
                return
            }

            // 2. Spawn bundled nearlaned automatically
            guard let binURL else {
                self.isStartingDaemon = false
                self.setBanner(
                    tr("Could not locate bundled nearlaned binary.", "未找到内置的 nearlaned 引擎二进制文件，请重新安装 Nearlane.app。"),
                    kind: .error
                )
                return
            }

            do {
                let proc = try spawnDaemon(binary: binURL, endpoint: endpoint, deviceName: deviceName)
                self.managedDaemon = proc
            } catch {
                self.isStartingDaemon = false
                self.setBanner(
                    tr("Failed to start local daemon: \(error.localizedDescription)", "启动本地引擎失败：\(error.localizedDescription)"),
                    kind: .error
                )
                return
            }

            // 3. Wait up to 4.5s for IPC socket readiness
            for _ in 0..<30 {
                try? await Task.sleep(for: .milliseconds(150))
                let ok = await Task.detached {
                    (try? ipc.call(method: "Status", as: DaemonStatusDTO.self)) != nil
                }.value
                if ok {
                    self.isStartingDaemon = false
                    self.bannerMessage = nil
                    self.refreshAll()
                    return
                }
            }

            self.isStartingDaemon = false
            self.setBanner(
                tr("Local engine started slowly. Click Restart Daemon to retry.", "本地引擎响应超时，请点击「重启引擎」重试。"),
                kind: .error
            )
        }
    }

    func restartDaemon() {
        if let proc = managedDaemon, proc.isRunning {
            proc.terminate()
            proc.waitUntilExit()
        }
        managedDaemon = nil
        status = nil
        ensureDaemonAndConnect()
    }

    private func spawnDaemon(binary: URL, endpoint: String, deviceName: String) throws -> Process {
        let logDir = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Logs/Nearlane", isDirectory: true)
        try? FileManager.default.createDirectory(at: logDir, withIntermediateDirectories: true)
        let logURL = logDir.appendingPathComponent("nearlaned.log")
        if !FileManager.default.fileExists(atPath: logURL.path) {
            FileManager.default.createFile(atPath: logURL.path, contents: nil)
        }

        let proc = Process()
        proc.executableURL = binary
        proc.arguments = [
            "--ipc-path", endpoint,
            "--device-name", deviceName,
        ]
        if let logHandle = try? FileHandle(forWritingTo: logURL) {
            _ = try? logHandle.seekToEnd()
            proc.standardOutput = logHandle
            proc.standardError = logHandle
        } else {
            proc.standardOutput = FileHandle.nullDevice
            proc.standardError = FileHandle.nullDevice
        }
        try proc.run()
        return proc
    }

    func setBanner(_ message: String, kind: BannerKind = .info, autoDismissAfter: Duration? = nil) {
        self.bannerAutoClearTask?.cancel()
        self.bannerAutoClearTask = nil
        self.bannerMessage = message
        self.bannerKind = kind

        let delay: Duration? = autoDismissAfter ?? {
            switch kind {
            case .success: return .seconds(4)
            case .info: return .seconds(6)
            case .warning, .error: return nil
            }
        }()
        if let delay {
            self.bannerAutoClearTask = Task { [weak self] in
                try? await Task.sleep(for: delay)
                guard !Task.isCancelled else { return }
                await MainActor.run {
                    guard let self, self.bannerMessage == message else { return }
                    self.bannerMessage = nil
                }
            }
        }
    }

    func refreshAll(silentDisconnect: Bool = true) {
        let ipc = self.ipc
        Task.detached {
            let status = try? ipc.call(method: "Status", as: DaemonStatusDTO.self)
            guard let status else {
                await MainActor.run {
                    self.status = nil
                    if !silentDisconnect && !self.isStartingDaemon {
                        self.setBanner(
                            tr("Local nearlaned daemon is offline.", "本地 nearlaned 引擎未运行，可点击右侧按钮一键启动。"),
                            kind: .error
                        )
                    }
                }
                return
            }
            let peers = (try? ipc.call(method: "ListPeers", as: [DiscoveredPeerDTO].self)) ?? []
            let fleet = (try? ipc.call(method: "FleetList", as: [FleetMemberDTO].self)) ?? []
            let offers = (try? ipc.call(method: "GuestList", as: [PendingGuestOfferDTO].self)) ?? []
            let hist = (try? ipc.call(method: "History", params: ["limit": 50], as: [HistoryRecordDTO].self)) ?? []
            let texts = (try? ipc.call(method: "RecentTexts", as: [ReceivedTextDTO].self)) ?? []
            let transfers = (try? ipc.call(method: "Transfers", as: [ActiveTransferDTO].self)) ?? []
            let doc = try? ipc.call(method: "LinkDoctor", as: LinkDoctorDTO.self)
            await MainActor.run {
                self.status = status
                self.peers = peers
                self.fleet = fleet
                self.guestOffers = offers
                self.history = hist
                self.recentTexts = texts
                self.activeTransfers = transfers
                self.doctor = doc
                let initialPoll = !self.hasCompletedInitialPoll
                self.hasCompletedInitialPoll = true
                for t in transfers {
                    let prev = self.notifiedTransferStates[t.transfer_id_hex]
                    if prev != t.status {
                        self.notifiedTransferStates[t.transfer_id_hex] = t.status
                        if initialPoll && !t.isActive {
                            continue
                        }
                        if t.status == "failed" {
                            let dirLabel = t.direction == "pair"
                                ? tr("Pair with", "配对")
                                : (t.direction == "send" ? tr("Send to", "发送至") : tr("Receive from", "接收自"))
                            let errDetail = t.error_message ?? tr("Connection lost", "连接已断开")
                            let isUserDeclined = errDetail.localizedCaseInsensitiveContains("declined")
                                || errDetail.contains("拒绝")
                                || errDetail.localizedCaseInsensitiveContains("cancel")
                                || errDetail.contains("取消")
                            self.setBanner(
                                isUserDeclined
                                    ? "\(dirLabel) \(t.peer_name)：\(errDetail)"
                                    : tr("Transfer failed (\(dirLabel) \(t.peer_name)): \(errDetail)", "传输失败（\(dirLabel) \(t.peer_name)）：\(errDetail)"),
                                kind: isUserDeclined ? .warning : .error
                            )
                        } else if t.status == "completed" && t.direction == "receive" {
                            let label = t.item_names.isEmpty ? "\(t.total_entries)" : t.item_names.joined(separator: ", ")
                            self.setBanner(
                                tr("Received \(label) (\(formatBinaryBytes(t.total_bytes))) from \(t.peer_name).", "已接收来自 \(t.peer_name) 的 \(label)（\(formatBinaryBytes(t.total_bytes))）。"),
                                kind: .success
                            )
                        } else if t.status == "completed" && t.direction == "pair" {
                            self.setBanner(
                                tr("Paired \(t.peer_name) as My Fleet (auto-accept enabled).", "已将「\(t.peer_name)」设为自有设备，此后互传免弹窗自动接收。"),
                                kind: .success
                            )
                        }
                    }
                }
                // Clear stale transient "receiving…" banner if no active transfers remain
                if !transfers.contains(where: \.isActive),
                   self.bannerKind == .info,
                   let msg = self.bannerMessage,
                   (msg.contains("正在接收") || msg.localizedCaseInsensitiveContains("receiving…")) {
                    self.bannerAutoClearTask?.cancel()
                    self.bannerMessage = nil
                }
                if self.bannerKind == .error && (self.bannerMessage?.contains("nearlaned") == true || self.bannerMessage?.contains("引擎") == true) {
                    self.bannerMessage = nil
                }
            }
        }
    }

    func setVisibility(_ mode: String) {
        let ipc = self.ipc
        Task.detached {
            try? ipc.callVoid(method: "SetVisibility", params: ["mode": mode])
            await MainActor.run { self.refreshAll() }
        }
    }

    func openPairing() {
        let ipc = self.ipc
        Task.detached {
            do {
                let info = try ipc.call(method: "PairOpen", as: PairingStartedDTO.self)
                await MainActor.run {
                    self.pairing = info
                    self.setBanner(tr("Pairing window open for \(info.expires_in_secs)s.", "配对窗口已开启（有效 \(info.expires_in_secs) 秒）。"), kind: .info)
                }
            } catch {
                await MainActor.run { self.setBanner(error.localizedDescription, kind: .error) }
            }
        }
    }

    func joinPairingQR() {
        let uri = joinQRInput.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !uri.isEmpty else { return }
        let overrideAddr = joinAddrOverride.trimmingCharacters(in: .whitespacesAndNewlines)
        let ipc = self.ipc
        Task.detached {
            var params: [String: Any] = ["qr_uri": uri]
            if !overrideAddr.isEmpty {
                params["override_addr"] = overrideAddr
            }
            do {
                let member = try ipc.call(method: "PairJoinQr", params: params, as: FleetMemberDTO.self)
                await MainActor.run {
                    self.joinQRInput = ""
                    self.joinAddrOverride = ""
                    self.setBanner(tr("Paired with \(member.device_name).", "已与「\(member.device_name)」配对成功。"), kind: .success)
                    self.refreshAll()
                }
            } catch {
                await MainActor.run { self.setBanner(error.localizedDescription, kind: .error) }
            }
        }
    }

    func revokeMember(_ spki: String) {
        let ipc = self.ipc
        Task.detached {
            try? ipc.callVoid(method: "FleetRevoke", params: ["spki_hex": spki])
            await MainActor.run {
                self.setBanner(tr("Device revoked from My Fleet.", "已从自有设备名册移除该设备。"), kind: .info)
                self.refreshAll()
            }
        }
    }

    func requestSasPairing(to address: String, displayName: String) {
        let trimmed = address.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        let ipc = self.ipc
        setBanner(
            tr(
                "Pairing request sent to \(displayName) — confirm the 6-digit SAS code on the other device.",
                "已向「\(displayName)」发起配对请求，请在对方设备上核对 6 位验证码并确认。"
            ),
            kind: .info
        )
        Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(300))
            self?.refreshAll()
        }
        Task.detached {
            do {
                let member = try ipc.call(
                    method: "PairRequest",
                    params: ["target_addr": trimmed],
                    as: FleetMemberDTO.self
                )
                await MainActor.run {
                    self.setBanner(
                        tr(
                            "Paired \(member.device_name) as My Fleet (auto-accept enabled).",
                            "已将「\(member.device_name)」设为自有设备，此后互传免弹窗自动接收。"
                        ),
                        kind: .success
                    )
                    self.refreshAll()
                }
            } catch {
                await MainActor.run {
                    let msg = error.localizedDescription
                    let isMild = msg.contains("拒绝") || msg.contains("取消") || msg.contains("超时")
                        || msg.localizedCaseInsensitiveContains("declined")
                        || msg.localizedCaseInsensitiveContains("rejected")
                    self.setBanner(msg, kind: isMild ? .warning : .error)
                    self.refreshAll()
                }
            }
        }
    }

    func respondGuest(offerID: String, accept: Bool, block: Bool, isPairing: Bool = false) {
        let ipc = self.ipc
        Task.detached {
            try? ipc.callVoid(
                method: "GuestRespond",
                params: ["offer_id": offerID, "accept": accept, "block_peer": block]
            )
            await MainActor.run {
                if isPairing {
                    self.setBanner(
                        accept
                            ? tr("Paired as My Fleet (auto-accept enabled).", "已确认配对为自有设备，此后互传免弹窗自动接收。")
                            : tr("Declined pairing request.", "已拒绝该配对请求。"),
                        kind: accept ? .success : .info
                    )
                } else {
                    self.setBanner(
                        accept
                            ? tr("Accepted incoming transfer — receiving…", "已接受传入传输，正在接收…")
                            : tr("Declined incoming transfer.", "已拒绝该传入传输。"),
                        kind: .info
                    )
                }
                self.refreshAll()
            }
        }
    }

    func sendFiles(to address: String, fleetSPKI: String?, urls: [URL]) {
        let trimmed = address.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !urls.isEmpty else {
            setBanner(tr("Select or enter a target IP:Port first.", "请先选择目标设备或输入对方 IP:端口。"), kind: .warning)
            return
        }
        let paths = urls.map(\.path)
        let ipc = self.ipc
        isSending = true
        setBanner(tr("Sending \(paths.count) item(s) to \(trimmed)…", "正在向 \(trimmed) 发送 \(paths.count) 个项目…"), kind: .info)
        Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(250))
            self?.refreshAll()
        }
        Task.detached {
            var params: [String: Any] = [
                "target_addr": trimmed,
                "paths": paths,
                "follow_symlinks": false,
            ]
            if let fleetSPKI { params["fleet_spki_hex"] = fleetSPKI }
            do {
                let outcome = try ipc.call(method: "SendFiles", params: params, as: SendOutcomeDTO.self)
                await MainActor.run {
                    self.isSending = false
                    let sizeStr = formatBinaryBytes(outcome.bytes_sent)
                    let timeStr = String(format: "%.2fs", outcome.elapsed_secs)
                    self.setBanner(
                        tr(
                            "Sent \(outcome.committed_entries) item(s) (\(sizeStr)) in \(timeStr).",
                            "发送完成：\(outcome.committed_entries) 项（\(sizeStr)），耗时 \(timeStr)。"
                        ),
                        kind: .success
                    )
                    self.refreshAll()
                }
            } catch {
                await MainActor.run {
                    self.isSending = false
                    self.setBanner(error.localizedDescription, kind: .error)
                }
            }
        }
    }

    func sendText(to address: String, fleetSPKI: String?, text: String, isClipboard: Bool = false) {
        let trimmedAddr = address.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedText = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedAddr.isEmpty, !trimmedText.isEmpty else {
            setBanner(tr("Enter target address and text first.", "请填写目标地址和要发送的文本。"), kind: .warning)
            return
        }
        let ipc = self.ipc
        isSending = true
        Task.detached {
            var params: [String: Any] = [
                "target_addr": trimmedAddr,
                "text": trimmedText,
                "is_clipboard": isClipboard,
            ]
            if let fleetSPKI { params["fleet_spki_hex"] = fleetSPKI }
            do {
                _ = try ipc.call(method: "SendText", params: params, as: SendOutcomeDTO.self)
                await MainActor.run {
                    self.isSending = false
                    self.textToSend = ""
                    self.setBanner(tr("Text sent to \(trimmedAddr).", "文本已发送至 \(trimmedAddr)。"), kind: .success)
                    self.refreshAll()
                }
            } catch {
                await MainActor.run {
                    self.isSending = false
                    self.setBanner(error.localizedDescription, kind: .error)
                }
            }
        }
    }

    func enqueueOffline(_ urls: [URL], forFleet member: FleetMemberDTO) {
        let ipc = self.ipc
        let paths = urls.map(\.path)
        Task.detached {
            let params: [String: Any] = [
                "target_spki_hex": member.spki_hash,
                "target_device_name": member.device_name,
                "paths": paths,
            ]
            do {
                try ipc.callVoid(method: "EnqueueOffline", params: params)
                await MainActor.run {
                    self.setBanner(
                        tr("Queued \(paths.count) item(s) for \(member.device_name).", "已为「\(member.device_name)」离线暂存 \(paths.count) 项，上线后自动投递。"),
                        kind: .success
                    )
                    self.refreshAll()
                }
            } catch {
                await MainActor.run { self.setBanner(error.localizedDescription, kind: .error) }
            }
        }
    }

    func pickAndSendFiles(to address: String, fleetSPKI: String?) {
        let panel = NSOpenPanel()
        panel.allowsMultipleSelection = true
        panel.canChooseDirectories = true
        panel.canChooseFiles = true
        panel.prompt = tr("Send", "发送")
        if panel.runModal() == .OK, !panel.urls.isEmpty {
            sendFiles(to: address, fleetSPKI: fleetSPKI, urls: panel.urls)
        }
    }

    func stageFilesFromPanel() {
        let panel = NSOpenPanel()
        panel.allowsMultipleSelection = true
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.prompt = tr("Add Files", "添加到待发送")
        if panel.runModal() == .OK, !panel.urls.isEmpty {
            stageURLs(panel.urls)
        }
    }

    func stageFoldersFromPanel() {
        let panel = NSOpenPanel()
        panel.allowsMultipleSelection = true
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.prompt = tr("Add Folders", "添加到待发送")
        if panel.runModal() == .OK, !panel.urls.isEmpty {
            stageURLs(panel.urls)
        }
    }

    func stageURLs(_ urls: [URL]) {
        var added = 0
        for url in urls {
            let isDir = (try? url.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) ?? false
            let payload: StagedSendPayload = isDir ? .folder(url) : .file(url, isTemporary: false)
            if !stagedItems.contains(where: { $0.payload == payload }) {
                stagedItems.append(StagedSendItem(payload: payload))
                added += 1
            }
        }
        if added > 0 {
            setBanner(
                tr("Added \(added) item(s) to send queue.", "已添加 \(added) 项到待发送队列，请点选下方设备发送。"),
                kind: .info
            )
        }
    }

    func stageText(_ text: String, isClipboard: Bool) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        stagedItems.append(StagedSendItem(payload: .text(trimmed, isClipboard: isClipboard)))
        setBanner(
            isClipboard
                ? tr("Clipboard text added to send queue.", "已读取剪贴板文本并加入待发送队列。")
                : tr("Text added to send queue.", "文本已加入待发送队列。"),
            kind: .info
        )
    }

    /// Smart macOS clipboard reader: supports copied files/folders, screenshots/images, and text/URLs.
    func stageFromClipboard() {
        let pb = NSPasteboard.general

        // 1. Copied Finder files/folders
        if let fileURLs = pb.readObjects(
            forClasses: [NSURL.self],
            options: [.urlReadingFileURLsOnly: true]
        ) as? [URL], !fileURLs.isEmpty {
            stageURLs(fileURLs)
            return
        }

        // 2. Copied image / screenshot
        if let img = NSImage(pasteboard: pb),
           let tiff = img.tiffRepresentation,
           let rep = NSBitmapImageRep(data: tiff),
           let pngData = rep.representation(using: .png, properties: [:]) {
            let ts = Int(Date().timeIntervalSince1970)
            let tmpURL = FileManager.default.temporaryDirectory
                .appendingPathComponent("nearlane-clipboard-\(ts)-\(UUID().uuidString.prefix(4)).png")
            do {
                try pngData.write(to: tmpURL, options: .atomic)
                stagedItems.append(StagedSendItem(payload: .file(tmpURL, isTemporary: true)))
                setBanner(
                    tr("Clipboard image staged as PNG.", "已读取剪贴板图片并加入待发送队列。"),
                    kind: .info
                )
                return
            } catch {
                setBanner(error.localizedDescription, kind: .error)
                return
            }
        }

        // 3. Copied text / URL
        if let str = pb.string(forType: .string)?.trimmingCharacters(in: .whitespacesAndNewlines), !str.isEmpty {
            stageText(str, isClipboard: true)
            return
        }

        setBanner(tr("Clipboard is empty.", "当前剪贴板为空（支持文本、截图或拷贝的文件）。"), kind: .info)
    }

    func removeStagedItem(_ item: StagedSendItem) {
        if case .file(let url, let isTemp) = item.payload, isTemp {
            try? FileManager.default.removeItem(at: url)
        }
        stagedItems.removeAll { $0.id == item.id }
    }

    func clearStagedItems() {
        for item in stagedItems {
            if case .file(let url, let isTemp) = item.payload, isTemp {
                try? FileManager.default.removeItem(at: url)
            }
        }
        stagedItems.removeAll()
    }

    func sendStagedItems(to address: String, fleetSPKI: String?) {
        let trimmed = address.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            setBanner(tr("Select or enter a target IP:Port first.", "请先选择目标设备或输入对方 IP:端口。"), kind: .warning)
            return
        }
        let snapshot = stagedItems
        guard !snapshot.isEmpty else { return }

        var filePaths: [String] = []
        var tempURLs: [URL] = []
        var textPayloads: [(String, Bool)] = []
        for item in snapshot {
            switch item.payload {
            case .file(let url, let isTemp):
                filePaths.append(url.path)
                if isTemp { tempURLs.append(url) }
            case .folder(let url):
                filePaths.append(url.path)
            case .text(let body, let isClip):
                textPayloads.append((body, isClip))
            }
        }

        let ipc = self.ipc
        isSending = true
        setBanner(
            tr("Sending \(snapshot.count) staged item(s) to \(trimmed)…", "正在向 \(trimmed) 发送 \(snapshot.count) 个已选项目…"),
            kind: .info
        )
        Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(250))
            self?.refreshAll()
        }

        Task.detached {
            var totalBytes: UInt64 = 0
            var totalCommitted: UInt64 = 0
            var firstError: String?

            if !filePaths.isEmpty {
                var params: [String: Any] = [
                    "target_addr": trimmed,
                    "paths": filePaths,
                    "follow_symlinks": false,
                ]
                if let fleetSPKI { params["fleet_spki_hex"] = fleetSPKI }
                do {
                    let outcome = try ipc.call(method: "SendFiles", params: params, as: SendOutcomeDTO.self)
                    totalBytes += outcome.bytes_sent
                    totalCommitted += outcome.committed_entries
                } catch {
                    firstError = error.localizedDescription
                }
            }

            if firstError == nil {
                for (body, isClip) in textPayloads {
                    var params: [String: Any] = [
                        "target_addr": trimmed,
                        "text": body,
                        "is_clipboard": isClip,
                    ]
                    if let fleetSPKI { params["fleet_spki_hex"] = fleetSPKI }
                    do {
                        let outcome = try ipc.call(method: "SendText", params: params, as: SendOutcomeDTO.self)
                        totalBytes += outcome.bytes_sent
                        totalCommitted += 1
                    } catch {
                        firstError = error.localizedDescription
                        break
                    }
                }
            }

            await MainActor.run {
                self.isSending = false
                if let err = firstError {
                    self.setBanner(err, kind: .error)
                } else {
                    for tmp in tempURLs {
                        try? FileManager.default.removeItem(at: tmp)
                    }
                    let sentIDs = Set(snapshot.map(\.id))
                    self.stagedItems.removeAll { sentIDs.contains($0.id) }
                    let sizeStr = formatBinaryBytes(totalBytes)
                    self.setBanner(
                        tr(
                            "Sent \(totalCommitted) item(s) (\(sizeStr)) to \(trimmed).",
                            "已发送 \(totalCommitted) 项（\(sizeStr)）至 \(trimmed)。"
                        ),
                        kind: .success
                    )
                    self.refreshAll()
                }
            }
        }
    }

    func dismissText(_ transferIDHex: String) {
        recentTexts.removeAll { $0.transfer_id_hex == transferIDHex }
        let ipc = self.ipc
        Task.detached {
            try? ipc.callVoid(method: "DismissText", params: ["transfer_id_hex": transferIDHex])
            await MainActor.run { self.refreshAll() }
        }
    }

    func dismissTransfer(_ transferIDHex: String) {
        activeTransfers.removeAll { $0.transfer_id_hex == transferIDHex && !$0.isActive }
        let ipc = self.ipc
        Task.detached {
            try? ipc.callVoid(method: "DismissTransfer", params: ["transfer_id_hex": transferIDHex])
            await MainActor.run { self.refreshAll() }
        }
    }

    func openReceiveDirectory() {
        let url = receiveDirectoryURL
        try? FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        NSWorkspace.shared.open(url)
    }

    func copyToPasteboard(_ text: String, label: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
        setBanner(tr("Copied \(label): \(text)", "已复制\(label)：\(text)"), kind: .success)
    }

    func exportDiagnostics() {
        let dest = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Downloads/nearlane-diag.json").path
        let ipc = self.ipc
        Task.detached {
            do {
                try ipc.callVoid(method: "DiagExport", params: ["output_path": dest])
                await MainActor.run {
                    self.setBanner(tr("Diagnostics exported to \(dest)", "诊断包已导出至 \(dest)"), kind: .success)
                    NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: dest)])
                }
            } catch {
                await MainActor.run { self.setBanner(error.localizedDescription, kind: .error) }
            }
        }
    }

    func toggleLaunchAgent(_ enabled: Bool) {
        launchAtLogin = enabled
        do {
            let svc = SMAppService.mainApp
            if enabled { try svc.register() } else { try svc.unregister() }
        } catch {
            setBanner(
                tr("Launch at Login requires a signed app bundle: \(error.localizedDescription)", "开机自启需要已签名的应用包：\(error.localizedDescription)"),
                kind: .warning
            )
        }
    }

    /// Manual user-triggered GitHub Releases check (zero automatic background calls).
    func checkForUpdatesManual() {
        guard !isCheckingUpdate else { return }
        isCheckingUpdate = true
        updateHasNewer = false
        updateDownloadURL = nil
        updateStatusText = tr("Checking GitHub Releases…", "正在检查 GitHub 最新版本…")
        let current = currentAppVersion

        Task {
            do {
                guard let url = URL(string: "https://api.github.com/repos/amemiya02/nearlane/releases/latest") else {
                    throw URLError(.badURL)
                }
                var req = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 10)
                req.setValue("application/vnd.github+json", forHTTPHeaderField: "Accept")
                req.setValue("Nearlane-macOS/\(current)", forHTTPHeaderField: "User-Agent")

                let (data, resp) = try await URLSession.shared.data(for: req)
                if let http = resp as? HTTPURLResponse, !(200...299).contains(http.statusCode) {
                    throw NSError(domain: "app.nearlane.updater", code: http.statusCode, userInfo: [NSLocalizedDescriptionKey: "HTTP \(http.statusCode)"])
                }
                struct GHAsset: Decodable { let name: String; let browser_download_url: String }
                struct GHRelease: Decodable { let tag_name: String; let html_url: String; let assets: [GHAsset] }
                let rel = try JSONDecoder().decode(GHRelease.self, from: data)
                let latest = rel.tag_name.hasPrefix("v") ? String(rel.tag_name.dropFirst()) : rel.tag_name
                if let html = URL(string: rel.html_url) {
                    self.updateReleaseURL = html
                }
                if let dmg = rel.assets.first(where: { $0.name.lowercased().hasSuffix(".dmg") }),
                   let durl = URL(string: dmg.browser_download_url) {
                    self.updateDownloadURL = durl
                }
                let newer = Self.compareSemver(latest, current) > 0
                self.isCheckingUpdate = false
                self.updateHasNewer = newer
                if newer {
                    let msg = tr("New version v\(latest) available (current v\(current)).", "发现新版本 v\(latest)（当前 v\(current)）。")
                    self.updateStatusText = msg
                    self.setBanner(msg, kind: .success)
                } else {
                    let msg = tr("You're up to date (v\(current)).", "当前已是最新版本（v\(current)）。")
                    self.updateStatusText = msg
                    self.setBanner(msg, kind: .success)
                }
            } catch {
                self.isCheckingUpdate = false
                let msg = tr("Update check failed: \(error.localizedDescription)", "检查更新失败：\(error.localizedDescription)")
                self.updateStatusText = msg
                self.setBanner(msg, kind: .warning)
            }
        }
    }

    private static func compareSemver(_ a: String, _ b: String) -> Int {
        func parts(_ s: String) -> [Int] {
            let clean = s.hasPrefix("v") ? String(s.dropFirst()) : s
            return clean.split(separator: ".").map { Int($0.prefix(while: \.isNumber)) ?? 0 }
        }
        let pa = parts(a), pb = parts(b)
        for i in 0..<max(pa.count, pb.count) {
            let va = i < pa.count ? pa[i] : 0
            let vb = i < pb.count ? pb[i] : 0
            if va != vb { return va < vb ? -1 : 1 }
        }
        return 0
    }
}

// MARK: - Main Dashboard Shell

struct MainDashboardView: View {
    @ObservedObject var model: NearlaneViewModel
    let onToggleDropDock: () -> Void
    @State private var selection: SidebarSection = .devices

    var body: some View {
        NavigationSplitView {
            List(selection: $selection) {
                Label(tr("Devices & Send", "设备与传输"), systemImage: "laptopcomputer.and.iphone")
                    .badge(model.peers.count)
                    .tag(SidebarSection.devices)
                Label(tr("Guest Offers", "访客确认"), systemImage: "person.wave.2")
                    .badge(model.guestOffers.count)
                    .tag(SidebarSection.guestOffers)
                Label(tr("Pair Device", "配对新设备"), systemImage: "qrcode")
                    .tag(SidebarSection.pairing)
                Label(tr("History", "传输历史"), systemImage: "clock.arrow.circlepath")
                    .tag(SidebarSection.history)
                Label(tr("Link Doctor", "链路诊断"), systemImage: "stethoscope")
                    .tag(SidebarSection.doctor)
                Label(tr("Settings", "设置"), systemImage: "gearshape")
                    .tag(SidebarSection.settings)
            }
            .listStyle(.sidebar)
            .navigationSplitViewColumnWidth(min: 190, ideal: 210)
        } detail: {
            VStack(spacing: 0) {
                if model.isStartingDaemon {
                    HStack(spacing: 10) {
                        ProgressView().controlSize(.small)
                        Text(tr("Starting local nearlaned engine…", "正在启动本地 nearlaned 引擎…"))
                            .font(.subheadline)
                        Spacer()
                    }
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
                    .background(Color.blue.opacity(0.09))
                } else if let banner = model.bannerMessage {
                    HStack(spacing: 10) {
                        Image(systemName: bannerIcon)
                            .foregroundStyle(bannerTint)
                        Text(banner).font(.subheadline)
                        Spacer()
                        if model.status == nil {
                            Button(tr("Start Daemon", "启动引擎")) {
                                model.restartDaemon()
                            }
                            .buttonStyle(.borderedProminent)
                            .controlSize(.small)
                        } else {
                            Button {
                                model.bannerMessage = nil
                            } label: {
                                Image(systemName: "xmark")
                                    .font(.caption.bold())
                            }
                            .buttonStyle(.plain)
                            .foregroundStyle(.secondary)
                        }
                    }
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
                    .background(bannerTint.opacity(0.12))
                }

                if !model.activeTransfers.isEmpty {
                    ActiveTransfersBannerView(model: model)
                }

                Group {
                    switch selection {
                    case .devices: DevicesView(model: model)
                    case .guestOffers: GuestOffersView(model: model)
                    case .pairing: PairingView(model: model)
                    case .history: HistoryView(model: model)
                    case .doctor: LinkDoctorView(model: model)
                    case .settings: SettingsView(model: model)
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            .navigationTitle("Nearlane")
            .toolbar {
                ToolbarItemGroup(placement: .primaryAction) {
                    Button {
                        onToggleDropDock()
                    } label: {
                        Label(tr("Drop Dock", "悬浮舱"), systemImage: "rectangle.topthird.inset.filled")
                    }
                    Button {
                        model.openReceiveDirectory()
                    } label: {
                        Label(tr("Received", "接收目录"), systemImage: "folder")
                    }
                    Button {
                        model.refreshAll(silentDisconnect: false)
                    } label: {
                        Label(tr("Refresh", "刷新"), systemImage: "arrow.clockwise")
                    }
                }
            }
        }
    }

    private var bannerIcon: String {
        switch model.bannerKind {
        case .info: return "info.circle.fill"
        case .success: return "checkmark.circle.fill"
        case .warning: return "exclamationmark.circle.fill"
        case .error: return "exclamationmark.triangle.fill"
        }
    }

    private var bannerTint: Color {
        switch model.bannerKind {
        case .info: return .blue
        case .success: return .green
        case .warning: return .orange
        case .error: return .red
        }
    }
}

// MARK: - Live Transfers Progress & Error Banner

struct ActiveTransfersBannerView: View {
    @ObservedObject var model: NearlaneViewModel

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(model.activeTransfers.prefix(4)) { t in
                let isSend = t.direction == "send"
                let isPair = t.direction == "pair"
                let isFailed = t.status == "failed"
                let isCompleted = t.status == "completed"
                let accent: Color = isFailed ? .red : (isCompleted ? .green : .blue)
                let pct: Double = t.total_bytes > 0
                    ? min(100.0, Double(t.bytes_transferred) * 100.0 / Double(t.total_bytes))
                    : (isCompleted ? 100.0 : 0.0)

                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 8) {
                        Image(systemName: isPair ? "checkmark.shield.fill" : (isSend ? "arrow.up.circle.fill" : "arrow.down.circle.fill"))
                            .foregroundStyle(accent)
                        Text(directionTitle(t))
                            .font(.subheadline.weight(.semibold))
                            .lineLimit(1)
                        if !t.item_names.isEmpty {
                            Text("· " + t.item_names.joined(separator: ", "))
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                        }
                        Spacer()
                        Text(statusLabel(t.status))
                            .font(.caption2.bold())
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(accent.opacity(0.14), in: Capsule())
                            .foregroundStyle(accent)
                        if !t.isActive {
                            if isCompleted && !isSend && !isPair {
                                Button(tr("Show in Finder", "打开目录")) {
                                    model.openReceiveDirectory()
                                }
                                .controlSize(.mini)
                            }
                            Button {
                                model.dismissTransfer(t.transfer_id_hex)
                            } label: {
                                Image(systemName: "xmark")
                                    .font(.caption.bold())
                            }
                            .buttonStyle(.plain)
                            .foregroundStyle(.secondary)
                        }
                    }

                    if t.status == "connecting" || t.status == "waiting_approval" || t.status == "committing" || (t.isActive && t.total_bytes == 0) {
                        ProgressView()
                            .progressViewStyle(.linear)
                            .tint(accent)
                    } else {
                        ProgressView(value: pct, total: 100.0)
                            .progressViewStyle(.linear)
                            .tint(accent)
                    }

                    HStack {
                        Text(metricsLine(t, pct: pct))
                            .font(.caption.monospaced())
                            .foregroundStyle(.secondary)
                        Spacer()
                    }

                    if let err = t.error_message, !err.isEmpty {
                        HStack(spacing: 6) {
                            Image(systemName: "exclamationmark.triangle.fill")
                                .foregroundStyle(.red)
                                .font(.caption)
                            Text(err)
                                .font(.caption)
                                .foregroundStyle(.red)
                                .textSelection(.enabled)
                        }
                        .padding(.horizontal, 8)
                        .padding(.vertical, 5)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(Color.red.opacity(0.09), in: RoundedRectangle(cornerRadius: 6))
                    }
                }
                .padding(10)
                .background(.background, in: RoundedRectangle(cornerRadius: 10))
                .overlay(
                    RoundedRectangle(cornerRadius: 10)
                        .strokeBorder(accent.opacity(isFailed || t.isActive ? 0.45 : 0.2), lineWidth: 1)
                )
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .background(Color.primary.opacity(0.03))
    }

    private func directionTitle(_ t: ActiveTransferDTO) -> String {
        if t.direction == "pair" {
            if t.isActive { return tr("Pairing with \(t.peer_name)", "正在与 \(t.peer_name) 配对") }
            if t.status == "completed" { return tr("Paired with \(t.peer_name)", "已与 \(t.peer_name) 完成配对") }
            return tr("Pair with \(t.peer_name)", "配对 · \(t.peer_name)")
        } else if t.direction == "send" {
            if t.isActive { return tr("Sending to \(t.peer_name)", "正在发送至 \(t.peer_name)") }
            if t.status == "completed" { return tr("Sent to \(t.peer_name)", "已发送至 \(t.peer_name)") }
            return tr("Send to \(t.peer_name)", "发送至 \(t.peer_name)")
        } else {
            if t.isActive { return tr("Receiving from \(t.peer_name)", "正在接收自 \(t.peer_name)") }
            if t.status == "completed" { return tr("Received from \(t.peer_name)", "已接收自 \(t.peer_name)") }
            return tr("Receive from \(t.peer_name)", "接收自 \(t.peer_name)")
        }
    }

    private func statusLabel(_ status: String) -> String {
        switch status {
        case "connecting": return tr("Connecting", "连接中")
        case "waiting_approval": return tr("Waiting Approval", "等待确认")
        case "transferring": return tr("Transferring", "传输中")
        case "committing": return tr("Saving to Disk", "校验落盘中")
        case "completed": return tr("Completed", "已完成")
        case "failed": return tr("Failed", "传输失败")
        case "cancelled": return tr("Cancelled", "已取消")
        default: return status
        }
    }

    private func metricsLine(_ t: ActiveTransferDTO, pct: Double) -> String {
        switch t.status {
        case "connecting":
            return tr("Establishing encrypted QUIC connection…", "正在建立加密连接…")
        case "waiting_approval":
            return tr("Waiting for peer to accept (\(formatBinaryBytes(t.total_bytes)))…", "等待对方确认接收（\(formatBinaryBytes(t.total_bytes))）…")
        case "committing":
            return tr("100% · \(formatBinaryBytes(t.total_bytes)) · Verifying & syncing to disk…", "100% · \(formatBinaryBytes(t.total_bytes)) · 正在校验并写入磁盘…")
        case "completed":
            let base = "100% · \(formatBinaryBytes(t.total_bytes))"
            return t.speed_bytes_per_sec > 0 ? "\(base) · \(formatBinaryBytes(t.speed_bytes_per_sec))/s" : base
        default:
            let base = String(format: "%.1f%% · %@ / %@", pct, formatBinaryBytes(t.bytes_transferred), formatBinaryBytes(t.total_bytes))
            return t.speed_bytes_per_sec > 0 ? "\(base) · \(formatBinaryBytes(t.speed_bytes_per_sec))/s" : base
        }
    }
}

// MARK: - Devices & Quick Send View

struct DevicesView: View {
    @ObservedObject var model: NearlaneViewModel
    @State private var isDropTargeted = false
    @State private var showTextComposer = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                localDeviceCard
                if !model.guestOffers.isEmpty {
                    inlineGuestOffersCard
                }
                if !model.recentTexts.isEmpty {
                    receivedTextsCard
                }
                quickSendCard
                discoveredPeersSection
                fleetSection
            }
            .padding(22)
        }
        .sheet(isPresented: $showTextComposer) {
            TextComposerSheet(model: model, isPresented: $showTextComposer)
        }
    }

    private var inlineGuestOffersCard: some View {
        let allPairing = !model.guestOffers.isEmpty && model.guestOffers.allSatisfy { $0.is_pairing_request == true }
        let anyPairing = model.guestOffers.contains { $0.is_pairing_request == true }
        let cardTitle = allPairing
            ? tr("Fleet Pairing Request", "待确认的自有设备配对")
            : (anyPairing ? tr("Pending Confirmation", "待确认的传入请求") : tr("Incoming Guest Transfer", "待确认的传入传输"))
        let cardIcon = allPairing ? "checkmark.shield.fill" : "person.wave.2.fill"

        return VStack(alignment: .leading, spacing: 10) {
            HStack {
                Label(cardTitle, systemImage: cardIcon)
                    .font(.headline)
                    .foregroundStyle(allPairing ? Color.green : Color.nearlaneVermilion)
                Spacer()
                Text(tr("\(model.guestOffers.count) pending", "\(model.guestOffers.count) 项待确认"))
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }

            ForEach(model.guestOffers) { offer in
                let isPairing = offer.is_pairing_request == true
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 10) {
                        Text(offer.peer_name)
                            .font(.subheadline.weight(.semibold))
                        if isPairing {
                            Text(tr("Pairing", "配对请求"))
                                .font(.caption2.bold())
                                .padding(.horizontal, 7)
                                .padding(.vertical, 2)
                                .background(Color.accentColor.opacity(0.16), in: Capsule())
                        }
                        Text("SAS \(offer.sas_code)")
                            .font(.caption.monospaced().bold())
                            .padding(.horizontal, 8)
                            .padding(.vertical, 3)
                            .background(Color.nearlaneVermilion.opacity(0.16), in: Capsule())
                            .foregroundStyle(Color.nearlaneVermilion)
                        Spacer()
                        Button(isPairing ? tr("Confirm Pair", "确认配对") : tr("Accept", "接受")) {
                            model.respondGuest(offerID: offer.offer_id, accept: true, block: false, isPairing: isPairing)
                        }
                        .buttonStyle(.borderedProminent)
                        .controlSize(.small)
                        Button(tr("Decline", "拒绝")) {
                            model.respondGuest(offerID: offer.offer_id, accept: false, block: false, isPairing: isPairing)
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                    }

                    if isPairing {
                        Text(tr("Confirm 6-digit SAS matches to add this device to My Fleet (auto-accept transfers).", "核对双方 6 位验证码一致后确认配对，此后互传将免弹窗自动接收。"))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    } else {
                        Text("\(offer.total_entries) \(tr("item(s)", "项")) (\(formatBinaryBytes(offer.total_bytes))) · \(offer.top_level_names.map(sanitizeDisplayFilename).joined(separator: ", "))")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(2)
                    }

                    if offer.has_executable {
                        Label(
                            tr("Contains executable file — verify sender before accepting.", "包含可执行文件，请核对发送方后接收。"),
                            systemImage: "exclamationmark.triangle.fill"
                        )
                        .font(.caption)
                        .foregroundStyle(.orange)
                    }
                }
                .padding(12)
                .background(.background, in: RoundedRectangle(cornerRadius: 12))
                .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Color.nearlaneVermilion.opacity(0.35), lineWidth: 1.2))
            }
        }
        .padding(16)
        .background(Color.nearlaneVermilion.opacity(0.08), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(Color.nearlaneVermilion.opacity(0.28), lineWidth: 1)
        )
    }

    private var receivedTextsCard: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Label(tr("Received Text & Clipboard", "收到的文本与剪贴板"), systemImage: "tray.and.arrow.down.fill")
                    .font(.headline)
                    .foregroundStyle(Color.nearlaneVermilion)
                Spacer()
                Text(tr("\(model.recentTexts.count) item(s)", "\(model.recentTexts.count) 条"))
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }

            ForEach(model.recentTexts) { item in
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 8) {
                        Text(item.peer_name)
                            .font(.subheadline.weight(.semibold))
                        Text(item.kind == "clipboard" ? tr("Clipboard", "剪贴板") : tr("Text", "文本"))
                            .font(.caption2.bold())
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(Color.nearlaneVermilion.opacity(0.14), in: Capsule())
                            .foregroundStyle(Color.nearlaneVermilion)
                        Spacer()
                        Button {
                            model.copyToPasteboard(item.text, label: tr("received text", "收到的文本"))
                        } label: {
                            Label(tr("Copy", "复制"), systemImage: "doc.on.doc")
                        }
                        .buttonStyle(.borderedProminent)
                        .controlSize(.small)
                        Button {
                            model.dismissText(item.transfer_id_hex)
                        } label: {
                            Image(systemName: "xmark")
                        }
                        .buttonStyle(.plain)
                        .foregroundStyle(.secondary)
                    }

                    Text(item.text)
                        .font(.system(.callout, design: .monospaced))
                        .textSelection(.enabled)
                        .lineLimit(5)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(10)
                        .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 8))
                }
                .padding(12)
                .background(.background, in: RoundedRectangle(cornerRadius: 12))
                .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Color.nearlaneVermilion.opacity(0.22)))
            }
        }
        .padding(16)
        .background(Color.nearlaneVermilion.opacity(0.06), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(Color.nearlaneVermilion.opacity(0.18), lineWidth: 1)
        )
    }

    private var localDeviceCard: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 14) {
                ZStack {
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .fill(Color.nearlaneVermilion)
                        .frame(width: 48, height: 48)
                    NearDockMark()
                        .fill(.white)
                        .frame(width: 30, height: 30)
                }

                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 8) {
                        Text(model.status?.device_name ?? (Host.current().localizedName ?? "Nearlane"))
                            .font(.title3.bold())
                        if let st = model.status {
                            HStack(spacing: 5) {
                                Circle().fill(.green).frame(width: 7, height: 7)
                                Text("UDP \(String(st.listen_port)) · TLS 1.3 mTLS")
                                    .font(.caption.monospaced())
                            }
                            .padding(.horizontal, 8)
                            .padding(.vertical, 3)
                            .background(Color.green.opacity(0.14), in: Capsule())
                            .foregroundStyle(.green)
                        } else {
                            Text(tr("Offline", "未连接"))
                                .font(.caption.bold())
                                .padding(.horizontal, 8)
                                .padding(.vertical, 3)
                                .background(Color.orange.opacity(0.18), in: Capsule())
                                .foregroundStyle(.orange)
                        }
                    }

                    HStack(spacing: 10) {
                        if let addr = model.primaryLanAddress {
                            Button {
                                model.copyToPasteboard(addr, label: tr("LAN address", "本机局域网地址"))
                            } label: {
                                Label(addr, systemImage: "doc.on.doc")
                                    .font(.caption.monospaced())
                            }
                            .buttonStyle(.plain)
                            .foregroundStyle(.secondary)
                        }
                        if let st = model.status {
                            Text("· ID \(String(st.device_id.prefix(8)))")
                                .font(.caption.monospaced())
                                .foregroundStyle(.secondary)
                        }
                    }
                }

                Spacer()

                Button {
                    model.openReceiveDirectory()
                } label: {
                    Label(tr("Open Downloads/Nearlane", "打开接收目录"), systemImage: "folder")
                }
                .controlSize(.regular)
            }

            if let st = model.status {
                Divider()
                HStack {
                    Text(tr("Visibility", "可见性"))
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(.secondary)
                    Picker("", selection: Binding(
                        get: { st.visibility },
                        set: { model.setVisibility($0) }
                    )) {
                        Text(tr("Everyone", "所有人可见")).tag("Everyone")
                        Text(tr("Fleet Only", "仅自有设备可见")).tag("FleetOnly")
                        Text(tr("Stealth", "隐身")).tag("Stealth")
                    }
                    .pickerStyle(.segmented)
                    .frame(maxWidth: 340)
                    Spacer()
                    Text(tr("Receive folder: ~/Downloads/Nearlane", "保存路径：~/Downloads/Nearlane"))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
        }
        .padding(16)
        .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
        )
    }

    private var quickSendCard: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Label(tr("Select Content to Send", "选择要发送的内容"), systemImage: "paperplane.fill")
                    .font(.headline)
                    .foregroundStyle(Color.nearlaneVermilion)
                Spacer()
                if model.isSending {
                    ProgressView().controlSize(.small)
                }
            }

            // 4-Category Send Tiles (Files / Folder / Text / Clipboard)
            LazyVGrid(
                columns: Array(repeating: GridItem(.flexible(), spacing: 12), count: 4),
                spacing: 12
            ) {
                SendCategoryTile(
                    icon: "doc.fill",
                    title: tr("Files", "文件"),
                    subtitle: tr("Multi-select", "多选文件"),
                    disabled: model.status == nil || model.isSending
                ) {
                    model.stageFilesFromPanel()
                }
                SendCategoryTile(
                    icon: "folder.fill",
                    title: tr("Folder", "文件夹"),
                    subtitle: tr("Keep tree", "保留目录树"),
                    disabled: model.status == nil || model.isSending
                ) {
                    model.stageFoldersFromPanel()
                }
                SendCategoryTile(
                    icon: "text.alignleft",
                    title: tr("Text", "文本"),
                    subtitle: tr("Snippet / URL", "文字或链接"),
                    disabled: model.status == nil || model.isSending
                ) {
                    showTextComposer = true
                }
                SendCategoryTile(
                    icon: "clipboard.fill",
                    title: tr("Clipboard", "剪贴板"),
                    subtitle: tr("Text / Image / File", "文本/截图/文件"),
                    disabled: model.status == nil || model.isSending
                ) {
                    model.stageFromClipboard()
                }
            }

            // Staged Selection Queue
            if !model.stagedItems.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        Text(tr("Selection (\(model.stagedItems.count))", "待发送队列（\(model.stagedItems.count) 项）"))
                            .font(.subheadline.weight(.semibold))
                        Spacer()
                        Button(tr("Clear", "清空")) {
                            model.clearStagedItems()
                        }
                        .buttonStyle(.plain)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    }

                    ForEach(model.stagedItems) { item in
                        HStack(spacing: 10) {
                            Image(systemName: item.iconName)
                                .foregroundStyle(Color.nearlaneVermilion)
                                .frame(width: 18)
                            Text(item.title)
                                .font(.callout)
                                .lineLimit(1)
                            Text(item.badge)
                                .font(.caption2.bold())
                                .padding(.horizontal, 6)
                                .padding(.vertical, 2)
                                .background(Color.secondary.opacity(0.14), in: Capsule())
                            Spacer()
                            Button {
                                model.removeStagedItem(item)
                            } label: {
                                Image(systemName: "xmark.circle.fill")
                                    .foregroundStyle(.secondary)
                            }
                            .buttonStyle(.plain)
                        }
                        .padding(.horizontal, 10)
                        .padding(.vertical, 6)
                        .background(.background, in: RoundedRectangle(cornerRadius: 8))
                    }

                    if !model.manualTargetAddr.trimmingCharacters(in: .whitespaces).isEmpty {
                        HStack {
                            Spacer()
                            Button {
                                let spki = model.peers.first(where: { $0.addresses.first == model.manualTargetAddr })?.known_spki_hash
                                model.sendStagedItems(to: model.manualTargetAddr, fleetSPKI: spki)
                            } label: {
                                Label(
                                    tr("Send \(model.stagedItems.count) item(s) to \(model.manualTargetAddr)", "发送这 \(model.stagedItems.count) 项至 \(model.manualTargetAddr)"),
                                    systemImage: "paperplane.fill"
                                )
                            }
                            .buttonStyle(.borderedProminent)
                            .disabled(model.status == nil || model.isSending)
                        }
                        .padding(.top, 2)
                    } else {
                        Text(tr("Tap a nearby device below or enter an IP:Port to send.", "点击下方在线设备的「发送」按钮，或在下方输入 IP:端口即可发送。"))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                .padding(12)
                .background(Color.nearlaneVermilion.opacity(0.06), in: RoundedRectangle(cornerRadius: 12))
                .overlay(
                    RoundedRectangle(cornerRadius: 12)
                        .strokeBorder(Color.nearlaneVermilion.opacity(0.22), lineWidth: 1)
                )
            }

            // Target IP:Port + Drag & Drop Zone
            HStack(spacing: 10) {
                TextField(
                    tr("Target IP:Port (e.g. 192.168.40.12:53318) or click a peer below", "输入目标 IP:端口（如 192.168.40.12:53318）或在下方点选设备"),
                    text: $model.manualTargetAddr
                )
                .textFieldStyle(.roundedBorder)

                if !model.stagedItems.isEmpty {
                    Button {
                        let spki = model.peers.first(where: { $0.addresses.first == model.manualTargetAddr })?.known_spki_hash
                        model.sendStagedItems(to: model.manualTargetAddr, fleetSPKI: spki)
                    } label: {
                        Label(tr("Send Queue", "发送队列"), systemImage: "paperplane.fill")
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(model.status == nil || model.manualTargetAddr.trimmingCharacters(in: .whitespaces).isEmpty || model.isSending)
                }
            }

            ZStack {
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .strokeBorder(
                        isDropTargeted ? Color.nearlaneVermilion : Color.secondary.opacity(0.32),
                        style: StrokeStyle(lineWidth: isDropTargeted ? 2 : 1.2, dash: [6, 4])
                    )
                    .background(
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .fill(isDropTargeted ? Color.nearlaneVermilion.opacity(0.10) : Color.primary.opacity(0.02))
                    )

                HStack(spacing: 12) {
                    Image(systemName: "arrow.down.doc")
                        .font(.title3)
                        .foregroundStyle(isDropTargeted ? Color.nearlaneVermilion : .secondary)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(tr("Drag files or folders here to add to queue", "将文件或文件夹拖放到此处加入待发送队列"))
                            .font(.subheadline.weight(.medium))
                        Text(
                            model.manualTargetAddr.isEmpty
                                ? tr("Or drop directly onto a nearby device card below to send immediately.", "也可直接拖放到下方任意在线设备卡片上立即发送。")
                                : tr("Target set: \(model.manualTargetAddr)", "当前目标：\(model.manualTargetAddr)")
                        )
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    }
                    Spacer()
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 12)
            }
            .dropDestination(for: URL.self) { urls, _ in
                guard !urls.isEmpty else { return false }
                model.stageURLs(urls)
                return true
            } isTargeted: { targeted in
                isDropTargeted = targeted
            }
        }
        .padding(16)
        .background(.quaternary.opacity(0.22), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
        )
    }

    private var discoveredPeersSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(tr("Nearby Devices (LAN mDNS)", "附近发现的设备（局域网 mDNS）"))
                    .font(.headline)
                Spacer()
                Text(tr("\(model.peers.count) online", "\(model.peers.count) 台在线"))
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }

            if model.peers.isEmpty {
                HStack(spacing: 10) {
                    Image(systemName: "wifi")
                        .foregroundStyle(.secondary)
                    Text(tr("No nearby Nearlane devices discovered yet. Ensure both devices are on the same LAN, or enter IP:Port above.", "暂未自动发现附近 Nearlane 设备。请确认双方在同一局域网并打开 Nearlane，或直接在上方输入对方 IP:端口 发送。"))
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                }
                .padding(14)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(.quaternary.opacity(0.2), in: RoundedRectangle(cornerRadius: 10))
            } else {
                ForEach(model.peers) { peer in
                    HStack(spacing: 12) {
                        Image(systemName: peer.is_fleet_hint ? "checkmark.shield.fill" : "laptopcomputer")
                            .font(.title3)
                            .foregroundStyle(peer.is_fleet_hint ? Color.nearlaneVermilion : .secondary)
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 6) {
                                Text(peer.device_name ?? tr("Fleet Device", "自有设备"))
                                    .font(.body.weight(.semibold))
                                Text(peer.is_fleet_hint ? tr("My Fleet", "自有设备") : tr("Guest", "访客"))
                                    .font(.caption2.bold())
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 2)
                                    .background(
                                        (peer.is_fleet_hint ? Color.nearlaneVermilion : Color.secondary).opacity(0.15),
                                        in: Capsule()
                                    )
                            }
                            Text(peer.addresses.first ?? "")
                                .font(.caption.monospaced())
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                        if !peer.is_fleet_hint, let addr = peer.addresses.first {
                            Button(tr("Trust as Fleet", "设为自有")) {
                                model.requestSasPairing(to: addr, displayName: peer.device_name ?? addr)
                            }
                            .buttonStyle(.bordered)
                            .tint(Color.nearlaneVermilion)
                        }
                        Button(tr("Select", "选为目标")) {
                            if let addr = peer.addresses.first {
                                model.manualTargetAddr = addr
                            }
                        }
                        if !model.stagedItems.isEmpty {
                            Button(tr("Send (\(model.stagedItems.count))", "发送（\(model.stagedItems.count) 项）")) {
                                if let addr = peer.addresses.first {
                                    model.manualTargetAddr = addr
                                    model.sendStagedItems(to: addr, fleetSPKI: peer.known_spki_hash)
                                }
                            }
                            .buttonStyle(.borderedProminent)
                            .disabled(model.isSending)
                        } else {
                            Button(tr("Send Files…", "发送文件…")) {
                                if let addr = peer.addresses.first {
                                    model.pickAndSendFiles(to: addr, fleetSPKI: peer.known_spki_hash)
                                }
                            }
                            .buttonStyle(.borderedProminent)
                            .disabled(model.isSending)
                        }
                    }
                    .padding(12)
                    .background(.background, in: RoundedRectangle(cornerRadius: 10))
                    .overlay(
                        RoundedRectangle(cornerRadius: 10)
                            .strokeBorder(
                                model.manualTargetAddr == peer.addresses.first
                                    ? Color.nearlaneVermilion.opacity(0.65)
                                    : Color.primary.opacity(0.08),
                                lineWidth: model.manualTargetAddr == peer.addresses.first ? 1.5 : 1
                            )
                    )
                    .dropDestination(for: URL.self) { urls, _ in
                        guard let addr = peer.addresses.first, !urls.isEmpty else { return false }
                        model.sendFiles(to: addr, fleetSPKI: peer.known_spki_hash, urls: urls)
                        return true
                    }
                }
            }
        }
    }

    private var fleetSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(tr("My Fleet (Pinned ECDSA P-256)", "自有设备名册（固定 ECDSA P-256 证书）"))
                .font(.headline)

            if model.fleet.isEmpty {
                Text(tr("No paired Fleet devices yet. Open Pair Device to link your phone or workstation.", "暂无已配对的自有设备，可前往左侧「配对新设备」扫码绑定。"))
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
            } else {
                ForEach(model.fleet) { member in
                    let isSelf = member.spki_hash == model.status?.spki_hash
                    HStack(spacing: 12) {
                        Image(systemName: isSelf ? "desktopcomputer" : "checkmark.seal.fill")
                            .foregroundStyle(isSelf ? .secondary : Color.nearlaneVermilion)
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 6) {
                                Text(member.device_name).font(.body.weight(.medium))
                                if isSelf {
                                    Text(tr("This Mac", "本机"))
                                        .font(.caption2.bold())
                                        .padding(.horizontal, 6)
                                        .padding(.vertical, 2)
                                        .background(Color.secondary.opacity(0.16), in: Capsule())
                                }
                            }
                            Text(String(member.spki_hash.prefix(24)) + "…")
                                .font(.caption.monospaced())
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                        if !isSelf {
                            Button(role: .destructive) {
                                model.revokeMember(member.spki_hash)
                            } label: {
                                Text(tr("Revoke", "吊销"))
                            }
                        }
                    }
                    .padding(12)
                    .background(.background, in: RoundedRectangle(cornerRadius: 10))
                    .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Color.primary.opacity(0.08)))
                    .dropDestination(for: URL.self) { urls, _ in
                        guard !isSelf, !urls.isEmpty else { return false }
                        model.enqueueOffline(urls, forFleet: member)
                        return true
                    }
                }
            }
        }
    }
}

// MARK: - Guest Offers View

struct GuestOffersView: View {
    @ObservedObject var model: NearlaneViewModel

    var body: some View {
        if model.guestOffers.isEmpty {
            ContentUnavailableView(
                tr("No Pending Guest Transfers", "暂无待确认的访客传入请求"),
                systemImage: "person.wave.2",
                description: Text(tr("Incoming transfers from unpaired nearby devices will appear here with a 6-digit SAS verification code.", "来自未配对附近设备的传入文件会在此显示 6 位 SAS 比对码，由你确认接收或拒绝。"))
            )
        } else {
            List(model.guestOffers) { offer in
                VStack(alignment: .leading, spacing: 10) {
                    HStack {
                        Text(offer.peer_name).font(.headline)
                        Spacer()
                        Text("SAS \(offer.sas_code)")
                            .font(.system(.title3, design: .monospaced).bold())
                            .padding(.horizontal, 10)
                            .padding(.vertical, 3)
                            .background(Color.nearlaneVermilion.opacity(0.16), in: Capsule())
                            .foregroundStyle(Color.nearlaneVermilion)
                    }
                    if offer.is_pairing_request == true {
                        Text(tr("Confirm this 6-digit SAS code matches on both devices to pair as My Fleet (future transfers auto-accept without prompting).", "请核对双方 6 位验证码一致，确认后互为「自有设备」，此后互传文件与文本将免弹窗自动接收。"))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    } else {
                        Text(tr("Compare this 6-digit verification code on both devices before accepting.", "接受前请在两台设备上核对 6 位比对码是否一致，以防局域网中间人攻击。"))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        if offer.has_executable {
                            Label(tr("Contains executable file — macOS quarantine attribute will be strictly enforced.", "包含可执行文件，落盘后将强制保留系统隔离标记。"), systemImage: "exclamationmark.triangle.fill")
                                .foregroundStyle(.orange)
                                .font(.caption.bold())
                        }
                        ForEach(offer.top_level_names, id: \.self) { rawName in
                            let safe = sanitizeDisplayFilename(rawName)
                            let url = URL(fileURLWithPath: safe)
                            HStack {
                                Text(url.deletingPathExtension().lastPathComponent)
                                if !url.pathExtension.isEmpty {
                                    Text(".\(url.pathExtension)")
                                        .font(.caption.monospaced().bold())
                                        .padding(.horizontal, 6)
                                        .padding(.vertical, 2)
                                        .background(Color.orange.opacity(0.2), in: Capsule())
                                }
                            }
                        }
                        Text("\(offer.total_entries) \(tr("items", "项")) · \(formatBinaryBytes(offer.total_bytes))")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    HStack(spacing: 10) {
                        Button(offer.is_pairing_request == true ? tr("Confirm Pair", "确认配对") : tr("Accept", "接受")) {
                            model.respondGuest(offerID: offer.offer_id, accept: true, block: false, isPairing: offer.is_pairing_request == true)
                        }
                        .buttonStyle(.borderedProminent)
                        Button(tr("Decline", "拒绝")) {
                            model.respondGuest(offerID: offer.offer_id, accept: false, block: false, isPairing: offer.is_pairing_request == true)
                        }
                        Button(tr("Block Device", "屏蔽设备"), role: .destructive) {
                            model.respondGuest(offerID: offer.offer_id, accept: false, block: true)
                        }
                    }
                }
                .padding(.vertical, 8)
            }
        }
    }
}

// MARK: - Pairing View

struct PairingView: View {
    @ObservedObject var model: NearlaneViewModel

    var body: some View {
        ScrollView {
            VStack(spacing: 20) {
                VStack(spacing: 12) {
                    Text(tr("Pair a New Fleet Device", "配对新自有设备"))
                        .font(.title2.bold())
                    Text(tr("Open a 120-second encrypted pairing window so another Nearlane device can scan or paste the URI.", "开启 120 秒限时加密配对窗口，在另一台 Nearlane 设备上扫码或粘贴配对链接即可免确认互传。"))
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                        .frame(maxWidth: 520)

                    Button(tr("Open 120s Pairing Window", "开启 120 秒配对窗口")) {
                        model.openPairing()
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.large)
                    .disabled(model.status == nil)

                    if let p = model.pairing {
                        if let qrImage = generateQRCode(from: p.qr_uri) {
                            Image(nsImage: qrImage)
                                .interpolation(.none)
                                .resizable()
                                .frame(width: 210, height: 210)
                                .padding(12)
                                .background(Color.white, in: RoundedRectangle(cornerRadius: 14))
                                .accessibilityLabel("Nearlane QR pairing code")
                        }
                        HStack {
                            Text(p.qr_uri)
                                .font(.caption.monospaced())
                                .lineLimit(2)
                                .textSelection(.enabled)
                            Button(tr("Copy", "复制")) {
                                model.copyToPasteboard(p.qr_uri, label: tr("pairing URI", "配对链接"))
                            }
                        }
                        .frame(maxWidth: 560)
                    }
                }
                .padding(20)
                .frame(maxWidth: 620)
                .background(.quaternary.opacity(0.25), in: RoundedRectangle(cornerRadius: 14))

                VStack(alignment: .leading, spacing: 10) {
                    Text(tr("Join Another Device's Fleet", "加入另一台设备的自有设备名册"))
                        .font(.headline)
                    TextField("nearlane://pair?v=1&spki=...", text: $model.joinQRInput)
                        .textFieldStyle(.roundedBorder)
                    HStack {
                        TextField(tr("Optional IP:Port override (leave blank to auto-detect)", "可选：指定 IP:端口（留空自动识别）"), text: $model.joinAddrOverride)
                            .textFieldStyle(.roundedBorder)
                        Button(tr("Join Fleet", "加入配对")) {
                            model.joinPairingQR()
                        }
                        .buttonStyle(.borderedProminent)
                        .disabled(model.status == nil || model.joinQRInput.trimmingCharacters(in: .whitespaces).isEmpty)
                    }
                }
                .padding(20)
                .frame(maxWidth: 620)
                .background(.quaternary.opacity(0.25), in: RoundedRectangle(cornerRadius: 14))
            }
            .padding(24)
            .frame(maxWidth: .infinity)
        }
    }

    private func generateQRCode(from string: String) -> NSImage? {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(string.utf8)
        filter.correctionLevel = "M"
        guard let output = filter.outputImage else { return nil }
        let scaled = output.transformed(by: CGAffineTransform(scaleX: 8, y: 8))
        let rep = NSCIImageRep(ciImage: scaled)
        let img = NSImage(size: rep.size)
        img.addRepresentation(rep)
        return img
    }
}

// MARK: - History View

struct HistoryView: View {
    @ObservedObject var model: NearlaneViewModel

    var body: some View {
        if model.history.isEmpty {
            ContentUnavailableView(
                tr("No Transfer History Yet", "暂无传输记录"),
                systemImage: "clock.arrow.circlepath",
                description: Text(tr("Completed sends and received files will appear here.", "完成发送或接收的文件记录会保存在本地数据库并在此展示。"))
            )
        } else {
            List(model.history) { item in
                HStack(spacing: 12) {
                    Image(systemName: item.direction == "send" ? "arrow.up.circle.fill" : "arrow.down.circle.fill")
                        .font(.title3)
                        .foregroundStyle(item.direction == "send" ? Color.nearlaneVermilion : .green)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("\(item.peer_name) · \(item.trust_mode)")
                            .font(.body.weight(.medium))
                        Text(tr(
                            "\(item.committed_entries) saved, \(item.rejected_entries) rejected · \(formatBinaryBytes(item.total_bytes))",
                            "已保存 \(item.committed_entries) 项，拒收 \(item.rejected_entries) 项 · \(formatBinaryBytes(item.total_bytes))"
                        ))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    }
                    Spacer()
                    if let dest = item.dest_path, !dest.isEmpty {
                        Button(tr("Show in Finder", "在 Finder 中显示")) {
                            NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: dest)])
                        }
                        .controlSize(.small)
                    }
                    Text(item.status)
                        .font(.caption.bold())
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .background(Color.secondary.opacity(0.14), in: Capsule())
                }
                .padding(.vertical, 4)
            }
        }
    }
}

// MARK: - Link Doctor View

struct LinkDoctorView: View {
    @ObservedObject var model: NearlaneViewModel

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                HStack {
                    Text(tr("Link Doctor", "链路诊断")).font(.title2.bold())
                    Spacer()
                    Button(tr("Export Diagnostics Bundle", "导出诊断包")) {
                        model.exportDiagnostics()
                    }
                    .disabled(model.status == nil)
                }

                if let doc = model.doctor {
                    VStack(alignment: .leading, spacing: 8) {
                        Text(tr("Listening UDP Port: \(doc.listen_port) · Discovered Peers: \(doc.discovered_peer_count)", "监听 UDP 端口：\(doc.listen_port) · 已发现设备：\(doc.discovered_peer_count)"))
                            .font(.subheadline.weight(.medium))

                        ForEach(doc.interfaces) { iface in
                            HStack {
                                Image(systemName: iface.kind.lowercased().contains("wifi") ? "wifi" : "network")
                                    .foregroundStyle(Color.nearlaneVermilion)
                                Text(iface.name).font(.body.monospaced().bold())
                                Text("(\(iface.kind))").foregroundStyle(.secondary)
                                Spacer()
                                Text("\(iface.ip):\(doc.listen_port)").font(.body.monospaced())
                            }
                            .padding(10)
                            .background(.background, in: RoundedRectangle(cornerRadius: 8))
                        }
                    }
                    .padding(14)
                    .background(.quaternary.opacity(0.25), in: RoundedRectangle(cornerRadius: 12))

                    if !doc.issues.isEmpty {
                        Text(tr("Diagnostic Hints", "检测提示")).font(.headline)
                        ForEach(doc.issues) { issue in
                            HStack(spacing: 10) {
                                Image(systemName: "exclamationmark.circle.fill").foregroundStyle(.orange)
                                Text(localizedDoctorIssue(issue.i18n_key, port: doc.listen_port))
                                    .font(.subheadline)
                                Spacer()
                                if issue.fix_action == "OpenLocalNetworkSettings" {
                                    Button(tr("Open Local Network Settings", "打开本地网络权限设置")) {
                                        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_LocalNetwork") {
                                            NSWorkspace.shared.open(url)
                                        }
                                    }
                                }
                            }
                            .padding(12)
                            .background(.quaternary.opacity(0.25), in: RoundedRectangle(cornerRadius: 10))
                        }
                    }
                } else {
                    Text(tr("Daemon is offline. Start nearlaned to run Link Doctor.", "后台引擎未运行，请先启动本地引擎。"))
                        .foregroundStyle(.secondary)
                }
            }
            .padding(22)
        }
    }

    private func localizedDoctorIssue(_ key: String, port: UInt16) -> String {
        switch key {
        case "doctor-issue-vpn":
            return tr("An active VPN interface may be intercepting local subnet routes.", "已启用的 VPN 网卡可能接管了局域网路由。")
        case "doctor-no-peers":
            return tr("No nearby devices detected on local interfaces.", "本地网卡上暂未发现附近设备。")
        case "doctor-issue-firewall":
            return tr("Local firewall may be blocking UDP port \(port) or mDNS (UDP 5353).", "本地防火墙可能拦截了 UDP 端口 \(port) 或 mDNS（UDP 5353）。")
        case "doctor-issue-local-network-permission":
            return tr("Local Network permission may need to be enabled in macOS Privacy settings.", "请在 macOS「隐私与安全性 → 本地网络」中允许 Nearlane 访问本地网络。")
        default:
            return key
        }
    }
}

// MARK: - Settings View

struct SettingsView: View {
    @ObservedObject var model: NearlaneViewModel

    var body: some View {
        Form {
            Section(tr("Local Engine", "本地引擎")) {
                HStack {
                    Text(tr("IPC Endpoint", "本地 IPC 套接字"))
                    Spacer()
                    Text(NearlaneIPCClient.shared.defaultEndpoint())
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                        .textSelection(.enabled)
                }
                HStack {
                    Text(tr("Receive Directory", "文件接收目录"))
                    Spacer()
                    Button(tr("Show in Finder", "在 Finder 中打开")) {
                        model.openReceiveDirectory()
                    }
                }
                Button(tr("Restart Local Daemon (nearlaned)", "重启本地引擎 (nearlaned)")) {
                    model.restartDaemon()
                }
            }

            Section(tr("Visibility", "发现可见性")) {
                HStack {
                    Button(tr("Everyone", "所有人可见")) { model.setVisibility("Everyone") }
                    Button(tr("Fleet Only", "仅自有设备可见")) { model.setVisibility("FleetOnly") }
                    Button(tr("Stealth", "隐身")) { model.setVisibility("Stealth") }
                }
            }

            Section(tr("System Integration", "系统集成")) {
                Toggle(tr("Start Nearlane at Login (SMAppService)", "开机自动启动 Nearlane (SMAppService)"), isOn: Binding(
                    get: { model.launchAtLogin },
                    set: { model.toggleLaunchAgent($0) }
                ))
            }

            Section(tr("Updates", "更新")) {
                HStack {
                    Text(tr("Current Version", "当前版本"))
                    Spacer()
                    Text("v\(model.currentAppVersion)")
                        .font(.body.monospaced())
                        .foregroundStyle(.secondary)
                }
                if let msg = model.updateStatusText {
                    Text(msg)
                        .font(.caption)
                        .foregroundStyle(model.updateHasNewer ? Color.nearlaneVermilion : .secondary)
                }
                HStack(spacing: 10) {
                    Button {
                        model.checkForUpdatesManual()
                    } label: {
                        HStack(spacing: 6) {
                            if model.isCheckingUpdate {
                                ProgressView().controlSize(.small)
                            }
                            Text(model.isCheckingUpdate ? tr("Checking…", "正在检查…") : tr("Check for Updates", "检查更新"))
                        }
                    }
                    .disabled(model.isCheckingUpdate)

                    if model.updateHasNewer, let dmgURL = model.updateDownloadURL {
                        Button(tr("Download Update (.dmg)", "下载新版本 (.dmg)")) {
                            NSWorkspace.shared.open(dmgURL)
                        }
                        .buttonStyle(.borderedProminent)
                    }

                    Button(tr("Open GitHub Releases", "打开 Releases 页面")) {
                        NSWorkspace.shared.open(model.updateReleaseURL)
                    }
                }
            }
        }
        .formStyle(.grouped)
        .padding()
    }
}

// MARK: - Non-Activating Floating Drop Dock View

struct FloatingDropDockView: View {
    @ObservedObject var model: NearlaneViewModel
    let onClose: () -> Void

    var body: some View {
        VStack(spacing: 10) {
            HStack(spacing: 10) {
                ZStack {
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .fill(Color.nearlaneVermilion)
                        .frame(width: 26, height: 26)
                    NearDockMark().fill(.white).frame(width: 16, height: 16)
                }
                VStack(alignment: .leading, spacing: 1) {
                    Text(tr("Nearlane Drop Dock", "Nearlane 悬浮舱"))
                        .font(.caption.bold())
                    Text(tr("Drop files onto any target device", "将文件拖放到任意目标设备"))
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Button(action: onClose) {
                    Image(systemName: "xmark.circle.fill")
                        .foregroundStyle(.secondary)
                }
                .buttonStyle(.plain)
            }

            if model.peers.isEmpty && model.fleet.count <= 1 {
                HStack(spacing: 8) {
                    Image(systemName: "wifi").foregroundStyle(.secondary)
                    Text(tr("Waiting for nearby LAN devices…", "正在等待附近局域网设备上线…"))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity, minHeight: 68)
                .background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: 12))
            } else {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 10) {
                        ForEach(model.peers) { peer in
                            VStack(spacing: 4) {
                                Image(systemName: "laptopcomputer").font(.title3)
                                Text(peer.device_name ?? tr("Device", "设备"))
                                    .font(.caption.bold()).lineLimit(1)
                                Text(tr("Online", "在线"))
                                    .font(.caption2).foregroundStyle(.green)
                            }
                            .frame(width: 92, height: 74)
                            .background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: 12))
                            .dropDestination(for: URL.self) { items, _ in
                                guard let addr = peer.addresses.first else { return false }
                                model.sendFiles(to: addr, fleetSPKI: peer.known_spki_hash, urls: items)
                                return true
                            }
                        }
                        ForEach(model.fleet.filter { $0.spki_hash != model.status?.spki_hash }) { member in
                            VStack(spacing: 4) {
                                Image(systemName: "tray.and.arrow.down").font(.title3)
                                Text(member.device_name).font(.caption.bold()).lineLimit(1)
                                Text(tr("Offline Staged", "离线暂存"))
                                    .font(.caption2).foregroundStyle(.orange)
                            }
                            .frame(width: 92, height: 74)
                            .background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: 12))
                            .dropDestination(for: URL.self) { items, _ in
                                model.enqueueOffline(items, forFleet: member)
                                return true
                            }
                        }
                    }
                }
            }
        }
        .padding(14)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 18, style: .continuous)
                .strokeBorder(Color.nearlaneVermilion.opacity(0.35), lineWidth: 1)
        )
    }
}

// MARK: - Category Send Tile & Text Composer Sheet

struct SendCategoryTile: View {
    let icon: String
    let title: String
    let subtitle: String
    let disabled: Bool
    let action: () -> Void
    @State private var isHovering = false

    var body: some View {
        Button(action: action) {
            VStack(spacing: 7) {
                Image(systemName: icon)
                    .font(.system(size: 22, weight: .semibold))
                    .foregroundStyle(disabled ? Color.secondary : Color.nearlaneVermilion)
                Text(title)
                    .font(.headline)
                    .foregroundStyle(disabled ? .secondary : .primary)
                Text(subtitle)
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity)
            .padding(.vertical, 14)
            .padding(.horizontal, 8)
            .background(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .fill(isHovering && !disabled ? Color.nearlaneVermilion.opacity(0.09) : Color(nsColor: .controlBackgroundColor))
            )
            .overlay(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .strokeBorder(
                        isHovering && !disabled ? Color.nearlaneVermilion.opacity(0.45) : Color.primary.opacity(0.09),
                        lineWidth: 1
                    )
            )
        }
        .buttonStyle(.plain)
        .disabled(disabled)
        .onHover { hovering in
            isHovering = hovering
        }
    }
}

struct TextComposerSheet: View {
    @ObservedObject var model: NearlaneViewModel
    @Binding var isPresented: Bool
    @State private var draft: String = ""

    private var resolvedTarget: (addr: String, spki: String?)? {
        let manual = model.manualTargetAddr.trimmingCharacters(in: .whitespacesAndNewlines)
        if !manual.isEmpty {
            let spki = model.peers.first(where: { $0.addresses.first == manual })?.known_spki_hash
            return (manual, spki)
        }
        if let first = model.peers.first, let addr = first.addresses.first {
            return (addr, first.known_spki_hash)
        }
        return nil
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Label(tr("Send Text", "发送文本"), systemImage: "text.alignleft")
                    .font(.title3.bold())
                    .foregroundStyle(Color.nearlaneVermilion)
                Spacer()
                Button {
                    if let clip = NSPasteboard.general.string(forType: .string), !clip.isEmpty {
                        draft = clip
                    }
                } label: {
                    Label(tr("Paste", "粘贴剪贴板"), systemImage: "doc.on.clipboard")
                }
                .controlSize(.small)
            }

            TextEditor(text: $draft)
                .font(.system(.body, design: .monospaced))
                .frame(minHeight: 160)
                .padding(6)
                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 10))
                .overlay(
                    RoundedRectangle(cornerRadius: 10)
                        .strokeBorder(Color.primary.opacity(0.12), lineWidth: 1)
                )

            if let target = resolvedTarget {
                HStack(spacing: 6) {
                    Image(systemName: "arrow.right.circle.fill")
                        .foregroundStyle(Color.nearlaneVermilion)
                    Text(tr("Direct send target: \(target.addr)", "直接发送目标：\(target.addr)"))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            } else {
                Text(tr("No target selected yet — add to queue, then tap any device.", "尚未选择目标设备，可先「加入待发送队列」，再点选设备发送。"))
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }

            HStack {
                Button(tr("Cancel", "取消")) {
                    isPresented = false
                }
                .keyboardShortcut(.cancelAction)
                Spacer()
                Button(tr("Add to Queue", "加入待发送队列")) {
                    model.stageText(draft, isClipboard: false)
                    isPresented = false
                }
                .disabled(draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                Button(tr("Send Now", "立即发送")) {
                    if let target = resolvedTarget {
                        model.sendText(to: target.addr, fleetSPKI: target.spki, text: draft, isClipboard: false)
                        isPresented = false
                    }
                }
                .buttonStyle(.borderedProminent)
                .disabled(draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || resolvedTarget == nil || model.isSending)
            }
        }
        .padding(20)
        .frame(width: 480)
        .onAppear {
            draft = model.textToSend
        }
    }
}
