import CoreImage.CIFilterBuiltins
import SwiftUI

/// Makes another device one of the user's own.
struct PairingView: View {
    enum Way: Hashable { case show, enter }

    @Environment(AppModel.self) private var model
    @State private var way: Way
    @State private var link: String

    /// `link` is an invitation that was opened from outside. It only starts out in the text field,
    /// and so does one that is opened later.
    init(link: String) {
        _link = State(initialValue: link)
        #if os(iOS)
        // Phones scan, computers show.
        _way = State(initialValue: .enter)
        #else
        _way = State(initialValue: link.isEmpty ? .show : .enter)
        #endif
    }

    var body: some View {
        VStack(spacing: Space.group) {
            if let attempt = model.pairing?.attempt {
                AttemptView(attempt: attempt)
            } else {
                Text(Words.pairIntro)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
                Picker(Words.pairTitle, selection: $way) {
                    #if os(iOS)
                    Text(Words.pairScan).tag(Way.enter)
                    Text(Words.pairShow).tag(Way.show)
                    #else
                    Text(Words.pairShow).tag(Way.show)
                    Text(Words.pairEnter).tag(Way.enter)
                    #endif
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                switch way {
                case .show: InvitationView(invitation: model.pairing?.invitation)
                case .enter: EnterView(link: $link)
                }
            }
        }
        .padding(Space.group)
        .animation(.default, value: model.pairing?.attempt?.status)
        .onChange(of: model.openedInvitation) { _, opened in
            if !opened.isEmpty { (link, way) = (opened, .enter) }
        }
        .onDisappear {
            model.openedInvitation = ""
            model.perform("pair_cancel")
        }
    }
}

/// The code for another device to scan.
private struct InvitationView: View {
    @Environment(AppModel.self) private var model
    let invitation: Pairing.Invitation?
    @State private var isExpired = false

    var body: some View {
        VStack(spacing: Space.inset) {
            ZStack {
                RoundedRectangle(cornerRadius: Radius.card).fill(.white)
                if let invitation, !isExpired {
                    QRCode(text: invitation.uri).padding(Space.inset)
                } else if isExpired {
                    VStack(spacing: Space.near) {
                        Text(Words.pairExpired).foregroundStyle(.black)
                        Button(Words.pairRenew, action: open).buttonStyle(.borderedProminent).tint(.accentFill)
                    }
                    .padding()
                } else {
                    ProgressView()
                }
            }
            .frame(width: 220, height: 220)
            Text(Words.pairShowHint).font(.callout).foregroundStyle(.secondary).multilineTextAlignment(.center)
            CopyButton(text: invitation?.uri ?? "", title: Words.pairCopyLink)
                .disabled(invitation == nil || isExpired)
        }
        .onAppear { if invitation == nil { open() } }
        // The engine forgets an invitation once it is no longer valid.
        .onChange(of: invitation) { _, new in isExpired = new == nil }
        .task(id: invitation) {
            guard let invitation else { return }
            try? await Task.sleep(for: .seconds(max(0, Date(milliseconds: invitation.expiresAtMs).timeIntervalSinceNow)))
            if !Task.isCancelled { isExpired = true }
        }
    }

    private func open() {
        model.perform("pair_open")
    }
}

private struct QRCode: View {
    let text: String

    var body: some View {
        if let image {
            Image(decorative: image, scale: 1)
                .interpolation(.none)
                .resizable()
                .accessibilityLabel(Words.pairShow)
        }
    }

    private var image: CGImage? {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(text.utf8)
        filter.correctionLevel = "M"
        return filter.outputImage.flatMap { CIContext().createCGImage($0, from: $0.extent) }
    }
}

/// For a link from the other device, or the address of a device that cannot be found.
private struct EnterView: View {
    @Environment(AppModel.self) private var model
    @Binding var link: String

    var body: some View {
        VStack(spacing: Space.inset) {
            #if os(iOS)
            ScannerView { model.join($0) }
            #endif
            TextField(Words.pairEnterField, text: $link, prompt: Text(Words.pairEnterField))
                .textFieldStyle(.roundedBorder)
                .autocorrectionDisabled()
                #if os(iOS)
                .textInputAutocapitalization(.never)
                .keyboardType(.URL)
                #endif
                .onSubmit(start)
            Text(Words.pairEnterHint).font(.callout).foregroundStyle(.secondary).multilineTextAlignment(.center)
            Button(Words.pairStart, action: start)
                .buttonStyle(.borderedProminent)
                .tint(.accentFill)
                .disabled(link.trimmingCharacters(in: .whitespaces).isEmpty)
        }
    }

    private func start() {
        let link = link.trimmingCharacters(in: .whitespacesAndNewlines)
        if link.hasPrefix("nearlane:") { model.join(link) } else { model.requestPairing(with: link) }
    }
}

/// How pairing is going.
private struct AttemptView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let attempt: Pairing.Attempt

    var body: some View {
        VStack(spacing: Space.group) {
            switch attempt.status {
            case .connecting:
                ProgressView(Words.pairConnecting)
            case .comparing:
                // Never without a code: there would be nothing to compare before trusting the device.
                if let code = attempt.code {
                    Text(Words.pairCompare(name: attempt.peerName)).font(.headline)
                    CodeText(code: code)
                    HStack {
                        Button(Words.pairCompareDiffer, role: .destructive) { model.perform("pair_cancel") }
                        Button(Words.pairCompareMatch) { model.perform("pair_confirm") }
                            .buttonStyle(.borderedProminent)
                            .tint(.accentFill)
                    }
                }
            case .waiting:
                if let code = attempt.code { CodeText(code: code) }
                ProgressView(Words.pairWaiting(name: attempt.peerName))
            case .paired:
                Label(Words.pairDone(name: attempt.peerName), systemImage: "checkmark.circle.fill")
                    .font(.headline)
                    .foregroundStyle(.primary, .success)
                Button(Words.actionDone) { dismiss() }
                    .buttonStyle(.borderedProminent)
                    .tint(.accentFill)
                    .keyboardShortcut(.defaultAction)
            case .failed:
                Notice(text: attempt.error?.words ?? Words.errorInternal, color: .danger)
                Button(Words.actionRetry) { model.perform("pair_cancel") }
            }
        }
        .multilineTextAlignment(.center)
        .frame(maxWidth: .infinity, minHeight: 220)
    }
}
