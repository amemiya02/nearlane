import SwiftUI
import UserNotifications

/// Takes what another app shares and leaves it for Nearlane. An extension may not open its app, so
/// a notification offers that.
final class ShareViewController: UIViewController {
    private enum State { case loading, ready, incomplete, failed }

    override func viewDidLoad() {
        super.viewDidLoad()
        show(.loading)
        Outgoing.removeOld()
        let items = extensionContext?.inputItems as? [NSExtensionItem] ?? []
        let providers = items.flatMap { $0.attachments ?? [] }
        Task {
            let draft = await NSItemProvider.draft(from: providers)
            do {
                guard !draft.isEmpty else { throw CocoaError(.fileReadUnknown) }
                try Handoff.leave(draft)
                show(draft.isIncomplete ? .incomplete : .ready)
                offerApp(draft)
            } catch {
                show(.failed)
            }
        }
    }

    private func offerApp(_ draft: Draft) {
        let content = UNMutableNotificationContent()
        content.title = Words.shareOpen
        content.body = draft.files.isEmpty ? draft.trimmedMessage : Words.items(count: draft.files.count)
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: "share", content: content, trigger: nil))
    }

    private func show(_ state: State) {
        let host = UIHostingController(rootView: content(state))
        children.forEach { $0.view.removeFromSuperview(); $0.removeFromParent() }
        addChild(host)
        host.view.frame = view.bounds
        host.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(host.view)
        host.didMove(toParent: self)
    }

    private func content(_ state: State) -> some View {
        VStack(spacing: Space.group) {
            BrandMark().fill(.accentFill).frame(width: 56, height: 56).accessibilityHidden(true)
            switch state {
            case .loading: ProgressView()
            case .ready: Text(Words.shareOpen).font(.headline)
            case .incomplete:
                Text(Words.shareOpen).font(.headline)
                Notice(text: Words.errorSourceUnreadable)
            case .failed: Notice(text: Words.errorSourceUnreadable, color: .danger)
            }
            Button(state == .loading ? Words.actionCancel : Words.actionDone) { [weak self] in
                self?.extensionContext?.completeRequest(returningItems: nil)
            }
            .buttonStyle(.borderedProminent)
            .tint(.accentFill)
        }
        .padding(Space.group)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}
