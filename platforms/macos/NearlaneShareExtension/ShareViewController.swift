import Cocoa
import UniformTypeIdentifiers

/// macOS Share Extension (`app.nearlane.macos.share`) (§4.1):
/// Hands selected file URLs off to `nearlaned` over the local Unix domain socket via C ABI and exits cleanly.
@objc(ShareViewController)
final class ShareViewController: NSViewController {
    private let ipc = NearlaneIPCClient.shared
    private var selectedURLs: [URL] = []
    private var peers: [DiscoveredPeerDTO] = []
    private var peerPopup: NSPopUpButton?
    private var statusField: NSTextField?

    override func loadView() {
        self.view = NSView(frame: NSRect(x: 0, y: 0, width: 380, height: 200))
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        extractSharedFileURLs()
        peers = (try? ipc.call(method: "ListPeers", as: [DiscoveredPeerDTO].self)) ?? []

        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .centerX
        stack.spacing = 12
        stack.translatesAutoresizingMaskIntoConstraints = false

        let title = NSTextField(labelWithString: String(localized: "app-name"))
        title.font = .boldSystemFont(ofSize: 15)
        stack.addArrangedSubview(title)

        if !peers.isEmpty {
            let popup = NSPopUpButton(frame: .zero, pullsDown: false)
            for peer in peers {
                let name = peer.device_name ?? peer.instance_id
                let addr = peer.addresses.first ?? ""
                popup.addItem(withTitle: addr.isEmpty ? name : "\(name) (\(addr))")
            }
            popup.widthAnchor.constraint(greaterThanOrEqualToConstant: 260).isActive = true
            self.peerPopup = popup
            stack.addArrangedSubview(popup)

            let btnRow = NSStackView()
            btnRow.orientation = .horizontal
            btnRow.spacing = 10

            let cancelBtn = NSButton(
                title: String(localized: "action-cancel"),
                target: self,
                action: #selector(cancelShare)
            )
            let sendBtn = NSButton(
                title: String(localized: "action-send"),
                target: self,
                action: #selector(sendToSelectedPeer)
            )
            sendBtn.bezelStyle = .rounded
            sendBtn.keyEquivalent = "\r"
            btnRow.addArrangedSubview(cancelBtn)
            btnRow.addArrangedSubview(sendBtn)
            stack.addArrangedSubview(btnRow)
        } else {
            let emptyLabel = NSTextField(labelWithString: String(localized: "doctor-no-peers"))
            emptyLabel.textColor = .secondaryLabelColor
            stack.addArrangedSubview(emptyLabel)

            let cancelBtn = NSButton(
                title: String(localized: "action-cancel"),
                target: self,
                action: #selector(cancelShare)
            )
            stack.addArrangedSubview(cancelBtn)
        }

        let status = NSTextField(labelWithString: "")
        status.font = .systemFont(ofSize: 11)
        status.textColor = .secondaryLabelColor
        self.statusField = status
        stack.addArrangedSubview(status)

        view.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            stack.centerYAnchor.constraint(equalTo: view.centerYAnchor),
            stack.leadingAnchor.constraint(greaterThanOrEqualTo: view.leadingAnchor, constant: 20),
            stack.trailingAnchor.constraint(lessThanOrEqualTo: view.trailingAnchor, constant: -20),
        ])
    }

    private func extractSharedFileURLs() {
        guard let items = extensionContext?.inputItems as? [NSExtensionItem] else { return }
        for item in items {
            for provider in item.attachments ?? [] {
                if provider.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) {
                    provider.loadItem(forTypeIdentifier: UTType.fileURL.identifier, options: nil) { data, _ in
                        if let url = data as? URL {
                            Task { @MainActor in self.selectedURLs.append(url) }
                        }
                    }
                }
            }
        }
    }

    @objc private func sendToSelectedPeer() {
        let idx = peerPopup?.indexOfSelectedItem ?? 0
        guard idx >= 0, idx < peers.count else {
            cancelShare()
            return
        }
        let peer = peers[idx]
        guard let addr = peer.addresses.first else {
            cancelShare()
            return
        }
        let paths = selectedURLs.map(\.path)
        guard !paths.isEmpty else {
            statusField?.stringValue = "No files attached."
            return
        }
        let ipc = self.ipc
        let spki = peer.known_spki_hash
        statusField?.stringValue = "Sending \(paths.count) item(s)…"
        Task { @MainActor in
            await Task.detached {
                var params: [String: Any] = [
                    "target_addr": addr,
                    "paths": paths,
                    "follow_symlinks": false,
                ]
                if let spki { params["fleet_spki_hex"] = spki }
                try? ipc.callVoid(method: "SendFiles", params: params)
            }.value
            self.extensionContext?.completeRequest(returningItems: nil, completionHandler: nil)
        }
    }

    @objc private func cancelShare() {
        extensionContext?.cancelRequest(withError: NSError(domain: NSCocoaErrorDomain, code: NSUserCancelledError))
    }
}
