import Foundation
import Testing

/// Answers like the engine, from what a test puts in.
private actor FakeEngine: Engine {
    private var snapshot: [String: Any]
    private var revision = 1
    private var refused: Set<String> = []
    private(set) var calls: [String] = []

    init(_ state: String) throws {
        snapshot = try JSONSerialization.jsonObject(with: sample(state)) as? [String: Any] ?? [:]
    }

    /// Changes parts of the snapshot, given as JSON.
    func change(_ parts: [String: String]) throws {
        for (key, json) in parts { snapshot[key] = try JSONSerialization.jsonObject(with: Data(json.utf8), options: .fragmentsAllowed) }
        revision += 1
    }

    func refuse(_ methods: Set<String>) { refused = methods }

    func prepare() async throws {
        if refused.contains("prepare") { throw EngineError(code: "not_running", detail: "") }
    }

    func exchange(_ request: Data) async throws -> Data {
        let request = try JSONSerialization.jsonObject(with: request) as? [String: Any]
        let method = request?["method"] as? String ?? ""
        switch method {
        case "wait":
            let known = (request?["params"] as? [String: Any])?["revision"] as? Int
            while revision == known { try await Task.sleep(for: .milliseconds(5)) }
            fallthrough
        case "snapshot":
            snapshot["revision"] = revision
            return try JSONSerialization.data(withJSONObject: ["ok": snapshot])
        default:
            calls.append(method)
            guard !refused.contains(method) else { return Data(#"{"error":{"code":"offline","detail":""}}"#.utf8) }
            if method == "pair_cancel" { try change(["pairing": noPairing]) }
            return Data(#"{"ok":{"id":"new"}}"#.utf8)
        }
    }
}

private let states = URL(filePath: #filePath).appending(path: "../../../../tests/ui-states").standardizedFileURL
private let noPairing = #"{"invitation":null,"attempt":null}"#

private func attempt(_ status: String) -> String {
    #"{"invitation":null,"attempt":{"peer_name":"Kitchen iPad","code":null,"status":"\#(status)","error":null}}"#
}

/// From tests/ui-states/make.py.
private func sample(_ state: String) throws -> Data {
    try Data(contentsOf: states.appending(path: "\(state).json"))
}

@MainActor
private func running(_ engine: FakeEngine, _ test: (AppModel) async throws -> Void) async throws {
    let model = AppModel(engine: engine)
    let following = Task { await model.follow() }
    defer { following.cancel() }
    try await until { model.connection != .starting }
    try await test(model)
}

@MainActor
private func until(_ condition: () async -> Bool, line: SourceLocation = #_sourceLocation) async throws {
    for _ in 0..<1000 {
        if await condition() { return }
        try await Task.sleep(for: .milliseconds(5))
    }
    Issue.record("waited in vain", sourceLocation: line)
}

@MainActor
struct AppModelTests {
    @Test func everySampleCanBeRead() async throws {
        let names = try FileManager.default.contentsOfDirectory(atPath: states.path()).filter { $0.hasSuffix(".json") }
        #expect(names.count > 10, "run tests/ui-states/make.py")
        for name in names {
            try await running(FakeEngine(String(name.dropLast(5)))) { #expect($0.connection == .running, "\(name)") }
        }
    }

    @Test func agreeingToPairLeadsToItsOutcome() async throws {
        let engine = try FakeEngine("questions")
        try await engine.change(["pairing": attempt("failed")])
        try await running(engine) { model in
            let question = try #require(model.approvals.first { $0.kind == .pairing })
            model.answer(question.id, accept: true)
            try await until { await engine.calls == ["pair_cancel", "answer"] }
            // The outcome of an earlier attempt is none of this one.
            #expect(!model.showsPairing)
            try await engine.change(["pairing": attempt("waiting")])
            try await until { model.showsPairing }
            #expect(model.pairing?.attempt?.status == .waiting)
        }
    }

    @Test func otherAnswersOpenNothing() async throws {
        let engine = try FakeEngine("questions")
        try await running(engine) { model in
            for question in model.approvals { model.answer(question.id, accept: question.kind != .pairing) }
            try await until { await engine.calls.count == model.approvals.count }
            try await engine.change(["pairing": attempt("waiting"), "version": #""next""#])
            try await until { model.version == "next" }
            #expect(!model.showsPairing)
        }
    }

    @Test func pairingStartsAfresh() async throws {
        let engine = try FakeEngine("pair-paired")
        try await running(engine) { model in
            model.openPairing()
            try await until { model.showsPairing }
            #expect(model.pairing?.attempt == nil)
        }
    }

    @Test func aLinkNeverInterruptsPairing() async throws {
        let engine = try FakeEngine("pair-comparing")
        try await running(engine) { model in
            let link = try #require(URL(string: "nearlane://pair?a=1"))
            model.open([link])
            try await until { model.showsPairing }
            #expect(model.openedInvitation == link.absoluteString)
            #expect(model.pairing?.attempt?.status == .comparing)
            // It takes a tap to join.
            #expect(await engine.calls.isEmpty)
        }
    }

    @Test func aRefusedRequestToPairShowsWhy() async throws {
        let engine = try FakeEngine("normal")
        await engine.refuse(["pair_request"])
        try await running(engine) { model in
            model.requestPairing(with: "pixel")
            try await until { model.failure != nil }
            // Whatever comes later was not asked for here.
            try await engine.change(["pairing": attempt("waiting")])
            try await until { model.pairing?.attempt != nil }
            #expect(!model.showsPairing)
        }
    }

    @Test func whatCouldNotBeSentComesBack() async throws {
        let engine = try FakeEngine("normal")
        await engine.refuse(["send"])
        try await running(engine) { model in
            let file = URL(filePath: "/tmp/a.txt")
            model.draft = Draft(files: [file], message: "sent")
            model.sendDraft(to: "mac")
            #expect(model.draft.isEmpty)
            model.draft.message = "newer"
            try await until { model.failure != nil && !model.draft.files.isEmpty }
            #expect(model.draft == Draft(files: [file], message: "newer"))
        }
    }

    @Test func theRecipientStaysTheOneThatWasChosen() async throws {
        let engine = try FakeEngine("normal")
        try await running(engine) { model in
            #expect(model.recipient == model.devices.first?.id)
            func device(_ id: String, trusted: Bool) -> String {
                #"{"id":"\#(id)","name":"New","trusted":\#(trusted),"online":true,"address":null}"#
            }
            try await engine.change(["devices": "[\(device("nl-1234abcd", trusted: false)),\(device("other", trusted: true))]"])
            try await until { model.devices.count == 2 }
            #expect(model.recipientDevice == nil, "it must not fall back to another device")

            model.recipient = "nl-1234abcd"
            try await engine.change(["devices": "[\(device("other", trusted: true)),\(device("1234abcdef", trusted: true))]"])
            try await until { model.recipient == "1234abcdef" }
        }
    }

    @Test func itSaysWhyThereIsNoEngineAndGoesOnWhenThereIs() async throws {
        let engine = try FakeEngine("normal")
        await engine.refuse(["prepare"])
        try await running(engine) { model in
            #expect(model.connection == .failed(EngineError(code: "not_running", detail: "")))
            await engine.refuse([])
            try await until { model.connection == .running }
        }
    }
}
