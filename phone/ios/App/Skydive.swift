import AVFAudio
import SwiftUI

@main
struct Skydive: App {
    @UIApplicationDelegateAdaptor private var delegate: Delegate

    var body: some Scene {
        WindowGroup { Home().environment(Engine.shared) }
    }
}

final class Delegate: NSObject, UIApplicationDelegate {
    /// It also starts without anybody seeing it, when iOS opens it for a button.
    func application(_ app: UIApplication, didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]?) -> Bool {
        let engine = Engine.shared
        engine.start()
        StopIntent.stop = { engine.stop() }
        // Not when it becomes active: it also does when a notice of the system that was over it goes away, and to open it stops the task.
        when(UIScene.willEnterForegroundNotification) { _ in engine.front(true) }
        when(UIScene.didEnterBackgroundNotification) { _ in engine.front(false) }
        // Whoever is on a call does not talk to it. Afterwards they turn it on again.
        when(AVAudioSession.interruptionNotification) { notice in
            guard notice.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt == AVAudioSession.InterruptionType.began.rawValue else { return }
            engine.release(isCancelled: true)
            if engine.doing.handsFree { Task { await engine.listen(false) } }
        }
        return true
    }

    /// The person closes it from the list of open apps, or iOS does.
    func applicationWillTerminate(_ app: UIApplication) { Live.close() }

    private func when(_ name: Notification.Name, _ act: @escaping @MainActor (Notification) -> Void) {
        NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { notice in MainActor.assumeIsolated { act(notice) } }
    }
}
