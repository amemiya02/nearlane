import SwiftUI
import UserNotifications

/// Tells about questions and arrivals while the user looks elsewhere.
@MainActor
final class Notifier: NSObject {
    private let model: AppModel
    /// Shows the app, and files in it.
    private let reveal: ([URL]) -> Void
    private var center: UNUserNotificationCenter { .current() }
    private var shownApprovals: Set<Approval.ID> = []
    private var hasAsked = Launch.isRecording

    private enum Action { static let accept = "accept", decline = "decline" }

    init(model: AppModel, reveal: @escaping ([URL]) -> Void) {
        self.model = model
        self.reveal = reveal
        super.init()
        center.delegate = self
        let accept = UNNotificationAction(identifier: Action.accept, title: Words.actionAccept, options: .authenticationRequired)
        let decline = UNNotificationAction(identifier: Action.decline, title: Words.actionDecline, options: .destructive)
        center.setNotificationCategories([UNNotificationCategory(identifier: "approval", actions: [accept, decline], intentIdentifiers: [])])
    }

    func update(before: [Transfer]) {
        if !hasAsked, model.devices.contains(where: \.trusted) || !model.approvals.isEmpty {
            // Not at the first start, when nobody knows yet what for.
            hasAsked = true
            center.requestAuthorization(options: [.alert, .sound]) { _, _ in }
        }
        let open = Set(model.approvals.map(\.id))
        center.removeDeliveredNotifications(withIdentifiers: Array(shownApprovals.subtracting(open)))
        for approval in model.approvals where !shownApprovals.contains(approval.id) { show(approval) }
        shownApprovals = open

        // Failed ones as well, because the engine may finish at its start what a crash has interrupted.
        let unfinished = Set(before.lazy.filter { $0.status != .completed }.map(\.id))
        for transfer in model.transfers where transfer.status == .completed && transfer.direction == .receive && unfinished.contains(transfer.id) {
            show(transfer)
        }
    }

    private func show(_ approval: Approval) {
        let content = UNMutableNotificationContent()
        content.title = approval.title
        // Everything that the answer depends on, the most important first in case there is no room.
        var lines = approval.hasExecutable ? [Words.approvalPrograms] : []
        lines.append(approval.code.isEmpty ? Words.approvalNoCode : "\(Words.approvalCode) \(approval.code.inGroups)")
        lines.append(approval.summary)
        content.body = lines.joined(separator: "\n")
        // Nobody should accept programs in passing.
        if !approval.hasExecutable { content.categoryIdentifier = "approval" }
        content.sound = .default
        content.interruptionLevel = .timeSensitive
        post(approval.id, content)
        #if os(macOS)
        NSApp.requestUserAttention(.informationalRequest)
        #endif
    }

    private func show(_ transfer: Transfer) {
        let content = UNMutableNotificationContent()
        if let text = model.texts[transfer.id] {
            content.title = Words.notifyMessage(name: transfer.peerName)
            content.body = text.text
        } else {
            content.title = Words.notifyReceived(count: max(1, transfer.items.count), name: transfer.peerName)
            content.body = transfer.content
            content.userInfo = ["files": transfer.saved]
        }
        content.sound = .default
        content.threadIdentifier = transfer.peerId
        post(transfer.id, content)
    }

    private func post(_ id: String, _ content: UNNotificationContent) {
        guard !Self.isAppActive else { return }
        center.add(UNNotificationRequest(identifier: id, content: content, trigger: nil)) { _ in }
    }

    private static var isAppActive: Bool {
        #if os(macOS)
        NSApp.isActive
        #else
        UIApplication.shared.applicationState == .active
        #endif
    }

    private func answer(_ action: String, id: String, files: [String]) {
        switch action {
        case Action.accept: model.answer(id, accept: true)
        case Action.decline: model.answer(id, accept: false)
        case UNNotificationDefaultActionIdentifier: reveal(files.map { URL(filePath: $0) })
        default: break
        }
    }
}

extension Notifier: UNUserNotificationCenterDelegate {
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
        let request = response.notification.request
        let (action, id) = (response.actionIdentifier, request.identifier)
        let files = request.content.userInfo["files"] as? [String] ?? []
        await answer(action, id: id, files: files)
    }
}
