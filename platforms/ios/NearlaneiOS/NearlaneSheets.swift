import SwiftUI
import UIKit

// MARK: - Unified Enum Sheet Routing (Zero Boolean Flag Sprawl)

enum NearlaneActiveSheet: Identifiable {
    case peerAction(MobilePeerDTO)
    case visibility
    case textComposer(MobilePeerDTO?)
    case manualIp
    case pairOpen
    case pairJoin
    case shareFile(URL)

    var id: String {
        switch self {
        case .peerAction(let peer): return "peer_\(peer.id)"
        case .visibility: return "visibility"
        case .textComposer(let peer): return "text_\(peer?.id ?? "stage")"
        case .manualIp: return "manual_ip"
        case .pairOpen: return "pair_open"
        case .pairJoin: return "pair_join"
        case .shareFile(let url): return "share_\(url.path)"
        }
    }
}

// MARK: - 1. Peer Action Sheet (Thumb-Zone 5-Category Send + 1-Tap Fleet Trust Pairing)

struct PeerActionSheet: View {
    @Environment(\.dismiss) private var dismiss
    let peer: MobilePeerDTO
    let busy: Bool
    let onSelectCategory: (NearlaneCategory) -> Void
    let onPairAsFleet: () -> Void

    @ScaledMetric(relativeTo: .title3) private var avatarSize: CGFloat = 48

    private let topRow: [NearlaneCategory] = [.media, .file, .folder]
    private let bottomRow: [NearlaneCategory] = [.text, .clipboard]

    var body: some View {
        VStack(spacing: 18) {
            // Peer identity header
            HStack(spacing: 12) {
                Circle()
                    .fill(peer.is_fleet_hint ? NearlaneColor.trust.opacity(0.14) : NearlaneColor.surfaceSubtle)
                    .frame(width: avatarSize, height: avatarSize)
                    .overlay {
                        Image(systemName: peer.is_fleet_hint ? "checkmark.shield.fill" : (peer.isPhoneLike ? "iphone" : "laptopcomputer"))
                            .font(.title3.weight(.semibold))
                            .foregroundStyle(peer.is_fleet_hint ? NearlaneColor.trust : .primary)
                    }

                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 8) {
                        Text(tr("Send to \(peer.displayName)", "发送至 \(peer.displayName)"))
                            .font(.headline)
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                        if peer.is_fleet_hint {
                            Text(tr("My Fleet", "自有设备"))
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(NearlaneColor.trust)
                                .padding(.horizontal, 8)
                                .padding(.vertical, 3)
                                .background(NearlaneColor.trust.opacity(0.14), in: .capsule)
                        }
                    }
                    Text(
                        peer.is_fleet_hint
                            ? "\(peer.preferredAddress ?? "") · \(tr("Auto-accept", "免确认直传"))"
                            : "\(peer.preferredAddress ?? "") · \(tr("Guest confirms", "访客需确认"))"
                    )
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                }

                Spacer()
            }

            // 5 Color-Coded Category Tiles
            VStack(spacing: 10) {
                HStack(spacing: 10) {
                    ForEach(topRow) { category in
                        PeerCategoryTile(category: category, disabled: busy) {
                            dismiss()
                            onSelectCategory(category)
                        }
                    }
                }
                HStack(spacing: 10) {
                    ForEach(bottomRow) { category in
                        PeerCategoryTile(category: category, disabled: busy) {
                            dismiss()
                            onSelectCategory(category)
                        }
                    }
                }
            }

            // Dedicated 1-Tap Fleet Pairing Action for Guest Peers
            if !peer.is_fleet_hint {
                Button {
                    dismiss()
                    onPairAsFleet()
                } label: {
                    HStack(spacing: 12) {
                        Image(systemName: "checkmark.shield.fill")
                            .font(.title3)
                            .foregroundStyle(NearlaneColor.trust)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(tr("Mark as My Fleet", "设为自有设备"))
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(NearlaneColor.trust)
                            Text(tr("Verify 6-digit SAS code once to unlock zero-prompt auto-accept.", "双方核对 6 位验证码完成配对，此后互传免弹窗自动接收"))
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .multilineTextAlignment(.leading)
                        }
                        Spacer()
                        Image(systemName: "chevron.right")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(NearlaneColor.trust)
                    }
                    .padding(14)
                    .background(NearlaneColor.trust.opacity(0.12), in: .rect(cornerRadius: 16))
                }
                .buttonStyle(.plain)
                .disabled(busy)
            }

            Spacer(minLength: 0)
        }
        .padding(.horizontal, 20)
        .padding(.top, 22)
        .padding(.bottom, 16)
        .presentationDetents([.medium])
        .presentationDragIndicator(.visible)
    }
}

private struct PeerCategoryTile: View {
    let category: NearlaneCategory
    let disabled: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            VStack(spacing: 8) {
                Circle()
                    .fill(category.tint.opacity(0.14))
                    .frame(width: 40, height: 40)
                    .overlay {
                        Image(systemName: category.symbol)
                            .font(.callout.weight(.semibold))
                            .foregroundStyle(disabled ? .secondary : category.tint)
                    }
                Text(category.sheetTitle)
                    .font(.caption.weight(.medium))
                    .foregroundStyle(disabled ? .secondary : .primary)
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity)
            .frame(height: 86)
            .background(NearlaneColor.surfaceSubtle, in: .rect(cornerRadius: 16))
        }
        .buttonStyle(.plain)
        .disabled(disabled)
        .accessibilityLabel(category.sheetTitle)
    }
}

// MARK: - 2. Visibility & Local Identity Sheet

struct VisibilityAndIdentitySheet: View {
    @Environment(NearlaneMobileCoordinator.self) private var coordinator
    @Environment(\.dismiss) private var dismiss

    private let options: [(mode: String, title: String, desc: String)] = [
        ("Everyone", tr("Everyone", "所有人可见"), tr("Any Nearlane device on the same Wi-Fi can discover you; guests require approval.", "同一 Wi-Fi 下的设备均可发现本机；陌生访客传文件需手动确认")),
        ("FleetOnly", tr("My Fleet Only", "仅自有设备可见"), tr("Hides device name; only paired Fleet devices discover and auto-send.", "隐藏设备名，仅已配对自有设备可通过加密标签发现并免弹窗直传")),
        ("Stealth", tr("Stealth Mode", "隐身模式"), tr("Stops broadcasting discovery; you can still send files out.", "不对外广播，附近设备无法搜到本机（不影响你主动发送）"))
    ]

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    // Copyable LAN address card
                    Button {
                        if !coordinator.localLanAddress.isEmpty {
                            coordinator.copyText(coordinator.localLanAddress, label: tr("local address", "本机地址"))
                        }
                    } label: {
                        HStack(spacing: 12) {
                            Circle()
                                .fill(coordinator.isListeningForeground ? NearlaneColor.trust : NearlaneColor.warning)
                                .frame(width: 10, height: 10)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(coordinator.deviceName)
                                    .font(.subheadline.weight(.semibold))
                                    .foregroundStyle(.primary)
                                Text(
                                    coordinator.isListeningForeground
                                        ? "\(coordinator.localLanAddress.isEmpty ? "UDP \(coordinator.listenPort)" : coordinator.localLanAddress) · QUIC mTLS 1.3"
                                        : tr("Starting local engine…", "正在启动本地传输引擎…")
                                )
                                .font(.caption.monospaced())
                                .foregroundStyle(.secondary)
                            }
                            Spacer()
                            if !coordinator.localLanAddress.isEmpty {
                                Label(tr("Copy", "复制"), systemImage: "doc.on.doc")
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(NearlaneColor.info)
                                    .padding(.horizontal, 10)
                                    .padding(.vertical, 6)
                                    .background(NearlaneColor.info.opacity(0.12), in: .capsule)
                            }
                        }
                        .padding(16)
                        .background(NearlaneColor.surface, in: .rect(cornerRadius: 16))
                    }
                    .buttonStyle(.plain)
                    .disabled(coordinator.localLanAddress.isEmpty)

                    // 3 clear visibility modes
                    VStack(spacing: 10) {
                        ForEach(options, id: \.mode) { opt in
                            let selected = coordinator.visibilityMode == opt.mode
                            Button {
                                coordinator.setVisibility(opt.mode)
                                dismiss()
                            } label: {
                                HStack(spacing: 12) {
                                    VStack(alignment: .leading, spacing: 3) {
                                        Text(opt.title)
                                            .font(.subheadline.weight(.semibold))
                                            .foregroundStyle(selected ? NearlaneColor.info : .primary)
                                        Text(opt.desc)
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                            .multilineTextAlignment(.leading)
                                    }
                                    Spacer()
                                    if selected {
                                        Image(systemName: "checkmark.circle.fill")
                                            .font(.title3)
                                            .foregroundStyle(NearlaneColor.info)
                                    }
                                }
                                .padding(15)
                                .background(
                                    selected ? NearlaneColor.info.opacity(0.10) : NearlaneColor.surface,
                                    in: .rect(cornerRadius: 16)
                                )
                                .overlay(
                                    RoundedRectangle(cornerRadius: 16)
                                        .strokeBorder(selected ? NearlaneColor.info.opacity(0.6) : .clear, lineWidth: 1.5)
                                )
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }
                .padding(20)
            }
            .scrollIndicators(.hidden)
            .background(NearlaneColor.canvas)
            .navigationTitle(tr("Identity & Visibility", "本机状态与可见性"))
            .toolbarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(tr("Done", "完成")) { dismiss() }
                }
            }
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
    }
}

// MARK: - 3. Global High-Trust SAS Approval Sheet (Guest Transfer OR 1-Tap Fleet Pairing)

struct SasApprovalSheet: View {
    let offer: MobileGuestOfferDTO
    let onAccept: () -> Void
    let onDecline: () -> Void

    var body: some View {
        VStack(spacing: 18) {
            Circle()
                .fill(offer.isPairing ? NearlaneColor.trust.opacity(0.14) : NearlaneColor.warning.opacity(0.14))
                .frame(width: 56, height: 56)
                .overlay {
                    Image(systemName: offer.isPairing ? "checkmark.shield.fill" : "tray.and.arrow.down.fill")
                        .font(.title2.weight(.semibold))
                        .foregroundStyle(offer.isPairing ? NearlaneColor.trust : NearlaneColor.warning)
                }

            VStack(spacing: 4) {
                Text(offer.isPairing ? tr("Fleet Pairing Request", "收到自有设备配对请求") : tr("Incoming Transfer", "收到传入传输请求"))
                    .font(.title3.bold())
                Text(tr("From \(offer.peer_name)", "来自 \(offer.peer_name)"))
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
            }

            // High-legibility SAS code pill
            VStack(spacing: 4) {
                Text(tr("6-Digit Verification Code (SAS)", "安全核对码 (SAS)"))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Text(formatSasCode(offer.sas_code))
                    .font(.system(size: 32, weight: .bold, design: .monospaced))
                    .monospacedDigit()
                    .kerning(3)
                    .foregroundStyle(.primary)
            }
            .frame(maxWidth: .infinity)
            .padding(.vertical, 16)
            .background(NearlaneColor.surfaceSubtle, in: .rect(cornerRadius: 18))

            if offer.isPairing {
                Text(tr("Verify the 6-digit code matches the other screen. Once confirmed, both devices become My Fleet with zero-prompt transfers.", "请核对对方屏幕显示的 6 位验证码一致。确认后双方互为「自有设备」，此后互传文件与文本将免弹窗自动接收。"))
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
            } else {
                VStack(spacing: 6) {
                    Text(tr("\(offer.total_entries) item(s) · \(formatBinaryBytes(offer.total_bytes))", "\(offer.total_entries) 项 · \(formatBinaryBytes(offer.total_bytes))"))
                        .font(.subheadline.weight(.semibold))
                    if !offer.top_level_names.isEmpty {
                        Text(offer.top_level_names.joined(separator: "、"))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(3)
                            .multilineTextAlignment(.center)
                    }
                    if offer.has_executable {
                        Label(tr("Contains executable file — verify sender first", "包含可执行文件/安装包，请确认发送方可靠"), systemImage: "exclamationmark.triangle.fill")
                            .font(.caption.weight(.medium))
                            .foregroundStyle(NearlaneColor.warning)
                            .padding(.horizontal, 12)
                            .padding(.vertical, 6)
                            .background(NearlaneColor.warning.opacity(0.14), in: .rect(cornerRadius: 10))
                    }
                }
            }

            Spacer(minLength: 4)

            // Full-width thumb-zone CTA pair
            HStack(spacing: 12) {
                Button(action: onDecline) {
                    Text(tr("Decline", "拒绝"))
                        .font(.headline)
                        .frame(maxWidth: .infinity)
                        .frame(height: 50)
                }
                .buttonStyle(.bordered)
                .buttonBorderShape(.capsule)
                .tint(.secondary)

                Button(action: onAccept) {
                    Text(offer.isPairing ? tr("Confirm Pair", "确认配对") : tr("Accept", "接受"))
                        .font(.headline)
                        .frame(maxWidth: .infinity)
                        .frame(height: 50)
                }
                .buttonStyle(.borderedProminent)
                .buttonBorderShape(.capsule)
                .tint(offer.isPairing ? NearlaneColor.trust : NearlaneColor.brand)
            }
        }
        .padding(.horizontal, 24)
        .padding(.vertical, 24)
        .interactiveDismissDisabled(true)
        .presentationDetents([.medium])
    }
}

// MARK: - 4. Text Composer Sheet

struct TextComposerSheet: View {
    @Environment(NearlaneMobileCoordinator.self) private var coordinator
    @Environment(\.dismiss) private var dismiss
    let targetPeer: MobilePeerDTO?
    @State private var draft = ""

    private var effectivePeer: MobilePeerDTO? {
        targetPeer ?? coordinator.sortedPeers.first
    }

    private var canSend: Bool {
        !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var body: some View {
        NavigationStack {
            VStack(spacing: 14) {
                TextEditor(text: $draft)
                    .font(.body)
                    .padding(10)
                    .frame(minHeight: 150)
                    .background(NearlaneColor.surface, in: .rect(cornerRadius: 16))
                    .overlay(alignment: .topLeading) {
                        if draft.isEmpty {
                            Text(tr("Type notes, code snippets, or links…", "输入文字、代码片段或链接…"))
                                .font(.body)
                                .foregroundStyle(.tertiary)
                                .padding(.horizontal, 16)
                                .padding(.vertical, 18)
                                .allowsHitTesting(false)
                        }
                    }

                HStack(spacing: 10) {
                    Button {
                        coordinator.stageText(draft, isClipboard: false)
                        dismiss()
                    } label: {
                        Text(tr("Add to Queue", "加入队列"))
                            .font(.subheadline.weight(.semibold))
                            .frame(maxWidth: .infinity)
                            .frame(height: 46)
                    }
                    .buttonStyle(.bordered)
                    .buttonBorderShape(.capsule)
                    .disabled(!canSend)

                    if let peer = effectivePeer, let addr = peer.preferredAddress {
                        Button {
                            coordinator.sendTextDirectly(
                                to: addr,
                                displayName: peer.displayName,
                                fleetSpkiHex: peer.known_spki_hash,
                                text: draft
                            )
                            dismiss()
                        } label: {
                            Text(tr("Send to \(peer.displayName)", "发送至 \(peer.displayName)"))
                                .font(.subheadline.weight(.semibold))
                                .lineLimit(1)
                                .frame(maxWidth: .infinity)
                                .frame(height: 46)
                        }
                        .buttonStyle(.borderedProminent)
                        .buttonBorderShape(.capsule)
                        .tint(NearlaneColor.brand)
                        .disabled(!canSend || coordinator.isSending)
                    }
                }

                Spacer()
            }
            .padding(20)
            .background(NearlaneColor.canvas)
            .navigationTitle(targetPeer.map { tr("Text to \($0.displayName)", "发文本至 \($0.displayName)") } ?? tr("Send Text", "输入文本"))
            .toolbarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(tr("Cancel", "取消")) { dismiss() }
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button(tr("Paste", "粘贴")) {
                        if let str = UIPasteboard.general.string, !str.isEmpty {
                            draft = str
                        }
                    }
                }
            }
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
    }
}

// MARK: - 5. Manual IP Sheet

struct ManualIpSheet: View {
    @Environment(NearlaneMobileCoordinator.self) private var coordinator
    @Environment(\.dismiss) private var dismiss
    @Binding var addressDraft: String
    let onConfirmAddress: (String) -> Void

    private var isValid: Bool {
        addressDraft.trimmingCharacters(in: .whitespacesAndNewlines).contains(":")
    }

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 14) {
                Text(tr("Use when router AP isolation or cross-subnet rules block automatic Wi-Fi discovery.", "当路由开启 AP 隔离或跨网段无法自动发现时，可输入对方显示的局域网 IP:端口 直连。"))
                    .font(.footnote)
                    .foregroundStyle(.secondary)

                TextField(tr("e.g. 192.168.40.214:53318", "例如 192.168.40.214:53318"), text: $addressDraft)
                    .font(.body.monospaced())
                    .keyboardType(.numbersAndPunctuation)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .padding(14)
                    .background(NearlaneColor.surface, in: .rect(cornerRadius: 14))

                Button {
                    let trimmed = addressDraft.trimmingCharacters(in: .whitespacesAndNewlines)
                    dismiss()
                    onConfirmAddress(trimmed)
                } label: {
                    Text(
                        coordinator.stagedItems.isEmpty
                            ? tr("Pick Files & Send", "选择文件并发送")
                            : tr("Send \(coordinator.stagedItems.count) Staged Item(s)", "立即发送（\(coordinator.stagedItems.count) 项）")
                    )
                    .font(.headline)
                    .frame(maxWidth: .infinity)
                    .frame(height: 50)
                }
                .buttonStyle(.borderedProminent)
                .buttonBorderShape(.capsule)
                .tint(NearlaneColor.brand)
                .disabled(!isValid)

                Spacer()
            }
            .padding(20)
            .background(NearlaneColor.canvas)
            .navigationTitle(tr("Manual IP Direct", "手动 IP 直连"))
            .toolbarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(tr("Cancel", "取消")) { dismiss() }
                }
            }
        }
        .presentationDetents([.medium])
        .presentationDragIndicator(.visible)
    }
}

// MARK: - 6. Pairing Open & Join Sheets

struct PairOpenSheet: View {
    @Environment(NearlaneMobileCoordinator.self) private var coordinator
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 14) {
                Text(tr("Paste this encrypted URI in Nearlane on your other device within 120 seconds (Settings → Join Pairing).", "在另一台设备的 Nearlane「设置 → 加入已有配对」粘贴下方链接（120 秒有效），完成后双方免弹窗直传："))
                    .font(.footnote)
                    .foregroundStyle(.secondary)

                Text(coordinator.pairingUri.isEmpty ? tr("Generating pairing URI…", "正在生成加密配对链接…") : coordinator.pairingUri)
                    .font(.caption.monospaced())
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(14)
                    .background(NearlaneColor.surface, in: .rect(cornerRadius: 14))

                Button {
                    coordinator.copyText(coordinator.pairingUri, label: tr("pairing link", "配对链接"))
                } label: {
                    Label(tr("Copy Pairing Link", "复制配对链接"), systemImage: "doc.on.doc")
                        .font(.headline)
                        .frame(maxWidth: .infinity)
                        .frame(height: 50)
                }
                .buttonStyle(.borderedProminent)
                .buttonBorderShape(.capsule)
                .tint(NearlaneColor.brand)
                .disabled(coordinator.pairingUri.isEmpty)

                Spacer()
            }
            .padding(20)
            .background(NearlaneColor.canvas)
            .navigationTitle(tr("Pairing Link (120s)", "配对链接（120s）"))
            .toolbarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(tr("Done", "完成")) { dismiss() }
                }
            }
        }
        .presentationDetents([.medium])
        .presentationDragIndicator(.visible)
    }
}

struct PairJoinSheet: View {
    @Environment(NearlaneMobileCoordinator.self) private var coordinator
    @Environment(\.dismiss) private var dismiss
    @State private var uriDraft = ""

    private var canJoin: Bool {
        uriDraft.trimmingCharacters(in: .whitespacesAndNewlines).hasPrefix("nearlane://")
    }

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 14) {
                TextField(tr("Paste nearlane://pair?... link", "粘贴 nearlane://pair?... 链接"), text: $uriDraft)
                    .font(.footnote.monospaced())
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .padding(14)
                    .background(NearlaneColor.surface, in: .rect(cornerRadius: 14))

                Button {
                    coordinator.joinPairingUri(uriDraft)
                    dismiss()
                } label: {
                    Text(tr("Join My Fleet", "加入自有设备组"))
                        .font(.headline)
                        .frame(maxWidth: .infinity)
                        .frame(height: 50)
                }
                .buttonStyle(.borderedProminent)
                .buttonBorderShape(.capsule)
                .tint(NearlaneColor.brand)
                .disabled(!canJoin || coordinator.isSending)

                Spacer()
            }
            .padding(20)
            .background(NearlaneColor.canvas)
            .navigationTitle(tr("Join Pairing", "加入已有配对"))
            .toolbarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(tr("Cancel", "取消")) { dismiss() }
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button(tr("Paste", "粘贴")) {
                        if let str = UIPasteboard.general.string?.trimmingCharacters(in: .whitespacesAndNewlines),
                           str.hasPrefix("nearlane://") {
                            uriDraft = str
                        }
                    }
                }
            }
        }
        .presentationDetents([.medium])
        .presentationDragIndicator(.visible)
    }
}
