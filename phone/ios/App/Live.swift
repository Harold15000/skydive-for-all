import ActivityKit
import Foundation

/// The activity of iOS that says what it does while another app is in front, with a button to stop it. There is one for as long as the engine says
/// that it is not over.
@MainActor
final class Live {
    /// What the engine said last.
    private var doing = Doing()
    private var isInFront = false
    /// The person has just asked for something from another app.
    private var isCalled = false
    /// And nothing has come of it yet.
    private var isAwaited = false
    /// What there was when they asked.
    private var before = Doing()
    /// What there is to see of it until the engine has said something of it.
    private var first: Doing?
    private var activity: Activity<DoingAttributes>?
    /// The one before, that stays on the locked screen for whoever has not seen how it ended.
    private var over: Activity<DoingAttributes>?
    /// What is asked of iOS goes in its order.
    private var last: Task<Void, Never>?
    /// While it is not over, to say that the app is still there. Afterwards, to take away what has been read.
    private var timer: Timer?

    /// How long the end stays, in seconds: in the island, to be read, and on the locked screen.
    private static let staysInTheIsland = 6.0
    private static let staysOnTheLock = 10.0 * 60
    /// If the app is not there any more nobody ends its activity, which says so by itself when it has heard nothing for this long. For iOS it is
    /// never less.
    private static let isTrueFor = 120.0

    /// Whether the person lets there be one.
    static var isAllowed: Bool { ActivityAuthorizationInfo().areActivitiesEnabled }

    /// Those of a time before, if iOS closed the app with one half way.
    func clean() {
        let old = Activity<DoingAttributes>.activities
        then { for one in old { await one.end(nil, dismissalPolicy: .immediate) } }
    }

    /// The app is being closed, and in a moment there will be nobody to do it.
    nonisolated static func close() {
        let done = DispatchSemaphore(value: 0)
        Task.detached {
            for one in Activity<DoingAttributes>.activities { await one.end(nil, dismissalPolicy: .immediate) }
            done.signal()
        }
        _ = done.wait(timeout: .now() + 2)
    }

    /// The person has the app in front, or has left it.
    func front(_ isIt: Bool) {
        isInFront = isIt
        guard isIt else { return }
        // They see it in the app.
        isAwaited = false
        forget()
        show()
    }

    /// The one of before is not news any more. Without this, there would be one more for each task.
    private func forget() {
        if let over { then { await over.end(nil, dismissalPolicy: .immediate) } }
        over = nil
    }

    /// With a button of the phone or with Siri. Then iOS lets it begin from outside of the app, and there has to be one for it to listen there.
    func call(_ first: Doing) {
        (self.first, isCalled, isAwaited, before) = (first, true, true, doing)
        forget()
        show()
    }

    /// They have asked, or it could not be, and then nothing is to come of it.
    func hang(isAwaited isIt: Bool) {
        (first, isCalled, isAwaited) = (nil, false, isAwaited && isIt)
        show()
    }

    /// They have stopped it before it began: nothing of it stays, and what there was before is not news again.
    func drop() {
        (first, isCalled, isAwaited) = (nil, false, false)
        if doing.open { show() } else { end(.immediate) }
    }

    func follow(_ now: Doing) {
        let now = now.short
        guard now != doing else { return }
        // Whoever is in another app learns how it ended or, if they have asked for it from there, that it did not even begin: nothing was heard.
        let hasNotBegun = isAwaited && !now.active && !now.ready
        let isOver = now.ends != doing.ends || hasNotBegun
        doing = now
        // How to begin is not what whoever has begun has to see.
        if !now.ready { first = nil }
        // Nor is what it had answered before they talked, which is there again, what has come of it.
        if hasNotBegun, now == before { first = .unheard }
        if !now.active { isAwaited = false }
        show(isOver && !isInFront ? Live.alert(first ?? now) : nil)
    }

    private func show(_ alert: AlertConfiguration? = nil) {
        if doing.open || isCalled {
            if isThere { tell(alert) } else { begin() }
            wait(Live.isTrueFor / 3, andAgain: true) { self.show() }
        } else if isInFront || doing.ready {
            end(.immediate)
        } else if activity != nil {
            tell(alert)
            wait(Live.staysInTheIsland, andAgain: false) { self.end(.after(.now + Live.staysOnTheLock)) }
        }
    }

    /// The person can take it away, and iOS does after some hours.
    var isThere: Bool { activity?.activityState == .active || activity?.activityState == .stale }

    /// iOS only lets it begin while the app is in front, or when something is asked of it from outside.
    private func begin() {
        guard isInFront || isCalled, Live.isAllowed else { return }
        activity = try? Activity.request(attributes: DoingAttributes(), content: content)
    }

    private func tell(_ alert: AlertConfiguration? = nil) {
        guard let activity else { return }
        let content = content
        then { await activity.update(content, alertConfiguration: alert) }
    }

    private func end(_ policy: ActivityUIDismissalPolicy) {
        timer?.invalidate()
        guard let activity else { return }
        (self.activity, over) = (nil, activity)
        let content = content
        then { await activity.end(content, dismissalPolicy: policy) }
    }

    private var content: ActivityContent<Doing> {
        var shown = first ?? doing
        // What it had answered before is not what it hears. What it had asked is still to be answered.
        let isOld = isAwaited && shown.detail == before.detail && !before.isQuestion
        // Out of the app nobody holds a button that ends it when it is let go.
        if !isInFront, shown.face == .listening, !shown.handsFree, shown.detail == nil || isOld {
            shown.detail = String(localized: "Talk: it does it when you stop.")
        }
        return ActivityContent(state: shown, staleDate: shown.open || isCalled ? .now + Live.isTrueFor : nil)
    }

    private func then(_ work: @escaping () async -> Void) {
        let before = last
        last = Task {
            await before?.value
            await work()
        }
    }

    /// In the place of what was waited for until now.
    private func wait(_ seconds: Double, andAgain: Bool, _ act: @escaping @MainActor () -> Void) {
        timer?.invalidate()
        timer = Timer.scheduledTimer(withTimeInterval: seconds, repeats: andAgain) { _ in MainActor.assumeIsolated { act() } }
    }

    /// It is also seen on the locked screen, and on a watch.
    private static func alert(_ doing: Doing) -> AlertConfiguration {
        AlertConfiguration(title: "\(doing.inSight)", body: "\(doing.inSightToo ?? "")", sound: .default)
    }
}

private extension Doing {
    /// As the engine says it when there is nothing else to see.
    static var unheard: Doing { Doing(title: String(localized: "Ready"), detail: String(localized: "No words heard. Try again.")) }
}
