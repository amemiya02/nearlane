import SwiftUI

@main
struct NearlaneApp: App {
    @UIApplicationDelegateAdaptor private var delegate: AppDelegate
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(delegate.model)
                .tint(.accentColor)
                .onOpenURL { delegate.model.open([$0]) }
        }
        .onChange(of: phase, initial: true) { _, phase in
            switch phase {
            case .active:
                delegate.lifecycle.appear()
                delegate.model.draft.add(Handoff.take())
            case .background: delegate.lifecycle.disappear()
            default: break
            }
        }
    }
}

final class AppDelegate: NSObject, UIApplicationDelegate {
    let model: AppModel
    let lifecycle: Lifecycle
    private var notifier: Notifier?

    override init() {
        let library = Library(deviceName: UIDevice.current.name)
        #if DEBUG
        model = Recording.model(or: library)
        #else
        model = AppModel(engine: library)
        #endif
        lifecycle = Lifecycle(model: model, library: library)
        super.init()
    }

    func application(_ application: UIApplication, didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        let notifier = Notifier(model: model) { _ in }
        self.notifier = notifier
        model.onChange = { [lifecycle] before, model in
            notifier.update(before: before)
            lifecycle.update()
            model.sendMovedFiles()
        }
        return true
    }
}
