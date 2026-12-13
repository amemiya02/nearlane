import SwiftUI
import CoreImage.CIFilterBuiltins
import ServiceManagement
import AppKit

@main
struct NearlaneMacApp: App {
    @StateObject private var model = NearlaneViewModel()

    var body: some Scene {
        WindowGroup {
            MainDashboardView(model: model)
                .frame(minWidth: 780, minHeight: 540)
        }
        .commands {
            CommandGroup(replacing: .appSettings) {
                Button(String(localized: "action-export-diag")) {
                    model.exportDiagnostics()
                }
            }
        }
    }
}

enum SidebarSection: Hashable {
    case devices, guestOffers, pairing, history, doctor, settings
}

@MainActor
final class NearlaneViewModel: ObservableObject {
    @Published var status: DaemonStatusDTO?
    @Published var peers: [DiscoveredPeerDTO] = []
    @Published var fleet: [FleetMemberDTO] = []
    @Published var guestOffers: [PendingGuestOfferDTO] = []
    @Published var history: [HistoryRecordDTO] = []
    @Published var doctor: LinkDoctorDTO?
    @Published var pairing: PairingStartedDTO?
    @Published var joinQRInput: String = ""
    @Published var bannerMessage: String?
    @Published var launchAtLogin: Bool = false

    private let ipc = NearlaneIPCClient.shared

    func refreshAll() {
        Task.detached { [ipc] in
            let status = try? ipc.call(method: "Status", as: DaemonStatusDTO.self)
            let peers = (try? ipc.call(method: "ListPeers", as: [DiscoveredPeerDTO].self)) ?? []
            let fleet = (try? ipc.call(method: "FleetList", as: [FleetMemberDTO].self)) ?? []
            let offers = (try? ipc.call(method: "GuestList", as: [PendingGuestOfferDTO].self)) ?? []
            let hist = (try? ipc.call(method: "History", params: ["limit": 50], as: [HistoryRecordDTO].self)) ?? []
            let doc = try? ipc.call(method: "LinkDoctor", as: LinkDoctorDTO.self)
            await MainActor.run {
                self.status = status
                self.peers = peers
                self.fleet = fleet
                self.guestOffers = offers
                self.history = hist
                self.doctor = doc
                if status == nil {
                    self.bannerMessage = "nearlaned is not running at \(ipc.defaultEndpoint())"
                } else {
                    self.bannerMessage = nil
                }
            }
        }
    }

    func setVisibility(_ mode: String) {
        Task.detached { [ipc] in
            try? ipc.callVoid(method: "SetVisibility", params: ["mode": mode])
            await MainActor.run { self.refreshAll() }
        }
    }

    func openPairing() {
        Task.detached { [ipc] in
            let info = try? ipc.call(method: "PairOpen", as: PairingStartedDTO.self)
            await MainActor.run { self.pairing = info }
        }
    }

    func joinPairingQR() {
        let uri = joinQRInput.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !uri.isEmpty else { return }
        Task.detached { [ipc] in
            do {
                let member = try ipc.call(method: "PairJoinQr", params: ["qr_uri": uri], as: FleetMemberDTO.self)
                await MainActor.run {
                    self.joinQRInput = ""
                    self.bannerMessage = "Paired with \(member.device_name)"
                    self.refreshAll()
                }
            } catch {
                await MainActor.run { self.bannerMessage = error.localizedDescription }
            }
        }
    }

    func revokeMember(_ spki: String) {
        Task.detached { [ipc] in
            try? ipc.callVoid(method: "FleetRevoke", params: ["spki_hex": spki])
            await MainActor.run { self.refreshAll() }
        }
    }

    func respondGuest(offerID: String, accept: Bool, block: Bool) {
        Task.detached { [ipc] in
            try? ipc.callVoid(
                method: "GuestRespond",
                params: ["offer_id": offerID, "accept": accept, "block_peer": block]
            )
            await MainActor.run { self.refreshAll() }
        }
    }

    func sendFiles(to address: String, fleetSPKI: String?, urls: [URL]) {
        let paths = urls.map(\.path)
        var params: [String: Any] = [
            "target_addr": address,
            "paths": paths,
            "follow_symlinks": false,
        ]
        if let fleetSPKI { params["fleet_spki_hex"] = fleetSPKI }
        Task.detached { [ipc] in
            do {
                try ipc.callVoid(method: "SendFiles", params: params)
                await MainActor.run {
                    self.bannerMessage = String(localized: "transfer-status-completed")
                    self.refreshAll()
                }
            } catch {
                await MainActor.run { self.bannerMessage = error.localizedDescription }
            }
        }
    }

    func exportDiagnostics() {
        let dest = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Downloads/nearlane-diag.json").path
        Task.detached { [ipc] in
            try? ipc.callVoid(method: "DiagExport", params: ["output_path": dest])
            await MainActor.run { self.bannerMessage = "Diagnostics exported to \(dest)" }
        }
    }

    func toggleLaunchAgent(_ enabled: Bool) {
        launchAtLogin = enabled
        // §4.1: macOS registers LaunchAgent via SMAppService
        do {
            let svc = SMAppService.mainApp
            if enabled { try svc.register() } else { try svc.unregister() }
        } catch {
            bannerMessage = "LaunchAgent update requires signed app bundle: \(error.localizedDescription)"
        }
    }
}

struct MainDashboardView: View {
    @ObservedObject var model: NearlaneViewModel
    @State private var selection: SidebarSection = .devices

    var body: some View {
        NavigationSplitView {
            List(selection: $selection) {
                Label(String(localized: "mode-fleet"), systemImage: "laptopcomputer.and.iphone")
                    .tag(SidebarSection.devices)
                Label(String(localized: "mode-guest"), systemImage: "person.wave.2")
                    .badge(model.guestOffers.count)
                    .tag(SidebarSection.guestOffers)
                Label(String(localized: "pair-title"), systemImage: "qrcode")
                    .tag(SidebarSection.pairing)
                Label("History", systemImage: "clock.arrow.circlepath")
                    .tag(SidebarSection.history)
                Label(String(localized: "doctor-title"), systemImage: "stethoscope")
                    .tag(SidebarSection.doctor)
                Label("Settings", systemImage: "gearshape")
                    .tag(SidebarSection.settings)
            }
            .listStyle(.sidebar)
        } detail: {
            VStack(spacing: 0) {
                if let banner = model.bannerMessage {
                    HStack {
                        Image(systemName: "info.circle")
                        Text(banner)
                        Spacer()
                    }
                    .padding(10)
                    .background(Color.accentColor.opacity(0.12))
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
            .toolbar {
                ToolbarItem(placement: .primaryAction) {
                    Button { model.refreshAll() } label: {
                        Label("Refresh", systemImage: "arrow.clockwise")
                    }
                }
            }
        }
        .task { model.refreshAll() }
    }
}

struct DevicesView: View {
    @ObservedObject var model: NearlaneViewModel

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                if let st = model.status {
                    HStack {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(st.device_name).font(.title2.bold())
                            Text("UDP \(st.listen_port) · \(String(st.device_id.prefix(8)))")
                                .font(.caption).foregroundStyle(.secondary)
                        }
                        Spacer()
                        if !st.key_storage.contains("Hardware") {
                            Label(String(localized: "device-key-software-warning"), systemImage: "exclamationmark.shield")
                                .font(.caption)
                                .foregroundStyle(.orange)
                        }
                    }
                    .padding()
                    .background(.quaternary.opacity(0.4), in: RoundedRectangle(cornerRadius: 12))
                }

                Text(String(localized: "mode-fleet")).font(.headline)
                if model.fleet.isEmpty {
                    Text(String(localized: "doctor-no-peers")).foregroundStyle(.secondary)
                } else {
                    ForEach(model.fleet) { member in
                        HStack {
                            Image(systemName: "desktopcomputer")
                            VStack(alignment: .leading) {
                                Text(member.device_name).font(.body.weight(.medium))
                                Text(String(member.spki_hash.prefix(16))).font(.caption).foregroundStyle(.secondary)
                            }
                            Spacer()
                            Button(role: .destructive) {
                                model.revokeMember(member.spki_hash)
                            } label: { Text("Revoke") }
                        }
                        .padding(10)
                        .background(.background, in: RoundedRectangle(cornerRadius: 8))
                        .accessibilityLabel("\(member.device_name)")
                    }
                }

                Text(String(localized: "mode-guest")).font(.headline)
                ForEach(model.peers) { peer in
                    HStack {
                        Image(systemName: peer.is_fleet_hint ? "checkmark.shield" : "wifi")
                        VStack(alignment: .leading) {
                            Text(peer.device_name ?? String(localized: "mode-fleet"))
                            Text(peer.addresses.first ?? "").font(.caption).foregroundStyle(.secondary)
                        }
                        Spacer()
                        Button(String(localized: "action-send")) {
                            let panel = NSOpenPanel()
                            panel.allowsMultipleSelection = true
                            panel.canChooseDirectories = true
                            if panel.runModal() == .OK, let addr = peer.addresses.first {
                                model.sendFiles(to: addr, fleetSPKI: peer.known_spki_hash, urls: panel.urls)
                            }
                        }
                    }
                    .padding(10)
                    .background(.background, in: RoundedRectangle(cornerRadius: 8))
                }
            }
            .padding()
        }
    }
}

struct GuestOffersView: View {
    @ObservedObject var model: NearlaneViewModel

    var body: some View {
        List(model.guestOffers) { offer in
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    Text(offer.peer_name).font(.headline)
                    Spacer()
                    Text(offer.sas_code)
                        .font(.system(.title3, design: .monospaced).bold())
                        .padding(.horizontal, 8).padding(.vertical, 2)
                        .background(Color.accentColor.opacity(0.15), in: Capsule())
                }
                Text(String(localized: "guest-verify-warning")).font(.caption).foregroundStyle(.secondary)
                if offer.has_executable {
                    Label(String(localized: "guest-executable-warning"), systemImage: "exclamationmark.triangle.fill")
                        .foregroundStyle(.red).font(.caption.bold())
                }
                ForEach(offer.top_level_names, id: \.self) { rawName in
                    let safe = sanitizeDisplayFilename(rawName)
                    let url = URL(fileURLWithPath: safe)
                    HStack {
                        Text(url.deletingPathExtension().lastPathComponent)
                        if !url.pathExtension.isEmpty {
                            Text(".\(url.pathExtension)")
                                .font(.caption.monospaced().bold())
                                .padding(.horizontal, 6).padding(.vertical, 2)
                                .background(Color.orange.opacity(0.2), in: Capsule())
                        }
                    }
                }
                Text("\(offer.total_entries) items · \(formatBinaryBytes(offer.total_bytes))").font(.caption)
                HStack {
                    Button(String(localized: "guest-accept")) {
                        model.respondGuest(offerID: offer.offer_id, accept: true, block: false)
                    }.buttonStyle(.borderedProminent)
                    Button(String(localized: "guest-decline")) {
                        model.respondGuest(offerID: offer.offer_id, accept: false, block: false)
                    }
                    Button(String(localized: "guest-block"), role: .destructive) {
                        model.respondGuest(offerID: offer.offer_id, accept: false, block: true)
                    }
                }
            }
            .padding(.vertical, 6)
        }
    }
}

struct PairingView: View {
    @ObservedObject var model: NearlaneViewModel

    var body: some View {
        VStack(spacing: 18) {
            Text(String(localized: "pair-title")).font(.title2.bold())
            Button("Open 120s Pairing Window") { model.openPairing() }
                .buttonStyle(.borderedProminent)

            if let p = model.pairing {
                if let qrImage = generateQRCode(from: p.qr_uri) {
                    Image(nsImage: qrImage)
                        .interpolation(.none)
                        .resizable()
                        .frame(width: 200, height: 200)
                        .accessibilityLabel("Nearlane QR pairing code")
                }
                Text(p.qr_uri).font(.caption.monospaced()).textSelection(.enabled)
            }

            Divider()
            HStack {
                TextField("nearlane://pair?v=1&...", text: $model.joinQRInput)
                    .textFieldStyle(.roundedBorder)
                Button("Join Fleet") { model.joinPairingQR() }
            }
            .frame(maxWidth: 520)
        }
        .padding()
    }

    private func generateQRCode(from string: String) -> NSImage? {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(string.utf8)
        guard let output = filter.outputImage else { return nil }
        let scaled = output.transformed(by: CGAffineTransform(scaleX: 8, y: 8))
        let rep = NSCIImageRep(ciImage: scaled)
        let img = NSImage(size: rep.size)
        img.addRepresentation(rep)
        return img
    }
}

struct HistoryView: View {
    @ObservedObject var model: NearlaneViewModel
    var body: some View {
        List(model.history) { item in
            HStack {
                Image(systemName: item.direction == "send" ? "arrow.up.circle" : "arrow.down.circle")
                VStack(alignment: .leading) {
                    Text("\(item.peer_name) (\(item.trust_mode))").font(.body.weight(.medium))
                    Text("\(item.committed_entries) saved, \(item.rejected_entries) rejected · \(formatBinaryBytes(item.total_bytes))")
                        .font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                Text(item.status).font(.caption)
            }
        }
    }
}

struct LinkDoctorView: View {
    @ObservedObject var model: NearlaneViewModel
    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(String(localized: "doctor-title")).font(.title2.bold())
            if let doc = model.doctor {
                Text("UDP Port: \(doc.listen_port) · Discovered Peers: \(doc.discovered_peer_count)")
                ForEach(doc.issues) { issue in
                    HStack {
                        Image(systemName: "exclamationmark.circle").foregroundStyle(.orange)
                        Text(LocalizedStringKey(issue.i18n_key))
                        Spacer()
                        if issue.fix_action == "OpenLocalNetworkSettings" {
                            Button(String(localized: "doctor-action-open-permission")) {
                                if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_LocalNetwork") {
                                    NSWorkspace.shared.open(url)
                                }
                            }
                        }
                    }
                }
            }
            Spacer()
            Button(String(localized: "action-export-diag")) { model.exportDiagnostics() }
        }
        .padding()
    }
}

struct SettingsView: View {
    @ObservedObject var model: NearlaneViewModel
    var body: some View {
        Form {
            Section("Visibility") {
                HStack {
                    Button(String(localized: "visibility-everyone")) { model.setVisibility("Everyone") }
                    Button(String(localized: "visibility-fleet-only")) { model.setVisibility("FleetOnly") }
                    Button(String(localized: "visibility-stealth")) { model.setVisibility("Stealth") }
                }
            }
            Section("System Integration") {
                Toggle("Start Nearlane Agent at Login (SMAppService)", isOn: Binding(
                    get: { model.launchAtLogin },
                    set: { model.toggleLaunchAgent($0) }
                ))
            }
            Section("Updates") {
                Button(String(localized: "action-check-updates")) {
                    model.bannerMessage = "Manual update check uses isolated nearlane-updater (Sparkle 2)."
                }
            }
        }
        .formStyle(.grouped)
        .padding()
    }
}
