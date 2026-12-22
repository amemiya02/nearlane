import SwiftUI
import UniformTypeIdentifiers
#if os(iOS)
import PhotosUI
#endif

/// Collects files and a message for one device.
struct Composer: View {
    @Environment(AppModel.self) private var model
    let recipient: Device.ID
    /// Called after sending.
    var onSend: () -> Void = {}
    @FocusState private var isWriting: Bool

    private var device: Device? { model.device(recipient) }

    var body: some View {
        @Bindable var model = model
        VStack(alignment: .leading, spacing: Space.inset) {
            if let device {
                HStack(spacing: Space.near) {
                    DeviceBadge(device: device)
                    VStack(alignment: .leading, spacing: 0) {
                        Text(Words.composeTo(name: device.name)).font(.headline).lineLimit(1)
                        if !device.online {
                            Text(Words.deviceOfflineHint(name: device.name)).font(.callout).foregroundStyle(.secondary)
                        }
                    }
                }
                .accessibilityElement(children: .combine)
            } else {
                Notice(text: Words.errorNotFound)
            }
            if !model.draft.files.isEmpty { DraftFiles() }
            TextField(Words.composeMessage, text: $model.draft.message, axis: .vertical)
                .textFieldStyle(.plain)
                .lineLimit(1...8)
                .focused($isWriting)
                .padding(Space.near)
                .background(.background, in: .rect(cornerRadius: Radius.badge))
                .overlay { RoundedRectangle(cornerRadius: Radius.badge).strokeBorder(.quaternary) }
                .onSubmit(send)
            HStack(spacing: Space.near) {
                AddButtons()
                Spacer()
                Button(Words.actionSend, action: send)
                    .buttonStyle(.borderedProminent)
                    .tint(.accentFill)
                    .keyboardShortcut(.return, modifiers: .command)
                    .disabled(device == nil || model.draft.isEmpty)
            }
        }
    }

    private func send() {
        guard let device, !model.draft.isEmpty else { return }
        model.sendDraft(to: device.id)
        isWriting = false
        onSend()
    }
}

/// The files about to be sent.
private struct DraftFiles: View {
    @Environment(AppModel.self) private var model
    /// More than anyone checks one by one.
    private static let limit = 30

    var body: some View {
        ScrollView(.horizontal) {
            HStack(spacing: Space.near) {
                ForEach(model.draft.files.prefix(Self.limit), id: \.self) { file in
                    DraftFile(file: file)
                }
                if model.draft.files.count > Self.limit {
                    Text(verbatim: "+\(model.draft.files.count - Self.limit)").foregroundStyle(.secondary)
                }
            }
        }
        .scrollIndicators(.never)
        .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
    }
}

private struct DraftFile: View {
    @Environment(AppModel.self) private var model
    let file: URL

    var body: some View {
        HStack(spacing: Space.tight) {
            Image(systemName: file.hasDirectoryPath ? "folder" : "doc").foregroundStyle(.secondary)
            Text(file.lastPathComponent).lineLimit(1).truncationMode(.middle).frame(maxWidth: 180)
            Button(Words.composeRemove(name: file.lastPathComponent), systemImage: "xmark.circle.fill") {
                model.draft.files.removeAll { $0 == file }
                Outgoing.shared.discard(file)
            }
            .labelStyle(.iconOnly)
            .buttonStyle(.plain)
            .foregroundStyle(.secondary)
        }
        .font(.callout)
        .padding(.horizontal, Space.near)
        .padding(.vertical, Space.tight)
        .background(.quaternary, in: .capsule)
    }
}

/// All the ways to add something.
private struct AddButtons: View {
    @Environment(AppModel.self) private var model
    #if os(macOS)
    var body: some View {
        // One dialog picks files and folders.
        Button(Words.composeAddFiles, systemImage: "plus") { model.picksFiles = true }
        Button(Words.composePaste, systemImage: "doc.on.clipboard") { model.draft.add(Clipboard.read()) }
            .keyboardShortcut("v", modifiers: [.command, .shift])
    }
    #else
    @State private var picks: UTType?
    @State private var showsPicker = false
    @State private var photos: [PhotosPickerItem] = []
    @State private var isLoading = false

    var body: some View {
        HStack(spacing: Space.near) {
            PhotosPicker(selection: $photos, matching: .any(of: [.images, .videos]), preferredItemEncoding: .current) {
                Label(Words.composeAddPhotos, systemImage: "photo.on.rectangle").labelStyle(EvenIcon())
            }
            Button(Words.composeAddFiles, systemImage: "doc.badge.plus") { pick(.item) }.labelStyle(EvenIcon())
            Button(Words.composeAddFolder, systemImage: "folder.badge.plus") { pick(.folder) }.labelStyle(EvenIcon())
            PasteButton(supportedContentTypes: [.fileURL, .image, .movie, .plainText]) { providers in
                load { await NSItemProvider.draft(from: providers) }
            }
            .labelStyle(.iconOnly)
            if isLoading { ProgressView() }
        }
        .buttonStyle(.bordered)
        .buttonBorderShape(.circle)
        .fileImporter(isPresented: $showsPicker, allowedContentTypes: [picks ?? .item], allowsMultipleSelection: true) { result in
            guard case .success(let urls) = result else { return }
            // Access ends when the app does, but the device may be back only tomorrow.
            load {
                let copies = await urls.concurrentCopies()
                return Draft(files: copies, isIncomplete: copies.count < urls.count)
            }
        }
        .onChange(of: photos) { _, new in
            guard !new.isEmpty else { return }
            photos = []
            load {
                var draft = Draft()
                for photo in new {
                    if let file = try? await photo.loadTransferable(type: PickedFile.self) {
                        draft.add([file.url])
                    } else {
                        draft.isIncomplete = true
                    }
                }
                return draft
            }
        }
    }

    private func pick(_ type: UTType) {
        picks = type
        showsPicker = true
    }

    private func load(_ work: @escaping () async -> Draft) {
        isLoading = true
        Task {
            let more = await work()
            model.add(more)
            isLoading = false
        }
    }
    #endif
}

#if os(iOS)
/// Symbols differ in size, their buttons should not.
private struct EvenIcon: LabelStyle {
    @ScaledMetric private var size = 24

    func makeBody(configuration: Configuration) -> some View {
        Label(configuration).labelStyle(.iconOnly).frame(width: size, height: size)
    }
}

private extension [URL] {
    @concurrent
    func concurrentCopies() async -> [URL] {
        compactMap { try? Outgoing.copy($0) }
    }
}
#endif
