import Foundation

/// The background service `nearlaned`, which keeps receiving while the window is closed.
final class Service: Engine {
    private let process = ServiceProcess()

    func prepare() async throws {
        try await process.ensureRunning()
    }

    func exchange(_ request: Data) async throws -> Data {
        try await blocking { try ServiceSocket.exchange(request) }
    }

    func retry() async {
        await process.forgetFailures()
    }

    /// Ends the service if this app started it.
    func stop() {
        process.stop()
    }
}

/// Speaks with the service: one line of JSON there, one back.
private enum ServiceSocket {
    /// The same place as in crates/nearlane-ipc/src/endpoint.rs.
    static let path = ProcessInfo.processInfo.environment["NEARLANE_IPC_SOCK"]
        ?? URL.cachesDirectory.appending(path: "app.nearlane/d.sock").path(percentEncoded: false)

    static func exchange(_ request: Data) throws -> Data {
        let socket = try open()
        defer { close(socket) }
        var line = request
        line.append(UInt8(ascii: "\n"))
        try line.withUnsafeBytes { bytes in
            var sent = 0
            while sent < bytes.count {
                let count = write(socket, bytes.baseAddress! + sent, bytes.count - sent)
                if count > 0 { sent += count } else if errno != EINTR { throw notRunning() }
            }
        }
        var reply = Data()
        var buffer = [UInt8](repeating: 0, count: 64 * 1024)
        while reply.last != UInt8(ascii: "\n") {
            let count = read(socket, &buffer, buffer.count)
            if count > 0 {
                reply.append(contentsOf: buffer[..<count])
            } else if count == 0 {
                // Versions up to 0.1.4 spoke another language and hang up.
                throw EngineError(code: "version_mismatch", detail: "the service hung up")
            } else if errno != EINTR {
                throw notRunning()
            }
        }
        return reply
    }

    /// The process that listens, if any.
    static func owner() -> pid_t? {
        guard let socket = try? open() else { return nil }
        defer { close(socket) }
        var pid: pid_t = 0
        var size = socklen_t(MemoryLayout<pid_t>.size)
        return getsockopt(socket, SOL_LOCAL, LOCAL_PEERPID, &pid, &size) == 0 && pid > 0 ? pid : nil
    }

    private static func open() throws -> Int32 {
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let fits = withUnsafeMutableBytes(of: &address.sun_path) { space in
            path.utf8.count < space.count && { space.copyBytes(from: path.utf8); return true }()
        }
        let socket = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fits, socket >= 0 else { throw notRunning() }
        var on: Int32 = 1
        setsockopt(socket, SOL_SOCKET, SO_NOSIGPIPE, &on, socklen_t(MemoryLayout<Int32>.size))
        let result = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                connect(socket, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard result == 0 else {
            let error = notRunning()
            close(socket)
            throw error
        }
        return socket
    }

    private static func notRunning() -> EngineError {
        EngineError(code: "not_running", detail: String(cString: strerror(errno)))
    }
}

/// Starts the service that comes with the app, and replaces one from another version.
private actor ServiceProcess {
    private let started = Started()
    /// Set until the end of the service has been noticed.
    private var startedAt: ContinuousClock.Instant?
    /// How often in a row it ended soon after its start.
    private var failures = 0

    func ensureRunning() async throws {
        struct Running: Decodable { let version: String }
        do {
            let reply = try await blocking { try ServiceSocket.exchange(Self.question) }
            struct Reply: Decodable { let ok: Running }
            if try JSONDecoder().decode(Reply.self, from: reply).ok.version == Self.version { return }
        } catch let error as EngineError where error.code == "not_running" {
            return try await start()
        } catch is EngineError {
        } catch is DecodingError {}
        // It speaks another language or belongs to another version.
        if let pid = ServiceSocket.owner() {
            kill(pid, SIGTERM)
            try await waitUntil { ServiceSocket.owner() == nil }
        }
        try await start()
    }

    func forgetFailures() {
        failures = 0
    }

    nonisolated func stop() {
        started.stop()
    }

    private static let question = Data(#"{"method":"snapshot"}"#.utf8)
    /// Where the service writes its errors. Not a pipe, because it can outlive the app.
    private static let log = URL.temporaryDirectory.appending(path: "nearlaned.log")
    private static let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? ""

    private func start() async throws {
        // It takes long when the system checks a new version first. A second one would only be in its way.
        if let process = started.process, process.isRunning { return try await waitUntilReady(process) }
        if let startedAt {
            failures = startedAt.duration(to: .now) < .seconds(30) ? failures + 1 : 0
            self.startedAt = nil
        }
        guard failures < 3 else { throw Self.reason() }
        let service = Bundle.main.bundleURL.appending(path: "Contents/MacOS/nearlaned")
        let process = Process()
        process.executableURL = service
        process.arguments = ["--device-name", Host.current().localizedName ?? ProcessInfo.processInfo.hostName]
        process.environment = ProcessInfo.processInfo.environment.merging(["RUST_LOG": "error"]) { $1 }
        process.standardOutput = FileHandle.nullDevice
        FileManager.default.createFile(atPath: Self.log.path(percentEncoded: false), contents: nil)
        process.standardError = (try? FileHandle(forWritingTo: Self.log)) ?? .nullDevice
        do {
            try process.run()
        } catch {
            throw EngineError(code: "not_running", detail: error.localizedDescription)
        }
        started.process = process
        startedAt = .now
        try await waitUntilReady(process)
    }

    private func waitUntilReady(_ process: Process) async throws {
        try await waitUntil { ServiceSocket.owner() != nil || !process.isRunning }
        do {
            // It listens before it reads its data, and ends if it cannot.
            _ = try await blocking { try ServiceSocket.exchange(Self.question) }
        } catch {
            try await waitUntil { !process.isRunning }
            throw Self.reason()
        }
    }

    /// The last words of the service, such as “Error: NewerData: state has version 3, …”.
    private static func reason() -> EngineError {
        let text = (try? String(contentsOf: log, encoding: .utf8)) ?? ""
        let start = text.range(of: "(?m)^Error: ", options: .regularExpression)?.upperBound
        let words = (start.map { text[$0...] } ?? text.suffix(300)).trimmingCharacters(in: .whitespacesAndNewlines)
        let code = words.hasPrefix("NewerData:") ? "newer_data" : words.hasPrefix("AlreadyRunning:") ? "already_running" : "not_running"
        return EngineError(code: code, detail: words.isEmpty ? "the service ended without a reason" : words)
    }

    private func waitUntil(_ condition: () -> Bool) async throws {
        for _ in 0..<100 {
            if condition() { return }
            try await Task.sleep(for: .milliseconds(50))
        }
        throw EngineError(code: "not_running", detail: "the service takes too long")
    }

    /// Reachable while the app quits, when nothing can wait for an actor.
    private final class Started: @unchecked Sendable {
        private let lock = NSLock()
        private var current: Process?

        var process: Process? {
            get { lock.withLock { current } }
            set { lock.withLock { current = newValue } }
        }

        func stop() {
            guard let process, process.isRunning else { return }
            process.terminate()
            // Usually it ends at once. If it has files to move to their place, it goes on without the app.
            for _ in 0..<30 where process.isRunning { usleep(100_000) }
        }
    }
}
