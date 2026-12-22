import SwiftUI

/// What keeps devices apart, and what to do about it.
struct ProblemList: View {
    @Environment(AppModel.self) private var model
    @Environment(\.openURL) private var openURL

    var body: some View {
        VStack(alignment: .leading, spacing: Space.near) {
            if case .failed(let error) = model.connection {
                HStack {
                    Notice(text: Self.words(for: error), color: .danger)
                    #if os(macOS)
                    Spacer()
                    Button(Words.problemEngineRestart) { model.restart() }
                    #endif
                }
                Text(error.detail).font(.caption).foregroundStyle(.secondary).lineLimit(5).textSelection(.enabled)
            } else if let device = model.thisDevice {
                if device.addresses.isEmpty {
                    Notice(text: Words.problemNetwork, symbol: "wifi.slash")
                } else if let error = device.discoveryError {
                    HStack {
                        Notice(text: error.words)
                        if error.code == "not_permitted" {
                            Spacer()
                            Button(Words.actionSettings) { openURL(Self.permissionSettings) }
                        }
                    }
                } else if device.vpnActive, !model.devices.contains(where: \.online) {
                    // A VPN does no harm as long as devices are found.
                    Notice(text: Words.problemVpn, symbol: "network.badge.shield.half.filled")
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    /// Most codes are about transfers and would be misleading as a reason for not running.
    private static func words(for error: EngineError) -> String {
        ["newer_data", "already_running"].contains(error.code) ? error.words : Words.problemEngine
    }

    #if os(macOS)
    private static let permissionSettings =
        URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_LocalNetwork")!
    #else
    private static let permissionSettings = URL(string: UIApplication.openSettingsURLString)!
    #endif
}

extension AppModel {
    var hasProblem: Bool {
        if case .failed = connection { return true }
        guard let device = thisDevice else { return false }
        return !canSearch || (device.vpnActive && !devices.contains(where: \.online))
    }

    /// Without this, nearby devices would never appear, however long one waits.
    var canSearch: Bool {
        guard let device = thisDevice else { return false }
        return !device.addresses.isEmpty && device.discoveryError == nil
    }
}
