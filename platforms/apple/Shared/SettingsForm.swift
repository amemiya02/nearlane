import SwiftUI

struct SettingsForm: View {
    @Environment(AppModel.self) private var model
    let device: ThisDevice
    @State private var report: URL?
    @State private var savesReport = false
    @State private var isReportSaved = false
    /// On the Mac, the settings have a window of their own.
    @State private var failure: EngineError?

    var body: some View {
        Form {
            Section {
                NameField(name: device.name) { change("set_name", ["name": $0]) }
                #if os(macOS)
                LabeledContent(Words.settingsFolder) {
                    HStack {
                        Text(abbreviatedFolder).lineLimit(1).truncationMode(.middle).help(device.receiveDir)
                        Button(Words.actionChange, action: chooseFolder)
                    }
                }
                LoginToggle()
                #endif
            } footer: {
                #if os(iOS)
                Text(Words.settingsNameHint)
                #endif
            }
            Section {
                Picker(Words.settingsVisibility, selection: visibility) {
                    ForEach(Visibility.allCases) { Text($0.words).tag($0) }
                }
                #if os(iOS)
                .pickerStyle(.inline)
                #endif
            } footer: {
                if device.visibility == .stealth { Text(Words.visibilityStealthHint).foregroundStyle(.secondary) }
            }
            Section {
                ForEach(device.addresses, id: \.ip) { address in
                    LabeledContent(Words.settingsAddress) {
                        Text(verbatim: "\(address.ip):\(device.port)").monospacedDigit().textSelection(.enabled)
                    }
                }
                Button(isReportSaved ? Words.settingsReportSaved : Words.settingsReport, action: writeReport)
            } footer: {
                VStack(alignment: .leading) {
                    Text(Words.settingsReportHint)
                    Text(Words.settingsVersion(version: model.version))
                }
                .foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
        .fileMover(isPresented: $savesReport, file: report) { result in
            switch result {
            case .success: isReportSaved = true
            case .failure(let error): failure = EngineError(code: "storage_failed", detail: error.localizedDescription)
            }
        }
        .failureAlert($failure)
    }

    private var visibility: Binding<Visibility> {
        Binding { device.visibility } set: { change("set_visibility", ["visibility": $0.rawValue]) }
    }

    /// The engine writes the report, then the user chooses where it goes.
    private func writeReport() {
        let file = URL.temporaryDirectory.appending(path: "nearlane-report.json")
        change("export_diagnostics", ["path": file.path(percentEncoded: false)]) {
            report = file
            savesReport = true
        }
    }

    private func change(_ method: String, _ params: [String: any Sendable], then next: @escaping () -> Void = {}) {
        Task {
            do {
                let _: Nothing = try await model.engine.call(method, params)
                next()
            } catch {
                failure = AppModel.explain(error)
            }
        }
    }

    #if os(macOS)
    private var abbreviatedFolder: String { (device.receiveDir as NSString).abbreviatingWithTildeInPath }

    private func chooseFolder() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.canCreateDirectories = true
        panel.directoryURL = URL(filePath: device.receiveDir)
        if panel.runModal() == .OK, let url = panel.url {
            change("set_receive_dir", ["path": url.path(percentEncoded: false)])
        }
    }
    #endif
}

/// Saves the name when editing ends.
private struct NameField: View {
    let name: String
    let onSave: (String) -> Void
    @State private var edited: String?
    @FocusState private var isFocused: Bool

    var body: some View {
        TextField(Words.settingsName, text: Binding { edited ?? name } set: { edited = $0 })
            .focused($isFocused)
            .onSubmit(save)
            .onChange(of: isFocused) { if !isFocused { save() } }
            .onDisappear(perform: save)
    }

    private func save() {
        guard let new = edited?.trimmingCharacters(in: .whitespacesAndNewlines) else { return }
        edited = nil
        if !new.isEmpty, new != name { onSave(new) }
    }
}

extension Visibility {
    var words: String {
        switch self {
        case .everyone: Words.visibilityEveryone
        case .fleetOnly: Words.visibilityFleetOnly
        case .stealth: Words.visibilityStealth
        }
    }
}
