import SwiftUI
import PhotosUI
import UniformTypeIdentifiers

// MARK: - App Entry Point (Modern @Observable + Scene Lifecycle)

@main
struct NearlaneiOSApp: App {
    @State private var coordinator = NearlaneMobileCoordinator()
    @Environment(\.scenePhase) private var scenePhase

    var body: some Scene {
        WindowGroup {
            NearlaneRootTabView()
                .environment(coordinator)
                .onChange(of: scenePhase) { _, phase in
                    switch phase {
                    case .active:
                        coordinator.startForegroundListening()
                        coordinator.absorbShareOutbox()
                    case .background:
                        coordinator.scheduleContinuedProcessingIfNeeded()
                    default:
                        break
                    }
                }
        }
    }
}

// MARK: - Root Tab Shell (iOS 18+ Tab API + iOS 26 Native Bottom Accessory)

enum NearlaneTab: Hashable {
    case nearby
    case inbox
    case settings
}

struct NearlaneRootTabView: View {
    @Environment(NearlaneMobileCoordinator.self) private var coordinator
    @State private var selectedTab: NearlaneTab = .nearby
    @State private var activeSheet: NearlaneActiveSheet?
    @State private var manualAddressDraft = ""

    // System picker states
    @State private var showFileImporter = false
    @State private var showFolderImporter = false
    @State private var showPhotosPicker = false
    @State private var pickedPhotoItems: [PhotosPickerItem] = []
    @State private var directSendTarget: DirectSendTarget?

    private func triggerPicker(_ category: NearlaneCategory, target: DirectSendTarget?) {
        switch category {
        case .clipboard:
            coordinator.handleClipboard(directTarget: target)
        case .text:
            let peer = target.flatMap { tgt in
                coordinator.discoveredPeers.first { $0.preferredAddress == tgt.address }
            }
            scheduleAfterSheetDismiss {
                activeSheet = .textComposer(peer)
            }
        case .file:
            directSendTarget = target
            scheduleAfterSheetDismiss {
                showFileImporter = true
            }
        case .folder:
            directSendTarget = target
            scheduleAfterSheetDismiss {
                showFolderImporter = true
            }
        case .media:
            directSendTarget = target
            scheduleAfterSheetDismiss {
                showPhotosPicker = true
            }
        }
    }

    /// Ensures a previous modal sheet finishes dismissing before presenting a system picker.
    private func scheduleAfterSheetDismiss(_ work: @escaping @MainActor () -> Void) {
        Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(220))
            work()
        }
    }

    var body: some View {
        TabView(selection: $selectedTab) {
            Tab(tr("Nearby", "附近"), systemImage: "dot.radiowaves.left.and.right", value: NearlaneTab.nearby) {
                NearbyHomeView(
                    onTapPeer: { peer in
                        guard let addr = peer.preferredAddress else { return }
                        if !coordinator.stagedItems.isEmpty {
                            coordinator.sendStagedItems(to: addr, displayName: peer.displayName, fleetSpkiHex: peer.known_spki_hash)
                        } else {
                            activeSheet = .peerAction(peer)
                        }
                    },
                    onDockCategory: { category in
                        switch category {
                        case .clipboard:
                            coordinator.handleClipboard(directTarget: nil)
                        case .text:
                            activeSheet = .textComposer(nil)
                        case .file:
                            directSendTarget = nil
                            showFileImporter = true
                        case .folder:
                            directSendTarget = nil
                            showFolderImporter = true
                        case .media:
                            directSendTarget = nil
                            showPhotosPicker = true
                        }
                    },
                    onTapManualIp: { activeSheet = .manualIp }
                )
            }

            Tab(tr("Inbox", "记录"), systemImage: "tray.and.arrow.down.fill", value: NearlaneTab.inbox) {
                InboxView(onShareFile: { url in activeSheet = .shareFile(url) })
            }
            .badge(coordinator.receivedTexts.count)

            Tab(tr("Settings", "设置"), systemImage: "slider.horizontal.3", value: NearlaneTab.settings) {
                SettingsView(
                    onTapVisibility: { activeSheet = .visibility },
                    onOpenPairing: {
                        coordinator.openPairingWindow()
                        activeSheet = .pairOpen
                    },
                    onOpenJoinPairing: { activeSheet = .pairJoin }
                )
            }
            .badge(coordinator.updateHasNewer ? Text("!") : nil)
        }
        .tint(NearlaneColor.brand)
        .tabViewBottomAccessory {
            NearlaneTabBottomAccessory(
                onTapPresence: { activeSheet = .visibility },
                onOpenInbox: { selectedTab = .inbox }
            )
        }
        .sensoryFeedback(.selection, trigger: selectedTab)
        .sensoryFeedback(.success, trigger: coordinator.completionFeedbackCounter)
        // Calm floating semantic toast at top
        .overlay(alignment: .top) {
            if let toast = coordinator.toast {
                NearlaneToastPill(toast: toast)
                    .padding(.top, 8)
                    .padding(.horizontal, 20)
                    .transition(.move(edge: .top).combined(with: .opacity))
            }
        }
        // Unified contextual sheets
        .sheet(item: $activeSheet) { sheet in
            switch sheet {
            case .peerAction(let peer):
                PeerActionSheet(
                    peer: peer,
                    busy: coordinator.isSending,
                    onSelectCategory: { cat in
                        guard let addr = peer.preferredAddress else { return }
                        let tgt = DirectSendTarget(address: addr, displayName: peer.displayName, spkiHex: peer.known_spki_hash)
                        triggerPicker(cat, target: tgt)
                    },
                    onPairAsFleet: {
                        guard let addr = peer.preferredAddress else { return }
                        coordinator.requestSasPairing(to: addr, displayName: peer.displayName)
                    }
                )
            case .visibility:
                VisibilityAndIdentitySheet()
            case .textComposer(let peer):
                TextComposerSheet(targetPeer: peer)
            case .manualIp:
                ManualIpSheet(addressDraft: $manualAddressDraft) { addr in
                    if !coordinator.stagedItems.isEmpty {
                        coordinator.sendStagedItems(to: addr, displayName: addr)
                    } else {
                        directSendTarget = DirectSendTarget(address: addr, displayName: addr, spkiHex: nil)
                        scheduleAfterSheetDismiss { showFileImporter = true }
                    }
                }
            case .pairOpen:
                PairOpenSheet()
            case .pairJoin:
                PairJoinSheet()
            case .shareFile(let url):
                ActivityShareSheet(items: [url])
                    .ignoresSafeArea()
            }
        }
        // Global High-Trust SAS Verification Sheet (Guest transfer OR 1-tap Fleet pairing)
        .sheet(
            item: Binding<MobileGuestOfferDTO?>(
                get: { coordinator.guestOffers.first },
                set: { _ in }
            )
        ) { offer in
            SasApprovalSheet(
                offer: offer,
                onAccept: { coordinator.respondGuestOffer(offerId: offer.offer_id, accept: true, isPairing: offer.isPairing) },
                onDecline: { coordinator.respondGuestOffer(offerId: offer.offer_id, accept: false, isPairing: offer.isPairing) }
            )
        }
        // System Pickers (Files / Folder / Photos & Videos)
        .fileImporter(
            isPresented: $showFileImporter,
            allowedContentTypes: [.item],
            allowsMultipleSelection: true
        ) { result in
            let target = directSendTarget
            directSendTarget = nil
            if case .success(let urls) = result {
                coordinator.stageImportedFiles(urls, directTarget: target)
            }
        }
        .fileImporter(
            isPresented: $showFolderImporter,
            allowedContentTypes: [.folder],
            allowsMultipleSelection: false
        ) { result in
            let target = directSendTarget
            directSendTarget = nil
            if case .success(let urls) = result, let folder = urls.first {
                coordinator.stageImportedFolder(folder, directTarget: target)
            }
        }
        .photosPicker(
            isPresented: $showPhotosPicker,
            selection: $pickedPhotoItems,
            maxSelectionCount: 50,
            matching: .any(of: [.images, .videos])
        )
        .onChange(of: pickedPhotoItems) { _, newItems in
            guard !newItems.isEmpty else { return }
            let target = directSendTarget
            directSendTarget = nil
            coordinator.stagePhotoPickerItems(newItems, directTarget: target)
            pickedPhotoItems = []
        }
        .onAppear {
            coordinator.startForegroundListening()
        }
    }
}

// MARK: - Destination 1: Unified Nearby Radar & Thumb-Zone Quick Send Home

struct NearbyHomeView: View {
    @Environment(NearlaneMobileCoordinator.self) private var coordinator
    let onTapPeer: (MobilePeerDTO) -> Void
    let onDockCategory: (NearlaneCategory) -> Void
    let onTapManualIp: () -> Void

    @ScaledMetric(relativeTo: .headline) private var emblemSize: CGFloat = 30

    var body: some View {
        NavigationStack {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 16) {
                    // Inline Incoming Text / Clipboard Spotlight (zero clutter when idle)
                    if let latestText = coordinator.receivedTexts.first {
                        ReceivedTextCardView(
                            snippet: latestText,
                            onCopy: { coordinator.copyText(latestText.text) },
                            onDismiss: { coordinator.dismissReceivedText(latestText.transfer_id_hex) }
                        )
                    }

                    // Nearby Devices Header
                    HStack {
                        Text(
                            coordinator.stagedItems.isEmpty
                                ? tr("Nearby Devices", "附近设备")
                                : tr("Tap a device to send (\(coordinator.stagedItems.count))", "点选设备发送（已选 \(coordinator.stagedItems.count) 项）")
                        )
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(coordinator.stagedItems.isEmpty ? Color.secondary : NearlaneColor.brand)

                        Spacer()

                        if !coordinator.sortedPeers.isEmpty {
                            HStack(spacing: 5) {
                                Circle()
                                    .fill(NearlaneColor.trust)
                                    .frame(width: 7, height: 7)
                                Text(tr("\(coordinator.sortedPeers.count) online", "\(coordinator.sortedPeers.count) 台在线"))
                                    .font(.caption.weight(.medium))
                                    .foregroundStyle(NearlaneColor.trust)
                            }
                        }
                    }
                    .padding(.horizontal, 4)

                    if coordinator.sortedPeers.isEmpty {
                        RadarEmptyStateView(
                            isStealth: coordinator.visibilityMode == "Stealth",
                            onRefresh: { coordinator.refreshFromEngine() },
                            onManualIp: onTapManualIp
                        )
                    } else {
                        ForEach(coordinator.sortedPeers) { peer in
                            NearbyPeerCard(
                                peer: peer,
                                stagedCount: coordinator.stagedItems.count,
                                disabled: coordinator.isSending
                            ) {
                                onTapPeer(peer)
                            }
                        }
                    }
                }
                .padding(.horizontal, 16)
                .padding(.top, 12)
                .padding(.bottom, 16)
            }
            .scrollIndicators(.hidden)
            .refreshable { coordinator.refreshFromEngine() }
            .background(NearlaneColor.canvas)
            .safeAreaInset(edge: .bottom, spacing: 0) {
                ThumbZoneQuickSendDock(
                    onCategory: onDockCategory
                )
            }
            .toolbarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    HStack(spacing: 10) {
                        RoundedRectangle(cornerRadius: 8)
                            .fill(coordinator.visibilityMode == "Stealth" ? Color.secondary.opacity(0.2) : NearlaneColor.brand)
                            .frame(width: emblemSize, height: emblemSize)
                            .overlay {
                                NearDockMark()
                                    .fill(coordinator.visibilityMode == "Stealth" ? Color.secondary : Color.white)
                                    .padding(6)
                            }
                        Text(coordinator.deviceName)
                            .font(.headline)
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                    }
                }
                ToolbarItemGroup(placement: .topBarTrailing) {
                    Button(action: onTapManualIp) {
                        Image(systemName: "keyboard")
                    }
                    .accessibilityLabel(tr("Manual IP Direct", "手动输入 IP"))

                    Button {
                        coordinator.refreshFromEngine()
                    } label: {
                        Image(systemName: "arrow.clockwise")
                    }
                    .accessibilityLabel(tr("Refresh nearby devices", "刷新附近设备"))
                }
            }
        }
    }
}

private struct NearbyPeerCard: View {
    let peer: MobilePeerDTO
    let stagedCount: Int
    let disabled: Bool
    let action: () -> Void

    @ScaledMetric(relativeTo: .title3) private var avatarSize: CGFloat = 46

    var body: some View {
        Button(action: action) {
            HStack(spacing: 14) {
                Circle()
                    .fill(peer.is_fleet_hint ? NearlaneColor.trust.opacity(0.14) : NearlaneColor.surfaceSubtle)
                    .frame(width: avatarSize, height: avatarSize)
                    .overlay {
                        Image(systemName: peer.is_fleet_hint ? "checkmark.shield.fill" : (peer.isPhoneLike ? "iphone" : "laptopcomputer"))
                            .font(.title3.weight(.semibold))
                            .foregroundStyle(peer.is_fleet_hint ? NearlaneColor.trust : .primary)
                    }

                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 7) {
                        Text(peer.displayName)
                            .font(.headline)
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                        if peer.is_fleet_hint {
                            Text(tr("Fleet", "自有"))
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(NearlaneColor.trust)
                                .padding(.horizontal, 7)
                                .padding(.vertical, 2)
                                .background(NearlaneColor.trust.opacity(0.14), in: .capsule)
                        }
                    }
                    Text(
                        peer.is_fleet_hint
                            ? "\(tr("Auto-accept", "免确认直传")) · \(peer.preferredAddress ?? "")"
                            : "\(tr("Guest", "访客")) · \(peer.preferredAddress ?? "")"
                    )
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                }

                Spacer(minLength: 4)

                if stagedCount > 0 {
                    Label(tr("Send", "发送"), systemImage: "paperplane.fill")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.white)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 8)
                        .background(NearlaneColor.brand, in: .capsule)
                } else {
                    Image(systemName: "chevron.right")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.tertiary)
                        .frame(width: 32, height: 32)
                        .background(NearlaneColor.surfaceSubtle, in: .circle)
                }
            }
            .padding(16)
            .background(NearlaneColor.surface, in: .rect(cornerRadius: 20))
            .overlay(
                RoundedRectangle(cornerRadius: 20)
                    .strokeBorder(stagedCount > 0 ? NearlaneColor.brand.opacity(0.45) : .clear, lineWidth: 1.2)
            )
        }
        .buttonStyle(.plain)
        .disabled(disabled)
        .accessibilityElement(children: .combine)
        .accessibilityLabel(peer.displayName)
        .accessibilityValue(peer.is_fleet_hint ? tr("My Fleet device", "自有设备") : tr("Guest device", "访客设备"))
        .accessibilityHint(
            stagedCount > 0
                ? tr("Double tap to send \(stagedCount) staged items", "轻点两下立即发送已选的 \(stagedCount) 项")
                : tr("Double tap to choose what to send or pair", "轻点两下选择发送内容或设为自有设备")
        )
    }
}

private struct RadarEmptyStateView: View {
    let isStealth: Bool
    let onRefresh: () -> Void
    let onManualIp: () -> Void
    @State private var pulse = false

    var body: some View {
        VStack(spacing: 14) {
            ZStack {
                if !isStealth {
                    Circle()
                        .fill(NearlaneColor.info.opacity(pulse ? 0.0 : 0.22))
                        .frame(width: 96, height: 96)
                        .scaleEffect(pulse ? 1.15 : 0.6)
                        .animation(.easeOut(duration: 2.2).repeatForever(autoreverses: false), value: pulse)
                }
                Circle()
                    .fill(NearlaneColor.info.opacity(0.14))
                    .frame(width: 54, height: 54)
                    .overlay {
                        Image(systemName: "wifi")
                            .font(.title2.weight(.semibold))
                            .foregroundStyle(NearlaneColor.info)
                    }
            }
            .frame(height: 96)
            .onAppear { pulse = true }

            Text(tr("Searching Same Wi-Fi…", "正在搜寻同一 Wi-Fi 下的设备"))
                .font(.headline)
                .foregroundStyle(.primary)

            Text(tr("Open Nearlane on another Mac, PC, or phone to appear here automatically. Incoming files save to Files › Nearlane.", "在另一台电脑或手机打开 Nearlane 即可自动发现；接收的文件也会自动保存至「文件 / Nearlane」。"))
                .font(.footnote)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)

            HStack(spacing: 10) {
                Button(tr("Scan Again", "重新扫描"), action: onRefresh)
                    .buttonStyle(.bordered)
                    .buttonBorderShape(.capsule)
                Button(tr("Manual IP", "手动 IP 直连"), action: onManualIp)
                    .buttonStyle(.bordered)
                    .buttonBorderShape(.capsule)
                    .tint(NearlaneColor.info)
            }
            .padding(.top, 4)
        }
        .frame(maxWidth: .infinity)
        .padding(.horizontal, 24)
        .padding(.vertical, 30)
        .background(NearlaneColor.surface, in: .rect(cornerRadius: 24))
    }
}

// MARK: - Thumb-Zone Quick Send Dock (Always Ergonomic in Bottom 1/3)

private struct ThumbZoneQuickSendDock: View {
    @Environment(NearlaneMobileCoordinator.self) private var coordinator
    let onCategory: (NearlaneCategory) -> Void

    var body: some View {
        VStack(spacing: 10) {
            if coordinator.isImportingMedia {
                HStack(spacing: 8) {
                    ProgressView()
                        .controlSize(.small)
                    Text(tr("Preparing photos & videos…", "正在准备照片与视频…"))
                        .font(.caption.weight(.medium))
                        .foregroundStyle(.secondary)
                    Spacer()
                }
                .padding(.horizontal, 4)
            }

            if !coordinator.stagedItems.isEmpty {
                HStack {
                    Text(tr("Ready to send (\(coordinator.stagedItems.count)) · tap a peer above", "待发队列（\(coordinator.stagedItems.count) 项）· 点上方设备发送"))
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(NearlaneColor.brand)
                    Spacer()
                    Button(tr("Clear", "清空")) {
                        coordinator.clearStagedItems()
                    }
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                }
                .padding(.horizontal, 4)

                ScrollView(.horizontal) {
                    HStack(spacing: 8) {
                        ForEach(coordinator.stagedItems) { item in
                            HStack(spacing: 6) {
                                Image(systemName: item.iconName)
                                    .font(.caption2.weight(.semibold))
                                    .foregroundStyle(NearlaneColor.brand)
                                Text(item.displayName)
                                    .font(.caption.weight(.medium))
                                    .lineLimit(1)
                                    .frame(maxWidth: 130, alignment: .leading)
                                Button {
                                    coordinator.removeStagedItem(item)
                                } label: {
                                    Image(systemName: "xmark.circle.fill")
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                }
                                .buttonStyle(.plain)
                                .accessibilityLabel(tr("Remove \(item.displayName)", "移除 \(item.displayName)"))
                            }
                            .padding(.leading, 10)
                            .padding(.trailing, 8)
                            .padding(.vertical, 7)
                            .background(NearlaneColor.surfaceSubtle, in: .capsule)
                        }
                    }
                }
                .scrollIndicators(.hidden)
            }

            HStack(spacing: 4) {
                ForEach(NearlaneCategory.allCases) { category in
                    Button {
                        onCategory(category)
                    } label: {
                        VStack(spacing: 5) {
                            Circle()
                                .fill(category.tint.opacity(0.14))
                                .frame(width: 36, height: 36)
                                .overlay {
                                    Image(systemName: category.symbol)
                                        .font(.subheadline.weight(.semibold))
                                        .foregroundStyle(coordinator.isSending ? .secondary : category.tint)
                                }
                            Text(category.shortTitle)
                                .font(.caption2.weight(.medium))
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                        }
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 4)
                        .contentShape(.rect)
                    }
                    .buttonStyle(.plain)
                    .disabled(coordinator.isSending)
                    .accessibilityLabel(category.sheetTitle)
                }
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .background(.regularMaterial, in: .rect(cornerRadius: 22))
        .overlay(
            RoundedRectangle(cornerRadius: 22)
                .strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.5)
        )
        .padding(.horizontal, 14)
        .padding(.bottom, 10)
    }
}

// MARK: - Destination 2: Clean Filterable Inbox (Received Files & Texts)

private enum InboxFilter: String, CaseIterable, Identifiable {
    case all, files, text
    var id: String { rawValue }
    var title: String {
        switch self {
        case .all: return tr("All", "全部")
        case .files: return tr("Files", "文件")
        case .text: return tr("Text", "文本")
        }
    }
}

struct InboxView: View {
    @Environment(NearlaneMobileCoordinator.self) private var coordinator
    let onShareFile: (URL) -> Void
    @State private var filter: InboxFilter = .all

    private var showTexts: Bool {
        (filter == .all || filter == .text) && !coordinator.receivedTexts.isEmpty
    }

    private var showFiles: Bool {
        (filter == .all || filter == .files) && !coordinator.receivedFiles.isEmpty
    }

    var body: some View {
        NavigationStack {
            Group {
                if !showTexts && !showFiles {
                    VStack(spacing: 0) {
                        filterHeader
                        ContentUnavailableView(
                            tr("Nothing Received Yet", "还没有收到内容"),
                            systemImage: "tray.and.arrow.down",
                            description: Text(tr("Files, photos, and text sent to this iPhone appear here and save to Files › On My iPhone › Nearlane.", "其他设备发来的文件、照片和文本都会显示在这里，并自动保存至「文件 › 我的 iPhone › Nearlane」。"))
                        )
                    }
                    .background(NearlaneColor.canvas)
                } else {
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 16) {
                            filterHeader

                            if showTexts {
                                Text(tr("Received Text & Clipboard", "收到的文本与剪贴板"))
                                    .font(.subheadline.weight(.semibold))
                                    .foregroundStyle(.secondary)
                                    .padding(.horizontal, 4)

                                ForEach(coordinator.receivedTexts) { snippet in
                                    ReceivedTextCardView(
                                        snippet: snippet,
                                        onCopy: { coordinator.copyText(snippet.text) },
                                        onDismiss: { coordinator.dismissReceivedText(snippet.transfer_id_hex) }
                                    )
                                }
                            }

                            if showFiles {
                                HStack {
                                    Text(tr("Received Files", "已接收文件"))
                                        .font(.subheadline.weight(.semibold))
                                        .foregroundStyle(.secondary)
                                    Spacer()
                                    Text(tr("Files › Nearlane", "文件 › Nearlane"))
                                        .font(.caption2)
                                        .foregroundStyle(.tertiary)
                                }
                                .padding(.horizontal, 4)

                                VStack(spacing: 0) {
                                    ForEach(coordinator.receivedFiles) { file in
                                        ReceivedFileRow(file: file) {
                                            onShareFile(file.url)
                                        }
                                        if file.id != coordinator.receivedFiles.last?.id {
                                            Divider().padding(.leading, 68)
                                        }
                                    }
                                }
                                .background(NearlaneColor.surface, in: .rect(cornerRadius: 20))
                            }
                        }
                        .padding(.horizontal, 16)
                        .padding(.vertical, 12)
                    }
                    .scrollIndicators(.hidden)
                    .refreshable { coordinator.refreshFromEngine() }
                    .background(NearlaneColor.canvas)
                }
            }
            .navigationTitle(tr("Inbox", "接收记录"))
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        coordinator.refreshFromEngine()
                    } label: {
                        Image(systemName: "arrow.clockwise")
                    }
                    .accessibilityLabel(tr("Refresh inbox", "刷新记录"))
                }
            }
        }
    }

    private var filterHeader: some View {
        Picker(tr("Filter", "筛选"), selection: $filter) {
            ForEach(InboxFilter.allCases) { f in
                Text(f.title).tag(f)
            }
        }
        .pickerStyle(.segmented)
        .padding(.horizontal, showTexts || showFiles ? 0 : 16)
        .padding(.top, showTexts || showFiles ? 0 : 8)
    }
}

private struct ReceivedFileRow: View {
    let file: iOSReceivedFileItem
    let onShare: () -> Void

    private var iconTint: Color {
        if file.isMedia { return NearlaneColor.catMedia }
        if file.isArchive { return NearlaneColor.trust }
        return NearlaneColor.catFile
    }

    private var iconName: String {
        if file.isMedia { return "photo.fill" }
        if file.isArchive { return "archivebox.fill" }
        return "doc.fill"
    }

    var body: some View {
        Button(action: onShare) {
            HStack(spacing: 12) {
                RoundedRectangle(cornerRadius: 11)
                    .fill(iconTint.opacity(0.14))
                    .frame(width: 42, height: 42)
                    .overlay {
                        Image(systemName: iconName)
                            .font(.callout.weight(.semibold))
                            .foregroundStyle(iconTint)
                    }

                VStack(alignment: .leading, spacing: 2) {
                    Text(file.name)
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(.primary)
                        .lineLimit(1)
                    Text(formatBinaryBytes(file.bytes))
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                }

                Spacer(minLength: 4)

                Image(systemName: "square.and.arrow.up")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .frame(width: 36, height: 36)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 12)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityLabel(file.name)
        .accessibilityValue(formatBinaryBytes(file.bytes))
        .accessibilityHint(tr("Double tap to share or open", "轻点两下打开或分享文件"))
    }
}

// MARK: - Destination 3: Settings (Identity, My Fleet, Storage, Updates)

struct SettingsView: View {
    @Environment(NearlaneMobileCoordinator.self) private var coordinator
    let onTapVisibility: () -> Void
    let onOpenPairing: () -> Void
    let onOpenJoinPairing: () -> Void
    @State private var memberPendingRevoke: MobileFleetMemberDTO?

    private var visibilityLabel: String {
        switch coordinator.visibilityMode {
        case "FleetOnly": return tr("My Fleet Only", "仅自有设备可见")
        case "Stealth": return tr("Stealth Mode", "隐身模式")
        default: return tr("Everyone", "所有人可见")
        }
    }

    var body: some View {
        NavigationStack {
            List {
                // 1. Identity & Visibility
                Section(tr("Identity & Visibility", "本机与可见性")) {
                    Button {
                        if !coordinator.localLanAddress.isEmpty {
                            coordinator.copyText(coordinator.localLanAddress, label: tr("local address", "本机地址"))
                        }
                    } label: {
                        HStack {
                            VStack(alignment: .leading, spacing: 3) {
                                Text(coordinator.deviceName)
                                    .font(.body.weight(.medium))
                                    .foregroundStyle(.primary)
                                Text(coordinator.localLanAddress.isEmpty ? "UDP \(coordinator.listenPort)" : coordinator.localLanAddress)
                                    .font(.caption.monospaced())
                                    .foregroundStyle(.secondary)
                            }
                            Spacer()
                            if !coordinator.localLanAddress.isEmpty {
                                Text(tr("Copy", "复制"))
                                    .font(.subheadline.weight(.medium))
                                    .foregroundStyle(NearlaneColor.info)
                            }
                        }
                    }
                    .disabled(coordinator.localLanAddress.isEmpty)

                    Button(action: onTapVisibility) {
                        HStack {
                            Text(tr("Discovery Visibility", "发现可见性"))
                                .foregroundStyle(.primary)
                            Spacer()
                            Text(visibilityLabel)
                                .foregroundStyle(.secondary)
                            Image(systemName: "chevron.right")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(.tertiary)
                        }
                    }
                }

                // 2. My Fleet & Pairing
                Section {
                    if coordinator.pairedDevices.isEmpty {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(tr("No Paired Devices Yet", "暂未配对其他设备"))
                                .font(.subheadline.weight(.medium))
                            Text(tr("Tap a guest device on the Nearby tab and choose \"Mark as My Fleet\" to pair via 6-digit SAS code.", "在「附近」页点击访客设备，选择「设为自有设备」即可一键核对 6 位验证码配对。"))
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        .padding(.vertical, 2)
                    } else {
                        ForEach(coordinator.pairedDevices) { member in
                            HStack(spacing: 12) {
                                Circle()
                                    .fill(NearlaneColor.trust.opacity(0.14))
                                    .frame(width: 36, height: 36)
                                    .overlay {
                                        Image(systemName: "checkmark.shield.fill")
                                            .font(.subheadline)
                                            .foregroundStyle(NearlaneColor.trust)
                                    }
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(member.device_name)
                                        .font(.body.weight(.medium))
                                    Text("ID \(member.shortId) · \(tr("Auto-accept", "免确认直传"))")
                                        .font(.caption2.monospaced())
                                        .foregroundStyle(.secondary)
                                }
                                Spacer()
                                Button(tr("Remove", "移除"), role: .destructive) {
                                    memberPendingRevoke = member
                                }
                                .buttonStyle(.borderless)
                                .font(.subheadline.weight(.medium))
                            }
                        }
                    }

                    Button(action: onOpenPairing) {
                        Label(tr("Create Pairing Link (120s)", "生成配对链接（120s）"), systemImage: "link.badge.plus")
                    }

                    Button(action: onOpenJoinPairing) {
                        Label(tr("Join Existing Pairing", "加入已有配对"), systemImage: "qrcode.viewfinder")
                    }
                } header: {
                    Text(tr("My Fleet & Pairing", "自有设备与配对"))
                }

                // 3. Storage & Transport
                Section(tr("Storage & Transport", "存储与传输")) {
                    LabeledContent(tr("Receive Folder", "接收保存位置")) {
                        Text(tr("Files › Nearlane", "文件 › Nearlane"))
                            .foregroundStyle(.secondary)
                    }
                    LabeledContent(tr("Local Engine", "局域网传输引擎")) {
                        Text(coordinator.isListeningForeground ? "QUIC mTLS 1.3" : tr("Stopped", "未运行"))
                            .font(.caption.monospaced())
                            .foregroundStyle(coordinator.isListeningForeground ? NearlaneColor.trust : NearlaneColor.warning)
                    }
                    Button {
                        coordinator.refreshFromEngine()
                        coordinator.showToast(tr("Refreshed local discovery", "已刷新局域网发现与接收记录"), kind: .info)
                    } label: {
                        Label(tr("Refresh Discovery & Inbox", "重新广播发现并同步记录"), systemImage: "arrow.clockwise")
                    }
                }

                // 4. About & Updates
                Section(tr("About & Updates", "关于与更新")) {
                    HStack(spacing: 12) {
                        RoundedRectangle(cornerRadius: 11)
                            .fill(NearlaneColor.brand)
                            .frame(width: 40, height: 40)
                            .overlay {
                                NearDockMark()
                                    .fill(.white)
                                    .padding(7)
                            }
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Nearlane")
                                .font(.headline)
                            Text("v\(coordinator.currentVersion) · \(tr("Zero-account offline LAN transfer", "零账号离线近场直传"))")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    }

                    Button {
                        coordinator.checkForUpdatesManual()
                    } label: {
                        HStack {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(coordinator.isCheckingUpdate ? tr("Checking GitHub Releases…", "正在检查 GitHub 最新版本…") : tr("Check for Updates", "检查更新"))
                                    .foregroundStyle(.primary)
                                if let msg = coordinator.updateMessage {
                                    Text(msg)
                                        .font(.caption)
                                        .foregroundStyle(
                                            coordinator.updateHasNewer
                                                ? NearlaneColor.brand
                                                : (msg.contains("失败") || msg.contains("failed") ? NearlaneColor.warning : NearlaneColor.trust)
                                        )
                                }
                            }
                            Spacer()
                            if coordinator.isCheckingUpdate {
                                ProgressView()
                            }
                        }
                    }
                    .disabled(coordinator.isCheckingUpdate)

                    if coordinator.updateHasNewer || coordinator.updateMessage != nil {
                        Link(destination: coordinator.updateReleaseURL) {
                            Label(
                                coordinator.updateHasNewer ? tr("Download Latest Release", "前往下载最新版本") : tr("View GitHub Releases", "查看 GitHub Releases"),
                                systemImage: "arrow.up.right.square"
                            )
                        }
                    }
                }
            }
            .navigationTitle(tr("Settings", "设置"))
            .confirmationDialog(
                tr("Remove from My Fleet?", "移除自有设备？"),
                isPresented: Binding(
                    get: { memberPendingRevoke != nil },
                    set: { if !$0 { memberPendingRevoke = nil } }
                ),
                presenting: memberPendingRevoke
            ) { member in
                Button(tr("Remove \(member.device_name)", "确认移除「\(member.device_name)」"), role: .destructive) {
                    coordinator.revokeFleetMember(member)
                    memberPendingRevoke = nil
                }
                Button(tr("Cancel", "取消"), role: .cancel) {
                    memberPendingRevoke = nil
                }
            } message: { member in
                Text(tr("\(member.device_name) will lose auto-accept privileges and return to Guest mode.", "移除「\(member.device_name)」后，该设备将立即失去免确认直传权限，恢复为访客模式。"))
            }
        }
    }
}

// MARK: - SwiftUI Previews

#Preview("Nearby Home") {
    NearlaneRootTabView()
        .environment(NearlaneMobileCoordinator.previewMock())
}

#Preview("SAS Pairing Sheet") {
    SasApprovalSheet(
        offer: MobileGuestOfferDTO(
            offer_id: "demo",
            peer_name: "MacBook Air",
            sas_code: "482917",
            total_entries: 0,
            total_bytes: 0,
            top_level_names: [],
            has_executable: false,
            is_pairing_request: true
        ),
        onAccept: {},
        onDecline: {}
    )
}
