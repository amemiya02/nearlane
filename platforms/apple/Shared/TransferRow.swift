import SwiftUI

/// One transfer, with everything that can be done about it.
struct TransferRow: View {
    @Environment(\.dynamicTypeSize) private var typeSize
    @ScaledMetric(relativeTo: .title3) private var iconWidth = 24
    let transfer: Transfer
    let text: ReceivedText?

    var body: some View {
        HStack(alignment: .top, spacing: Space.inset) {
            icon
            VStack(alignment: .leading, spacing: Space.tight) {
                if let text {
                    Text(text.text).lineLimit(6).textSelection(.enabled)
                } else {
                    Text(transfer.content).lineLimit(1).truncationMode(.middle)
                }
                Text(summary)
                    .lineLimit(typeSize.isAccessibilitySize ? nil : 2)
                    .truncationMode(.middle)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .monospacedDigit()
                if transfer.isRunning {
                    ProgressView(value: transfer.progress)
                        .progressViewStyle(.linear)
                        .accessibilityLabel(transfer.statusWords)
                }
                if let code = transfer.code, transfer.status == .waiting {
                    Text(Words.transferCompare(code: code.inGroups)).font(.callout.monospacedDigit())
                }
                ForEach(remarks, id: \.self) { remark in
                    Text(remark).font(.callout).foregroundStyle(transfer.status == .failed ? .danger : .warning)
                }
            }
            Spacer(minLength: 0)
            TransferActions(transfer: transfer, text: text)
        }
        .contentShape(.rect)
        .accessibilityElement(children: .contain)
    }

    private var icon: some View {
        Image(systemName: symbol)
            .font(.title3)
            .foregroundStyle(tint)
            .frame(width: iconWidth)
            .accessibilityHidden(true)
    }

    private var symbol: String {
        switch transfer.status {
        case .failed: "exclamationmark.circle.fill"
        case .cancelled: "slash.circle"
        case .queued: "clock"
        default: transfer.direction == .send ? "arrow.up.circle.fill" : "arrow.down.circle.fill"
        }
    }

    private var tint: Color {
        switch transfer.status {
        case .failed: .danger
        case .cancelled, .queued: .secondary
        case .completed: .success
        default: .accentColor
        }
    }

    /// Like “To iPhone · Sent · 12 MB · 09:41”.
    private var summary: String {
        var parts = [transfer.peer, transfer.statusWords]
        if transfer.kind == .files { parts.append(transfer.progressWords) }
        if transfer.isOver { parts.append(Date(milliseconds: transfer.createdAtMs).short) }
        return parts.asFacts
    }

    private var remarks: [String] {
        var remarks: [String] = []
        if let error = transfer.error { remarks.append(error.words) }
        if transfer.status == .waiting, transfer.direction == .send, !transfer.trusted, transfer.code == nil {
            remarks.append(Words.approvalNoCode)
        }
        if transfer.skipped > 0 { remarks.append(Words.transferSkipped(count: transfer.skipped)) }
        if transfer.rejected > 0 { remarks.append(Words.transferRejected(count: transfer.rejected)) }
        return remarks
    }
}

/// The most useful action as a button. The others are in the context menu.
private struct TransferActions: View {
    @Environment(AppModel.self) private var model
    let transfer: Transfer
    let text: ReceivedText?

    var body: some View {
        HStack(spacing: Space.near) {
            if let text {
                if let link = text.link { Link(Words.actionOpen, destination: link) }
                CopyButton(text: text.text)
            } else if !transfer.saved.isEmpty {
                SavedFilesButton(files: transfer.files)
            }
            if transfer.isOver, transfer.canRetry {
                Button(Words.actionRetry, systemImage: "arrow.clockwise") { model.perform("retry_transfer", ["id": transfer.id]) }
            } else if !transfer.isOver {
                Button(Words.actionCancel, systemImage: "xmark") { model.perform("cancel_transfer", ["id": transfer.id]) }
            }
        }
        .labelStyle(.iconOnly)
        .buttonStyle(.borderless)
        .fixedSize()
    }
}

extension View {
    /// Everything that can be done with a transfer, for a right click or a long press.
    func transferMenu(_ transfer: Transfer, model: AppModel) -> some View {
        contextMenu {
            if let text = model.texts[transfer.id] {
                Button(Words.actionCopy, systemImage: "doc.on.doc") { Clipboard.copy(text.text) }
            }
            if !transfer.saved.isEmpty { SavedFilesMenu(files: transfer.files) }
            if transfer.isOver, transfer.canRetry {
                Button(Words.actionRetry, systemImage: "arrow.clockwise") { model.perform("retry_transfer", ["id": transfer.id]) }
            }
            if transfer.isOver {
                Button(Words.actionDismiss, systemImage: "eraser") { model.dismiss(transfer) }
            } else {
                Button(Words.actionCancel, systemImage: "xmark") { model.perform("cancel_transfer", ["id": transfer.id]) }
            }
        }
    }
}

extension AppModel {
    func dismiss(_ transfer: Transfer) {
        perform("dismiss_transfer", ["id": transfer.id])
    }

    func clearFinished() {
        perform("clear_transfers")
    }
}

extension Transfer {
    var files: [URL] {
        #if os(iOS)
        saved.map(Library.current)
        #else
        saved.map { URL(filePath: $0) }
        #endif
    }
}

extension ReceivedText {
    /// Set if the message is nothing but a link.
    var link: URL? {
        let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.contains(where: \.isWhitespace), let url = URL(string: text) else { return nil }
        return ["http", "https"].contains(url.scheme?.lowercased()) && url.host() != nil ? url : nil
    }
}

/// Says that it worked, for a moment.
struct CopyButton: View {
    let text: String
    var title = Words.actionCopy
    @State private var copies = 0
    @State private var isDone = false

    var body: some View {
        Button(isDone ? Words.actionCopied : title, systemImage: isDone ? "checkmark" : "doc.on.doc") {
            Clipboard.copy(text)
            copies += 1
        }
        .contentTransition(.symbolEffect(.replace))
        .task(id: copies) {
            guard copies > 0 else { return }
            isDone = true
            try? await Task.sleep(for: .seconds(2))
            if !Task.isCancelled { isDone = false }
        }
    }
}

extension Date {
    /// The time, with the day unless it is today.
    var short: String {
        Calendar.current.isDateInToday(self) ? formatted(date: .omitted, time: .shortened) : formatted(date: .abbreviated, time: .shortened)
    }
}
