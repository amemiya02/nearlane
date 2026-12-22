import SwiftUI

/// Everything the interface shows and does. The engine owns the truth, this follows it.
@MainActor @Observable
final class AppModel {
    enum Connection: Equatable {
        case starting, running
        case failed(EngineError)
    }

    private(set) var connection = Connection.starting
    private(set) var version = ""
    private(set) var thisDevice: ThisDevice?
    private(set) var devices: [Device] = []
    private(set) var approvals: [Approval] = []
    private(set) var transfers: [Transfer] = []
    private(set) var texts: [String: ReceivedText] = [:]
    private(set) var pairing: Pairing?

    /// The device chosen in the window of the Mac app. On iOS, the open page tells.
    var recipient: Device.ID?
    var draft = Draft()
    /// Whether the dialog to choose files is open.
    var picksFiles = false
    var showsPairing = false
    /// An invitation that was opened as a link. Joining it takes a tap, because any page can have links.
    var openedInvitation = ""
    /// Set until an attempt begins that the user has just asked for or agreed to.
    @ObservationIgnored private var awaitsPairing = false
    /// Something the user asked for that did not work.
    var failure: EngineError?

    @ObservationIgnored let engine: any Engine
    /// Told about changes that people should hear about while they look elsewhere.
    @ObservationIgnored var onChange: ((_ before: [Transfer], _ after: AppModel) -> Void)?

    init(engine: any Engine) {
        self.engine = engine
        // Now, because nothing can be in a draft yet.
        Outgoing.shared.removeLeftovers()
    }

    /// Nil for a chosen device that is gone.
    var recipientDevice: Device? { recipient.flatMap(device) }
    var runningCount: Int { transfers.count { $0.isRunning } }
    var hasFinished: Bool { transfers.contains { $0.isOver } }

    /// Pairing gives a device its full id. It begins with the digits that the device had in its label
    /// before, such as `nl-1234abcd`.
    func device(_ id: Device.ID) -> Device? {
        devices.first { $0.id == id }
            ?? devices.first { $0.trusted && id.hasPrefix("nl-") && $0.id.hasPrefix(id.dropFirst(3)) }
    }

    /// The transfer to show next to a device.
    func activeTransfer(with device: Device) -> Transfer? {
        transfers.first { $0.peerId == device.id && $0.isRunning }
    }

    // MARK: Following the engine

    /// Follows the engine until cancelled.
    func follow() async {
        var revision: UInt64?
        while !Task.isCancelled {
            do {
                if revision == nil { try await engine.prepare() }
                let snapshot: Snapshot = if let revision {
                    try await engine.call("wait", ["revision": revision])
                } else {
                    try await engine.call("snapshot")
                }
                revision = snapshot.revision
                show(snapshot)
            } catch where Task.isCancelled {
                return
            } catch {
                revision = nil
                update(\.connection, .failed(Self.explain(error)))
                try? await Task.sleep(for: .seconds(2))
            }
        }
    }

    private func show(_ snapshot: Snapshot) {
        let before = transfers
        // Views follow single properties, so each one changes only when it has to.
        update(\.connection, .running)
        update(\.version, snapshot.version)
        update(\.thisDevice, snapshot.thisDevice)
        update(\.devices, snapshot.devices)
        update(\.approvals, snapshot.approvals)
        update(\.transfers, snapshot.transfers)
        update(\.texts, Dictionary(snapshot.texts.map { ($0.id, $0) }) { first, _ in first })
        update(\.pairing, snapshot.pairing)
        if awaitsPairing, pairing?.attempt != nil {
            awaitsPairing = false
            showsPairing = true
        }
        // Only to start with. Whoever picked a device must not send to another one because it went away.
        if recipient == nil { recipient = devices.first?.id }
        if let device = recipientDevice { update(\.recipient, device.id) }
        Outgoing.shared.clean(before: before, after: transfers)
        onChange?(before, self)
    }

    private func update<Value: Equatable>(_ path: ReferenceWritableKeyPath<AppModel, Value>, _ value: Value) {
        if self[keyPath: path] != value { self[keyPath: path] = value }
    }

    static func explain(_ error: any Error) -> EngineError {
        error as? EngineError ?? EngineError(code: "internal", detail: String(describing: error))
    }

    // MARK: Actions

    /// Tries once more to start an engine that has failed.
    func restart() {
        connection = .starting
        Task { await engine.retry() }
    }

    /// Opens a link or files from outside the app.
    func open(_ urls: [URL]) {
        draft.add(urls)
        if let link = urls.first(where: { $0.scheme == "nearlane" }) {
            openPairing(with: link.absoluteString)
        }
    }

    /// Shows the ways to pair, or the attempt that is under way.
    func openPairing(with link: String = "") {
        Task {
            await endFinishedPairing()
            openedInvitation = link
            showsPairing = true
        }
    }

    func join(_ link: String) {
        startPairing("pair_join", ["uri": link])
    }

    /// Pairs with a nearby device, by comparing a code.
    func requestPairing(with device: String) {
        startPairing("pair_request", ["to": device])
    }

    func answer(_ approval: Approval.ID, accept: Bool, block: Bool = false) {
        let params: [String: any Sendable] = ["id": approval, "accept": accept, "block": block]
        let isPairing = approvals.contains { $0.id == approval && $0.kind == .pairing }
        if accept, isPairing { startPairing("answer", params) } else { perform("answer", params) }
    }

    /// Asks for something that starts an attempt to pair, and shows how it goes.
    private func startPairing(_ method: String, _ params: [String: any Sendable]) {
        Task {
            await endFinishedPairing()
            awaitsPairing = true
            if await ask(method, params) == nil { awaitsPairing = false }
        }
    }

    /// The engine keeps the outcome until then, and it would look like that of what comes next.
    private func endFinishedPairing() async {
        guard let status = pairing?.attempt?.status, status == .paired || status == .failed else { return }
        // The engine tells only a moment later.
        if await ask("pair_cancel") != nil { pairing = nil }
    }

    /// Asks the engine for something and shows the reason if it does not work.
    @discardableResult
    func ask<Result: Decodable & Sendable>(
        _ method: String, _ params: [String: any Sendable] = [:], as: Result.Type = Nothing.self
    ) async -> Result? {
        do {
            return try await engine.call(method, params)
        } catch {
            failure = Self.explain(error)
            return nil
        }
    }

    func perform(_ method: String, _ params: [String: any Sendable] = [:]) {
        Task { await ask(method, params) }
    }

    /// Adds to the draft and says so if something had to be left out.
    func add(_ more: Draft) {
        draft.add(more)
        if more.isIncomplete { failure = EngineError(code: "source_unreadable", detail: "could not be copied") }
    }

    func sendDraft(to device: Device.ID) {
        send(draft, to: device)
        draft = Draft()
    }

    /// What could not even be started comes back to the draft.
    func send(_ draft: Draft, to device: Device.ID) {
        Task {
            struct Started: Decodable { let id: String }
            var unsent = Draft()
            if !draft.files.isEmpty {
                let paths = draft.files.map { $0.path(percentEncoded: false) }
                let started = await ask("send", ["to": device, "paths": paths], as: Started.self)
                if let started { Outgoing.shared.transfer(started.id, uses: draft.files) } else { unsent.files = draft.files }
            }
            if !draft.trimmedMessage.isEmpty {
                let started = await ask("send_text", ["to": device, "text": draft.trimmedMessage], as: Started.self)
                if started == nil { unsent.message = draft.message }
            }
            guard !unsent.isEmpty else { return }
            unsent.add(self.draft)
            self.draft = unsent
        }
    }
}
