import SwiftUI

struct MainWindow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismissWindow) private var dismissWindow
    @Environment(\.openSettings) private var openSettings

    var body: some View {
        @Bindable var model = model
        NavigationSplitView {
            Sidebar()
                .navigationSplitViewColumnWidth(min: 200, ideal: 230, max: 320)
        } detail: {
            Detail()
        }
        .frame(minWidth: 620, minHeight: 420)
        .sheet(isPresented: $model.showsPairing) {
            VStack(spacing: 0) {
                Text(Words.pairTitle).font(.headline).padding(.top, Space.group)
                PairingView(link: model.openedInvitation)
            }
            .frame(width: 380)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(Words.actionClose) { model.showsPairing = false }
                }
            }
            .failureAlert($model.failure)
        }
        .fileImporter(isPresented: $model.picksFiles, allowedContentTypes: [.item, .folder], allowsMultipleSelection: true) { result in
            if case .success(let files) = result { model.draft.add(files) }
        }
        .failureAlert($model.failure, isCovered: model.showsPairing)
        .onAppear {
            // The device from last time may be long gone.
            if model.recipientDevice == nil, model.draft.isEmpty { model.recipient = model.devices.first?.id }
            // Opened with the session, there is nothing to look at yet.
            if (NSApp.delegate as? AppDelegate)?.isLoginItem == true, NSApp.isActive == false { dismissWindow() }
            if Launch.screen == "settings" { openSettings() }
        }
    }
}

// MARK: - Devices

private struct Sidebar: View {
    @Environment(AppModel.self) private var model
    @State private var removed: Device?

    var body: some View {
        let mine = model.devices.filter(\.trusted)
        let nearby = model.devices.filter { !$0.trusted }
        VStack(spacing: 0) {
            // The list unselects a device that goes away, but it is still the one the user chose.
            List(selection: Binding { model.recipient } set: { if let id = $0 { model.recipient = id } }) {
                Section {
                    ForEach(mine) { device in
                        DeviceRow(device: device, transfer: model.activeTransfer(with: device))
                            .contextMenu { Button(Words.deviceRemove, role: .destructive) { removed = device } }
                    }
                    // Without any device, the welcome beside this list says it.
                    if mine.isEmpty, model.recipient != nil { Hint(text: Words.devicesMineNone) }
                } header: {
                    HStack {
                        Text(Words.devicesMine)
                        Spacer()
                        Button(Words.pairTitle, systemImage: "plus") { model.openPairing() }
                            .labelStyle(.iconOnly)
                            .buttonStyle(.borderless)
                            .help(Words.pairTitle)
                            .padding(.trailing, Space.inset)
                    }
                }
                if model.canSearch || !nearby.isEmpty {
                    Section(Words.devicesNearby) {
                        ForEach(nearby) { device in
                            DeviceRow(device: device, transfer: model.activeTransfer(with: device))
                                .contextMenu { Button(Words.devicePair) { model.requestPairing(with: device.id) } }
                        }
                        if nearby.isEmpty { Hint(text: Words.devicesNearbyNone) }
                    }
                }
            }
            Divider()
            ThisDeviceFooter()
        }
        .removalDialog($removed, model: model)
    }
}

/// Text in place of rows. It cannot be selected.
private struct Hint: View {
    let text: String

    var body: some View {
        Text(text)
            .font(.callout)
            .foregroundStyle(.secondary)
            .lineLimit(4)
            .fixedSize(horizontal: false, vertical: true)
            .selectionDisabled()
    }
}

/// Files dropped here are sent at once.
private struct DeviceRow: View {
    @Environment(AppModel.self) private var model
    let device: Device
    let transfer: Transfer?
    @State private var isTargeted = false

    var body: some View {
        HStack(spacing: Space.near) {
            DeviceBadge(device: device)
            VStack(alignment: .leading, spacing: 0) {
                Text(device.name).lineLimit(1).truncationMode(.middle)
                if let transfer {
                    ProgressView(value: transfer.progress).progressViewStyle(.linear).controlSize(.small)
                } else if !device.online {
                    Text(Words.deviceOffline).font(.caption).foregroundStyle(.secondary)
                }
            }
        }
        .padding(.vertical, Space.tight / 2)
        .frame(maxWidth: .infinity, alignment: .leading)
        .contentShape(.rect)
        .background {
            if isTargeted { RoundedRectangle(cornerRadius: Radius.badge).fill(.tint.opacity(0.25)) }
        }
        .dropDestination(for: URL.self) { files, _ in
            var draft = Draft()
            draft.add(files)
            guard !draft.isEmpty else { return false }
            model.send(draft, to: device.id)
            return true
        } isTargeted: {
            isTargeted = $0
        }
        .help(isTargeted ? Words.composeDropOn(name: device.name) : device.address ?? "")
        .accessibilityElement(children: .combine)
        .accessibilityValue(device.online ? Words.deviceOnline : Words.deviceOffline)
    }
}

private struct ThisDeviceFooter: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if let device = model.thisDevice {
            SettingsLink {
                HStack(spacing: Space.near) {
                    BrandMark().fill(.accentFill).frame(width: 18, height: 18)
                    VStack(alignment: .leading, spacing: 0) {
                        Text(device.name).lineLimit(1).truncationMode(.middle)
                        Text(device.visibility.words).font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer()
                    Image(systemName: "gearshape").foregroundStyle(.secondary)
                }
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .padding(Space.inset)
            .accessibilityLabel(Words.actionSettings)
        }
    }
}

// MARK: - Sending and activity

private struct Detail: View {
    @Environment(AppModel.self) private var model
    @State private var isTargeted = false

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: Space.group) {
                if model.hasProblem { ProblemList().card() }
                ForEach(model.approvals) { ApprovalQuestion(approval: $0).card(highlight: .accentColor) }
                if let recipient = model.recipient {
                    Composer(recipient: recipient).card()
                } else if model.connection == .running {
                    Welcome()
                }
                ActivitySection()
            }
            .padding([.horizontal, .bottom], Space.group)
            .padding(.top, Space.near)
            .frame(maxWidth: 720)
            .frame(maxWidth: .infinity)
        }
        .animation(.default, value: model.approvals)
        .navigationTitle(model.recipientDevice?.name ?? Words.appName)
        .toolbar(removing: .title)
        .toolbarBackgroundVisibility(.hidden, for: .windowToolbar)
        .onPasteCommand(of: [.fileURL, .png, .tiff, .plainText]) { _ in model.draft.add(Clipboard.read()) }
        .dropDestination(for: URL.self) { files, _ in
            model.open(files)
            return true
        } isTargeted: {
            isTargeted = $0
        }
        .overlay {
            if isTargeted, let device = model.recipientDevice {
                Label(Words.composeTo(name: device.name), systemImage: "tray.and.arrow.down")
                    .font(.title2)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(.regularMaterial)
                    .overlay { RoundedRectangle(cornerRadius: Radius.card).strokeBorder(.tint, lineWidth: 2) }
                    .padding(Space.near)
                    .allowsHitTesting(false)
            }
        }
    }
}

/// Before there is any device to send to.
private struct Welcome: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        ContentUnavailableView {
            Label(Words.devicesMineNone, systemImage: "laptopcomputer.and.iphone")
        } description: {
            Text(Words.devicesNearbyHint)
        } actions: {
            Button(Words.pairTitle) { model.openPairing() }
                .buttonStyle(.borderedProminent)
                .tint(.accentFill)
        }
        .frame(maxWidth: .infinity)
        .padding(.top, 60)
    }
}

private struct ActivitySection: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if model.transfers.isEmpty {
            if model.recipientDevice != nil {
                ContentUnavailableView(Words.activityNone, systemImage: "arrow.up.arrow.down", description: Text(Words.activityNoneHint))
                    .frame(maxWidth: .infinity)
            }
        } else {
            LazyVStack(alignment: .leading, spacing: Space.inset) {
                HStack {
                    Text(Words.activity).font(.headline).accessibilityAddTraits(.isHeader)
                    Spacer()
                    Button(Words.actionClearFinished) { model.clearFinished() }
                        .buttonStyle(.borderless)
                        .disabled(!model.hasFinished)
                }
                ForEach(model.transfers) { transfer in
                    TransferRow(transfer: transfer, text: model.texts[transfer.id])
                        .transferMenu(transfer, model: model)
                        .draggable(files: transfer.files)
                    Divider()
                }
            }
        }
    }
}

private extension View {
    /// Received files can go straight on into another app.
    @ViewBuilder
    func draggable(files: [URL]) -> some View {
        if let file = files.first {
            onDrag { NSItemProvider(object: file as NSURL) }
        } else {
            self
        }
    }
}

// MARK: - Received files

struct SavedFilesButton: View {
    let files: [URL]

    var body: some View {
        Button(Words.actionShowInFolder, systemImage: "folder") { NSWorkspace.shared.activateFileViewerSelecting(files) }
    }
}

struct SavedFilesMenu: View {
    let files: [URL]

    var body: some View {
        Button(Words.actionOpen, systemImage: "arrow.up.forward.app") { files.forEach { NSWorkspace.shared.open($0) } }
        SavedFilesButton(files: files)
    }
}
