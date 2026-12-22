import Foundation

/// A way to reach the engine: the background service on a Mac, or a library inside the iOS app.
protocol Engine: Sendable {
    /// Makes sure that the engine runs. Called first, and again whenever it stops answering.
    func prepare() async throws
    /// Passes on one request and returns the reply, both JSON.
    func exchange(_ request: Data) async throws -> Data
    /// The user wants another try, however often it has failed before.
    func retry() async
}

/// The result of requests that return nothing of interest.
struct Nothing: Decodable, Sendable {
    init(from decoder: any Decoder) throws {}
}

extension Engine {
    func retry() async {}

    func call<Result: Decodable & Sendable>(_ method: String, _ params: [String: any Sendable] = [:]) async throws -> Result {
        var request: [String: Any] = ["method": method]
        if !params.isEmpty { request["params"] = params }
        let reply = try await exchange(JSONSerialization.data(withJSONObject: request))
        return try await Reply<Result>.read(reply)
    }
}

private struct Reply<Result: Decodable & Sendable>: Decodable, Sendable {
    let ok: Result?
    let error: EngineError?

    /// Long lists take a moment to decode, so this stays off the main thread.
    @concurrent
    static func read(_ data: Data) async throws -> Result {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let reply = try decoder.decode(Self.self, from: data)
        if let error = reply.error { throw error }
        if let ok = reply.ok { return ok }
        // `null` decodes as nil.
        return try decoder.decode(Result.self, from: Data("{}".utf8))
    }
}

/// Runs something that blocks without holding up Swift's own few threads.
func blocking<Value: Sendable>(_ work: @escaping @Sendable () throws -> Value) async throws -> Value {
    try await withCheckedThrowingContinuation { continuation in
        DispatchQueue.global(qos: .userInitiated).async {
            continuation.resume(with: Swift.Result(catching: work))
        }
    }
}
