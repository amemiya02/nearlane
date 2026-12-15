import SwiftUI
import UIKit

// MARK: - Strict 60/30/10 Design Tokens

enum NearlaneColor {
    /// 10% Brand Primary — strictly reserved for primary send CTAs & Near Dock brand mark
    static let brand = Color(red: 217.0 / 255.0, green: 59.0 / 255.0, blue: 24.0 / 255.0)
    /// Semantic roles cleanly separated from brand accent
    static let trust = Color.green
    static let info = Color.blue
    static let warning = Color.orange
    static let danger = Color.red

    /// Category tints (subtle visual distinction without rainbow noise)
    static let catMedia = Color.purple
    static let catFile = Color.blue
    static let catFolder = Color.orange
    static let catText = Color.teal
    static let catClipboard = Color.indigo

    /// 60% Calm system canvas & 30% elevated card surfaces
    static let canvas = Color(uiColor: .systemGroupedBackground)
    static let surface = Color(uiColor: .secondarySystemGroupedBackground)
    static let surfaceSubtle = Color(uiColor: .tertiarySystemGroupedBackground)
}

// MARK: - Canonical Near Dock Geometric Mark

struct NearDockMark: Shape {
    func path(in rect: CGRect) -> Path {
        let s = min(rect.width, rect.height) / 256.0
        let ox = rect.minX + (rect.width - 256.0 * s) / 2.0
        let oy = rect.minY + (rect.height - 256.0 * s) / 2.0
        func pt(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
            CGPoint(x: ox + x * s, y: oy + y * s)
        }
        var p = Path()
        p.move(to: pt(46, 124))
        p.addLine(to: pt(98, 124))
        p.addArc(center: pt(98, 98), radius: 26 * s, startAngle: .degrees(90), endAngle: .degrees(0), clockwise: true)
        p.addLine(to: pt(124, 46))
        p.addArc(center: pt(144, 46), radius: 20 * s, startAngle: .degrees(180), endAngle: .degrees(270), clockwise: false)
        p.addLine(to: pt(210, 26))
        p.addArc(center: pt(210, 46), radius: 20 * s, startAngle: .degrees(270), endAngle: .degrees(0), clockwise: false)
        p.addLine(to: pt(230, 112))
        p.addArc(center: pt(210, 112), radius: 20 * s, startAngle: .degrees(0), endAngle: .degrees(90), clockwise: false)
        p.addLine(to: pt(158, 132))
        p.addArc(center: pt(158, 158), radius: 26 * s, startAngle: .degrees(270), endAngle: .degrees(180), clockwise: true)
        p.addLine(to: pt(132, 210))
        p.addArc(center: pt(112, 210), radius: 20 * s, startAngle: .degrees(0), endAngle: .degrees(90), clockwise: false)
        p.addLine(to: pt(46, 230))
        p.addArc(center: pt(46, 210), radius: 20 * s, startAngle: .degrees(90), endAngle: .degrees(180), clockwise: false)
        p.addLine(to: pt(26, 144))
        p.addArc(center: pt(46, 144), radius: 20 * s, startAngle: .degrees(180), endAngle: .degrees(270), clockwise: false)
        p.closeSubpath()
        return p
    }
}

// MARK: - 5 Send Categories

enum NearlaneCategory: String, CaseIterable, Identifiable {
    case media, file, folder, text, clipboard
    var id: String { rawValue }

    var shortTitle: String {
        switch self {
        case .media: return tr("Media", "媒体")
        case .file: return tr("Files", "文件")
        case .folder: return tr("Folder", "文件夹")
        case .text: return tr("Text", "文本")
        case .clipboard: return tr("Clip", "剪贴板")
        }
    }

    var sheetTitle: String {
        switch self {
        case .media: return tr("Photos / Video", "照片/视频")
        case .file: return tr("Files", "文件")
        case .folder: return tr("Folder", "文件夹")
        case .text: return tr("Write Text", "输入文本")
        case .clipboard: return tr("Send Clipboard", "发送剪贴板")
        }
    }

    var symbol: String {
        switch self {
        case .media: return "photo.on.rectangle.angled"
        case .file: return "doc.fill"
        case .folder: return "folder.fill"
        case .text: return "text.alignleft"
        case .clipboard: return "clipboard.fill"
        }
    }

    var tint: Color {
        switch self {
        case .media: return NearlaneColor.catMedia
        case .file: return NearlaneColor.catFile
        case .folder: return NearlaneColor.catFolder
        case .text: return NearlaneColor.catText
        case .clipboard: return NearlaneColor.catClipboard
        }
    }
}

// MARK: - Semantic Calm Toast Pill

struct NearlaneToastPill: View {
    let toast: iOSToastMessage

    private var iconName: String {
        switch toast.kind {
        case .info: return "info.circle.fill"
        case .success: return "checkmark.circle.fill"
        case .warning: return "exclamationmark.triangle.fill"
        case .error: return "xmark.octagon.fill"
        }
    }

    private var iconColor: Color {
        switch toast.kind {
        case .info: return NearlaneColor.info
        case .success: return NearlaneColor.trust
        case .warning: return NearlaneColor.warning
        case .error: return NearlaneColor.danger
        }
    }

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: iconName)
                .foregroundStyle(iconColor)
                .font(.subheadline.weight(.semibold))
            Text(toast.text)
                .font(.footnote.weight(.medium))
                .foregroundStyle(.primary)
                .lineLimit(2)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .background(.regularMaterial, in: .capsule)
        .overlay(
            Capsule().strokeBorder(iconColor.opacity(0.22), lineWidth: 0.75)
        )
        .shadow(color: .black.opacity(0.10), radius: 10, y: 4)
        .accessibilityElement(children: .combine)
    }
}

// MARK: - Adaptive iOS 26 TabView Bottom Accessory (Live Transfer OR Live Presence)

struct NearlaneTabBottomAccessory: View {
    @Environment(NearlaneMobileCoordinator.self) private var coordinator
    @Environment(\.tabViewBottomAccessoryPlacement) private var placement
    let onTapPresence: () -> Void
    let onOpenInbox: () -> Void

    private var visibilityLabel: String {
        switch coordinator.visibilityMode {
        case "FleetOnly": return tr("Fleet Only", "仅自有可见")
        case "Stealth": return tr("Stealth", "隐身模式")
        default: return tr("Visible to Everyone", "所有人可见")
        }
    }

    private var statusDotColor: Color {
        if !coordinator.isListeningForeground { return NearlaneColor.warning }
        switch coordinator.visibilityMode {
        case "Stealth": return .secondary
        case "FleetOnly": return NearlaneColor.info
        default: return NearlaneColor.trust
        }
    }

    var body: some View {
        if let transfer = coordinator.activeTransfers.first {
            LiveTransferAccessoryContent(
                transfer: transfer,
                isInline: placement == .inline,
                onOpenInbox: onOpenInbox,
                onDismiss: { coordinator.dismissTransfer(transfer.transfer_id_hex) }
            )
        } else {
            Button(action: onTapPresence) {
                HStack(spacing: 10) {
                    Circle()
                        .fill(statusDotColor)
                        .frame(width: 8, height: 8)
                    if placement == .inline {
                        Text(visibilityLabel)
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                    } else {
                        VStack(alignment: .leading, spacing: 1) {
                            Text(coordinator.isListeningForeground ? visibilityLabel : tr("Starting engine…", "本地引擎启动中…"))
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(.primary)
                                .lineLimit(1)
                            if !coordinator.localLanAddress.isEmpty {
                                Text(coordinator.localLanAddress)
                                    .font(.caption2.monospaced())
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                            }
                        }
                        Spacer(minLength: 4)
                        if !coordinator.discoveredPeers.isEmpty {
                            Text(tr("\(coordinator.discoveredPeers.count) nearby", "\(coordinator.discoveredPeers.count) 台在线"))
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(NearlaneColor.trust)
                                .padding(.horizontal, 8)
                                .padding(.vertical, 3)
                                .background(NearlaneColor.trust.opacity(0.14), in: .capsule)
                        }
                        Image(systemName: "chevron.up.chevron.down")
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(.tertiary)
                    }
                }
                .padding(.horizontal, 14)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(tr("Visibility and local address", "本机可见性与局域网地址"))
            .accessibilityValue(visibilityLabel)
        }
    }
}

private struct LiveTransferAccessoryContent: View {
    let transfer: MobileActiveTransferDTO
    let isInline: Bool
    let onOpenInbox: () -> Void
    let onDismiss: () -> Void

    private var isPair: Bool { transfer.direction == "pair" }
    private var isDone: Bool { transfer.status == "completed" }
    private var isFailed: Bool { transfer.status == "failed" }

    private var accent: Color {
        if transfer.isDeclined { return NearlaneColor.warning }
        if isFailed { return NearlaneColor.danger }
        if isDone { return NearlaneColor.trust }
        return NearlaneColor.info
    }

    private var symbol: String {
        if isDone { return "checkmark.circle.fill" }
        if transfer.isDeclined { return "xmark.circle.fill" }
        if isFailed { return "exclamationmark.triangle.fill" }
        if isPair { return "checkmark.shield.fill" }
        return transfer.direction == "send" ? "arrow.up.circle.fill" : "arrow.down.circle.fill"
    }

    private var titleText: String {
        if isPair {
            return isDone
                ? tr("Paired: \(transfer.peer_name)", "已设为自有设备：\(transfer.peer_name)")
                : tr("Pairing \(transfer.peer_name)", "配对中 · \(transfer.peer_name)")
        }
        if transfer.direction == "send" {
            return isDone
                ? tr("Sent to \(transfer.peer_name)", "已发送至 \(transfer.peer_name)")
                : tr("Sending to \(transfer.peer_name)", "发送至 \(transfer.peer_name)")
        }
        return isDone
            ? tr("Received from \(transfer.peer_name)", "已收到自 \(transfer.peer_name)")
            : tr("Receiving from \(transfer.peer_name)", "接收自 \(transfer.peer_name)")
    }

    private var trailingMeta: String {
        if transfer.isDeclined { return tr("Declined", "已取消") }
        if isFailed { return tr("Failed", "失败") }
        if isDone {
            return transfer.total_bytes > 0 ? formatBinaryBytes(transfer.total_bytes) : tr("Done", "完成")
        }
        if transfer.status == "waiting_approval" { return tr("Confirm", "待确认") }
        if transfer.speed_bytes_per_sec > 0 { return "\(formatBinaryBytes(transfer.speed_bytes_per_sec))/s" }
        return "\(Int(transfer.progressFraction * 100))%"
    }

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: symbol)
                .font(.title3)
                .foregroundStyle(accent)

            if isInline {
                Text(titleText)
                    .font(.subheadline.weight(.medium))
                    .lineLimit(1)
            } else {
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(titleText)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                        Spacer(minLength: 4)
                        Text(trailingMeta)
                            .font(.caption.monospacedDigit().weight(.semibold))
                            .foregroundStyle(accent)
                    }

                    if isPair, let hint = transfer.item_names.first, !hint.isEmpty {
                        Text(hint)
                            .font(.caption2.monospaced())
                            .foregroundStyle(accent)
                            .lineLimit(1)
                    } else if let err = transfer.error_message, !err.isEmpty {
                        Text(err)
                            .font(.caption2)
                            .foregroundStyle(accent)
                            .lineLimit(1)
                    } else if transfer.isActive || isDone {
                        ProgressView(value: transfer.progressFraction)
                            .tint(accent)
                    }
                }

                if isDone && transfer.direction == "receive" {
                    Button(tr("View", "查看"), action: onOpenInbox)
                        .font(.caption.weight(.semibold))
                        .buttonStyle(.bordered)
                        .controlSize(.mini)
                        .tint(NearlaneColor.info)
                }

                if !transfer.isActive {
                    Button(action: onDismiss) {
                        Image(systemName: "xmark")
                            .font(.caption.weight(.bold))
                            .foregroundStyle(.secondary)
                            .frame(width: 28, height: 28)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(tr("Dismiss transfer status", "关闭进度条"))
                }
            }
        }
        .padding(.horizontal, 14)
    }
}

// MARK: - Received Text / Clipboard Card

struct ReceivedTextCardView: View {
    let snippet: MobileReceivedTextDTO
    let onCopy: () -> Void
    let onDismiss: () -> Void
    @State private var copied = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Text(snippet.peer_name)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(.primary)
                    .lineLimit(1)

                Text(snippet.kind == "clipboard" ? tr("Clipboard", "剪贴板") : tr("Text", "文本"))
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(NearlaneColor.info)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(NearlaneColor.info.opacity(0.12), in: .capsule)

                Spacer()

                Button {
                    copied = true
                    onCopy()
                } label: {
                    Label(
                        copied ? tr("Copied", "已复制") : tr("Copy", "复制"),
                        systemImage: copied ? "checkmark" : "doc.on.doc"
                    )
                    .font(.caption.weight(.semibold))
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .tint(copied ? NearlaneColor.trust : NearlaneColor.info)

                Button(action: onDismiss) {
                    Image(systemName: "xmark")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.tertiary)
                        .frame(width: 30, height: 30)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(tr("Dismiss snippet", "关闭此条文本"))
            }

            Text(snippet.text)
                .font(.callout.monospaced())
                .foregroundStyle(.primary)
                .lineLimit(5)
                .textSelection(.enabled)
        }
        .padding(16)
        .background(NearlaneColor.surface, in: .rect(cornerRadius: 20))
        .overlay(
            RoundedRectangle(cornerRadius: 20)
                .strokeBorder(NearlaneColor.info.opacity(0.24), lineWidth: 1)
        )
    }
}

// MARK: - Native UIActivityViewController Share Sheet Wrapper

struct ActivityShareSheet: UIViewControllerRepresentable {
    let items: [Any]

    func makeUIViewController(context: Context) -> UIActivityViewController {
        UIActivityViewController(activityItems: items, applicationActivities: nil)
    }

    func updateUIViewController(_ uiViewController: UIActivityViewController, context: Context) {}
}
