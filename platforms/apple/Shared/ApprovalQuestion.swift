import SwiftUI

/// A question that only the user can answer. Whoever shows it provides the surface.
struct ApprovalQuestion: View {
    @Environment(AppModel.self) private var model
    let approval: Approval

    var body: some View {
        VStack(alignment: .leading, spacing: Space.inset) {
            HStack(alignment: .firstTextBaseline) {
                Label(title, systemImage: symbol).font(.headline)
                Spacer()
                Text(timerInterval: .now...max(.now, Date(milliseconds: approval.expiresAtMs)))
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
            }
            details
            if !approval.code.isEmpty {
                VStack(alignment: .leading, spacing: Space.tight) {
                    CodeText(code: approval.code)
                    Text(Words.approvalCodeHint)
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        // Lists would rather cut it off.
                        .fixedSize(horizontal: false, vertical: true)
                }
            } else {
                Notice(text: Words.approvalNoCode)
            }
            if approval.hasExecutable { Notice(text: Words.approvalPrograms) }
            HStack {
                #if os(macOS)
                Menu(Words.actionDecline) { blockButton } primaryAction: { answer(false) }.fixedSize()
                #else
                // There, a menu with a main action looks like any other button.
                Button(Words.actionDecline) { answer(false) }
                Menu(Words.approvalDeclineBlock, systemImage: "hand.raised") { blockButton }.labelStyle(.iconOnly)
                #endif
                Spacer()
                Button(Words.actionAccept) { answer(true) }
                    .buttonStyle(.borderedProminent)
                    .tint(.accentFill)
            }
            // In a list, all other buttons would react to a tap anywhere in the row.
            .buttonStyle(.bordered)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(title)
    }

    private var blockButton: some View {
        Button(Words.approvalDeclineBlock, role: .destructive) { answer(false, block: true) }
    }

    @ViewBuilder private var details: some View {
        switch approval.kind {
        case .files:
            Text(approval.summary)
                .foregroundStyle(.secondary)
                // Cutting the middle keeps the number of items and their size in sight.
                .lineLimit(1)
                .truncationMode(.middle)
        case .text:
            Text(approval.summary).lineLimit(4)
        case .pairing:
            Text(approval.summary).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
    }

    private var title: String { approval.title }

    private var symbol: String {
        switch approval.kind {
        case .files: "tray.and.arrow.down"
        case .text: "text.bubble"
        case .pairing: "link"
        }
    }

    private func answer(_ accept: Bool, block: Bool = false) {
        model.answer(approval.id, accept: accept, block: block)
    }
}

extension Approval {
    var title: String {
        switch kind {
        case .files: Words.approvalFiles(count: entriesTotal, name: peerName)
        case .text: Words.approvalText(name: peerName)
        case .pairing: Words.approvalPairing(name: peerName)
        }
    }

    /// What it is about.
    var summary: String {
        switch kind {
        case .files: [itemNames, bytesTotal.asSize].asFacts
        case .text: text ?? ""
        case .pairing: Words.approvalPairingBody
        }
    }

    private var itemNames: String {
        guard let first = items.first else { return Words.items(count: entriesTotal) }
        return items.count == 1 ? first : Words.itemsMore(count: items.count - 1, name: first)
    }
}
