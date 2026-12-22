import SwiftUI

struct RootView: View {
    @Environment(AppModel.self) private var model
    @State private var tab = Launch.screen == "activity" ? "activity" : "devices"
    @State private var showsSettings = Launch.screen == "settings"

    var body: some View {
        @Bindable var model = model
        TabView(selection: $tab) {
            Tab(Words.devices, systemImage: "laptopcomputer.and.iphone", value: "devices") { DevicesView(showsSettings: $showsSettings) }
                .badge(model.approvals.count)
            Tab(Words.activity, systemImage: "arrow.up.arrow.down", value: "activity") { ActivityView() }
                .badge(model.runningCount)
        }
        .sheet(isPresented: $model.showsPairing) {
            NavigationStack {
                ScrollView { PairingView(link: model.openedInvitation) }
                    .navigationTitle(Words.pairTitle)
                    .navigationBarTitleDisplayMode(.inline)
                    .toolbar {
                        ToolbarItem(placement: .cancellationAction) {
                            Button(Words.actionClose, systemImage: "xmark") { model.showsPairing = false }
                        }
                    }
            }
            .failureAlert($model.failure)
        }
        .sheet(isPresented: $showsSettings) { SettingsSheet() }
        .failureAlert($model.failure, isCovered: model.showsPairing || showsSettings)
    }
}

// MARK: - Devices

private struct DevicesView: View {
    @Environment(AppModel.self) private var model
    @Binding var showsSettings: Bool
    @State private var path: [Device.ID] = Launch.screen == "device" ? ["mac"] : []
    @State private var removed: Device?

    var body: some View {
        let mine = model.devices.filter(\.trusted)
        let nearby = model.devices.filter { !$0.trusted }
        NavigationStack(path: $path) {
            List {
                if model.hasProblem { ProblemList() }
                ForEach(model.approvals) { approval in
                    Section { ApprovalQuestion(approval: approval) }
                }
                if !model.draft.isEmpty { DraftSummary() }
                Section(Words.devicesMine) {
                    ForEach(mine) { device in
                        DeviceRow(device: device, transfer: model.activeTransfer(with: device))
                            .swipeActions { Button(Words.actionRemove, role: .destructive) { removed = device } }
                            .contextMenu { Button(Words.deviceRemove, systemImage: "trash", role: .destructive) { removed = device } }
                    }
                    if mine.isEmpty {
                        VStack(alignment: .leading, spacing: Space.near) {
                            Text(Words.devicesMineNone).foregroundStyle(.secondary)
                            Button(Words.pairTitle) { model.openPairing() }
                        }
                    }
                }
                if model.canSearch || !nearby.isEmpty {
                    Section(Words.devicesNearby) {
                        ForEach(nearby) { device in
                            DeviceRow(device: device, transfer: model.activeTransfer(with: device))
                                .swipeActions { Button(Words.devicePair) { model.requestPairing(with: device.id) }.tint(.accentFill) }
                                .contextMenu { Button(Words.devicePair, systemImage: "link") { model.requestPairing(with: device.id) } }
                        }
                        if nearby.isEmpty {
                            Label {
                                Text(mine.isEmpty ? Words.devicesNearbyHint : Words.devicesNearbyNone)
                            } icon: {
                                ProgressView()
                            }
                            .foregroundStyle(.secondary)
                        }
                    }
                }
            }
            .animation(.default, value: model.devices)
            .animation(.default, value: model.approvals)
            .navigationTitle(Words.appName)
            .navigationDestination(for: Device.ID.self) { DeviceView(id: $0) }
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button(Words.settings, systemImage: "gearshape") { showsSettings = true }
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button(Words.pairTitle, systemImage: "plus.viewfinder") { model.openPairing() }
                }
            }
            .removalDialog($removed, model: model)
        }
    }
}

/// Things shared from another app wait here until a device is chosen.
private struct DraftSummary: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        HStack {
            Label {
                VStack(alignment: .leading) {
                    Text(Words.composeChoose).font(.headline)
                    Text(model.draft.files.isEmpty ? model.draft.trimmedMessage : Words.items(count: model.draft.files.count))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
            } icon: {
                Image(systemName: "paperplane").foregroundStyle(.tint)
            }
            Spacer()
            Button(Words.actionCancel, systemImage: "xmark.circle.fill") {
                model.draft.files.forEach(Outgoing.shared.discard)
                model.draft = Draft()
            }
            .labelStyle(.iconOnly)
            .buttonStyle(.borderless)
            .foregroundStyle(.secondary)
        }
    }
}

private struct DeviceRow: View {
    let device: Device
    let transfer: Transfer?

    var body: some View {
        NavigationLink(value: device.id) {
            HStack(spacing: Space.inset) {
                DeviceBadge(device: device)
                VStack(alignment: .leading, spacing: Space.tight) {
                    Text(device.name).lineLimit(1)
                    if let transfer {
                        ProgressView(value: transfer.progress).progressViewStyle(.linear)
                    } else if !device.online {
                        Text(Words.deviceOffline).font(.subheadline).foregroundStyle(.secondary)
                    }
                }
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityValue(device.online ? Words.deviceOnline : Words.deviceOffline)
    }
}

/// Sending to one device, and what went on with it before.
private struct DeviceView: View {
    @Environment(AppModel.self) private var model
    let id: Device.ID

    var body: some View {
        List {
            Section { Composer(recipient: id) }
            // Pairing changes the id while this is open.
            TransferSection(transfers: model.transfers.filter { $0.peerId == model.device(id)?.id ?? id })
        }
        .navigationTitle(model.device(id)?.name ?? "")
        .navigationBarTitleDisplayMode(.inline)
        .dropDestination(for: PickedFile.self) { files, _ in
            model.draft.add(files.map(\.url))
            return true
        }
    }
}

// MARK: - Activity

private struct ActivityView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        NavigationStack {
            List { TransferSection(transfers: model.transfers) }
                .overlay {
                    if model.transfers.isEmpty {
                        ContentUnavailableView(Words.activityNone, systemImage: "arrow.up.arrow.down", description: Text(Words.activityNoneHint))
                    }
                }
                .navigationTitle(Words.activity)
                .toolbar {
                    if model.hasFinished { Button(Words.actionClearFinished) { model.clearFinished() } }
                }
        }
    }
}

private struct TransferSection: View {
    @Environment(AppModel.self) private var model
    let transfers: [Transfer]

    var body: some View {
        Section {
            ForEach(transfers) { transfer in
                TransferRow(transfer: transfer, text: model.texts[transfer.id])
                    .transferMenu(transfer, model: model)
                    .swipeActions {
                        if transfer.isOver {
                            Button(Words.actionDismiss, systemImage: "eraser", role: .destructive) { model.dismiss(transfer) }
                        }
                    }
            }
        }
    }
}

// MARK: - Settings

private struct SettingsSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Group {
                if let device = model.thisDevice { SettingsForm(device: device) } else { ProblemList().padding() }
            }
            .navigationTitle(Words.settings)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(Words.actionDone, systemImage: "checkmark") { dismiss() }
                }
            }
        }
    }
}
