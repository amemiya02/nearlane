import Cocoa
import UniformTypeIdentifiers

/// macOS Share Extension (`app.nearlane.macos.share`) (§4.1):
/// Hands selected file URLs off to `nearlaned` over the App Group Unix domain socket via C ABI and exits immediately.
@objc(ShareViewController)
final class ShareViewController: NSViewController {
    private let ipc = NearlaneIPCClient.shared
    private var selectedURLs: [URL] = []
    private var peers: [DiscoveredPeerDTO] = []

    override func loadView() {
        self.view = NSView(frame: NSRect(x: 0, y: 0, width: 340, height: 180))
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        extractSharedFileURLs()
        peers = (try? ipc.call(method: "ListPeers", as: [DiscoveredPeerDTO].self)) ?? []

        let stack = NSStackView()
        stack.orientation = .vertical
        stack.spacing = 10
        stack.translatesAutoresizingMaskIntoConstraints = false

        let title = NSTextField(labelWithString: String(localized: "app-name"))
        title.font = .boldSystemFont(ofSize: 15)
        stack.addArrangedSubview(title)

        if let firstPeer = peers.first {
            let sendBtn = NSButton(
                title: "\(String(localized: "action-send")) → \(firstPeer.device_name ?? "Nearlane")",
                target: self,
                action: #selector(sendToFirstPeer)
            )
            stack.addArrangedSubview(sendBtn)
        } else {
            stack.addArrangedSubview(NSTextField(labelWithString: String(localized: "doctor-no-peers")))
        }

        let cancelBtn = NSButton(
            title: String(localized: "action-cancel"),
            target: self,
            action: #selector(cancelShare)
        )
        stack.addArrangedSubview(cancelBtn)

        view.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            stack.centerYAnchor.constraint(equalTo: view.centerYAnchor),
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

    @objc private func sendToFirstPeer() {
        guard let peer = peers.first, let addr = peer.addresses.first else {
            cancelShare()
            return
        }
        var params: [String: Any] = [
            "target_addr": addr,
            "paths": selectedURLs.map(\.path),
            "follow_symlinks": false,
        ]
        if let spki = peer.known_spki_hash { params["fleet_spki_hex"] = spki }
        try? ipc.callVoid(method: "SendFiles", params: params)
        extensionContext?.completeRequest(returningItems: nil, completionHandler: nil)
    }

    @objc private func cancelShare() {
        extensionContext?.cancelRequest(withError: NSError(domain: NSCocoaErrorDomain, code: NSUserCancelledError))
    }
}
