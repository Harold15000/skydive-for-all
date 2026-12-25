import ActivityKit
import Foundation

/// The activity of iOS that says what it does while another app is in front, with a button to stop it.
@MainActor
final class Live {
    var isInFront = false
    private var activity: Activity<DoingAttributes>?
    private var shown = Doing()
    /// The last thing that was asked for the activity: they go one after the other.
    private var last: Task<Void, Never>?
    private var pulse: Timer?

    /// How long the end stays: in the island, to be read, and on the locked screen.
    private static let staysInTheIsland = Duration.seconds(6)
    private static let staysOnTheLock = 10.0 * 60
    /// If the app is not there any more nobody ends its activity, which says so by itself when it has heard nothing for this long. For iOS it is
    /// never less.
    private static let isTrueFor = 120.0

    /// Those of a time before, if iOS closed the app with one half way.
    func clean() {
        last = Task { await Live.endAll() }
    }

    /// The app is being closed, and in a moment there will be nobody to do it.
    nonisolated static func close() {
        let done = DispatchSemaphore(value: 0)
        Task.detached {
            await endAll()
            done.signal()
        }
        _ = done.wait(timeout: .now() + 2)
    }

    nonisolated private static func endAll() async {
        for one in Activity<DoingAttributes>.activities { await one.end(nil, dismissalPolicy: .immediate) }
    }

    /// Something is going to happen. iOS only lets it begin while the app is in front.
    func begin(_ doing: Doing) {
        guard activity == nil, isInFront, ActivityAuthorizationInfo().areActivitiesEnabled else { return }
        shown = Doing(title: doing.title, tone: .accent, face: .thinking, active: true)
        activity = try? Activity.request(attributes: DoingAttributes(), content: Live.content(shown))
        pulse = Timer.scheduledTimer(withTimeInterval: Live.isTrueFor / 3, repeats: true) { _ in
            MainActor.assumeIsolated { self.isStillThere() }
        }
    }

    private func isStillThere() {
        guard let activity else { return }
        let doing = shown
        then { await activity.update(Live.content(doing)) }
    }

    func show(_ doing: Doing) {
        guard let activity else { return }
        let doing = doing.short
        guard doing != shown else { return }
        // It has just been asked for, and what is told is still of before.
        if !shown.isWorking, !doing.active, !doing.handsFree { return end(with: doing) }
        let isOver = shown.isWorking && !doing.isWorking
        shown = doing
        guard isOver else { return then { await activity.update(Live.content(doing)) } }
        // Whoever is in another app learns how it ended.
        let alert = isInFront ? nil : Live.alert(doing)
        then { await activity.update(Live.content(doing), alertConfiguration: alert) }
        if !doing.handsFree { end(with: doing) }
    }

    /// It is no longer the one that is told of what happens, but it can still be read.
    private func end(with doing: Doing) {
        guard let activity else { return }
        self.activity = nil
        pulse?.invalidate()
        let isRead = !isInFront && doing.face != .idle
        then {
            if isRead { try? await Task.sleep(for: Live.staysInTheIsland) }
            await activity.end(ActivityContent(state: doing, staleDate: nil), dismissalPolicy: isRead ? .after(.now + Live.staysOnTheLock) : .immediate)
        }
    }

    private func then(_ work: @escaping () async -> Void) {
        let before = last
        last = Task {
            await before?.value
            await work()
        }
    }

    private static func content(_ doing: Doing) -> ActivityContent<Doing> {
        ActivityContent(state: doing, staleDate: .now + isTrueFor)
    }

    private static func alert(_ doing: Doing) -> AlertConfiguration {
        AlertConfiguration(title: "\(doing.title)", body: "\(doing.detail ?? "")", sound: .default)
    }
}
