import BackgroundTasks
import UIKit

/// Runs the engine while the app is on screen, and longer if a transfer needs it. The system cuts
/// all connections of a suspended app, so the engine stops before that.
@MainActor
final class Lifecycle {
    private let model: AppModel
    private let library: Library
    private var following: Task<Void, Never>?
    private var stopping: Task<Void, Never>?
    private var isOnScreen = false
    /// The few seconds that every app gets after it leaves the screen.
    private var assertion: UIBackgroundTaskIdentifier?
    /// What the system shows while transfers go on behind other apps.
    private var continued: BGContinuedProcessingTask?
    private var isContinuing = false

    /// Declared in Info.plist, with a wildcard at the end.
    private static let taskPrefix = "app.nearlane.ios.transfer."

    init(model: AppModel, library: Library) {
        self.model = model
        self.library = library
    }

    func appear() {
        isOnScreen = true
        endAssertion()
        guard following == nil else { return }
        // Captured now: the next stop waits for this task, so this one must not wait for that.
        following = Task { [stopping] in
            await stopping?.value
            await model.follow()
        }
    }

    func disappear() {
        isOnScreen = false
        guard following != nil, assertion == nil else { return }
        assertion = UIApplication.shared.beginBackgroundTask { [weak self] in self?.runOutOfTime() }
        if model.runningCount == 0 { stop() }
    }

    /// Called with every change.
    func update() {
        let running = model.transfers.filter(\.isRunning)
        if !running.isEmpty {
            // Not for each attempt to reach a device that may be away for days.
            let isUseful = { [model] (transfer: Transfer) in transfer.status != .connecting || model.device(transfer.peerId)?.online == true }
            if isOnScreen, !isContinuing, let transfer = running.first(where: isUseful) {
                continueInBackground(transfer)
            }
            report(running)
        } else if isOnScreen {
            continued?.setTaskCompleted(success: true)
            continued = nil
            isContinuing = false
        } else {
            stop()
        }
    }

    /// Stops the engine, and only then gives up what keeps the app awake.
    private func stop(success: Bool = true) {
        guard let following else { return }
        following.cancel()
        let (assertion, continued) = (assertion, continued)
        (self.following, self.continued, isContinuing) = (nil, nil, false)
        stopping = Task {
            await library.stop()
            // It may have been about to start the engine.
            await following.value
            await library.stop()
            continued?.setTaskCompleted(success: success)
            // The user may have been back since, and left again.
            if self.assertion == assertion { endAssertion() }
        }
    }

    /// The system ends apps that do not let go now. What the engine cannot finish waits for its next start.
    private func runOutOfTime() {
        if following == nil || continued != nil { endAssertion() } else { stop() }
    }

    private func endAssertion() {
        if let assertion { UIApplication.shared.endBackgroundTask(assertion) }
        assertion = nil
    }

    /// Only possible while the app is on screen, so this asks as soon as a transfer starts.
    private func continueInBackground(_ transfer: Transfer) {
        isContinuing = true
        // The same transfer can run more than once, but the system kills apps that register a name again.
        let id = Self.taskPrefix + UUID().uuidString
        BGTaskScheduler.shared.register(forTaskWithIdentifier: id, using: .main) { [weak self] task in
            MainActor.assumeIsolated { self?.begin(task as! BGContinuedProcessingTask) }
        }
        let request = BGContinuedProcessingTaskRequest(identifier: id, title: transfer.peer, subtitle: transfer.statusWords)
        request.strategy = .fail
        // Without it, transfers still have the few seconds that every app gets, and resume later.
        try? BGTaskScheduler.shared.submit(request)
    }

    private func begin(_ task: BGContinuedProcessingTask) {
        guard following != nil, continued == nil, model.runningCount > 0 else { return task.setTaskCompleted(success: true) }
        continued = task
        task.progress.totalUnitCount = 1000
        task.expirationHandler = { [weak self] in
            Task { @MainActor in self?.expire() }
        }
        report(model.transfers.filter(\.isRunning))
    }

    private func expire() {
        guard isOnScreen else { return stop(success: false) }
        continued?.setTaskCompleted(success: false)
        continued = nil
    }

    private func report(_ running: [Transfer]) {
        guard let continued, let first = running.first else { return }
        let total = running.reduce(0) { $0 + $1.bytesTotal }
        let done = running.reduce(0) { $0 + $1.bytesDone }
        continued.progress.completedUnitCount = total > 0 ? done * 1000 / total : 0
        continued.updateTitle(running.count == 1 ? first.peer : Words.appName, subtitle: first.progressWords)
    }
}
