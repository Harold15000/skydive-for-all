import SwiftUI

/// The drop of the app, whose light says what the engine does: at rest it breathes, the voice fills it, and the light goes round it while it thinks.
struct MovingSign: View {
    let face: Face
    let size: Double
    /// The person is looking at something else.
    let isStill: Bool
    @Environment(\.accessibilityReduceMotion) private var isReduced
    private var isCalm: Bool { isReduced || isStill }
    @State private var motion = Motion()
    /// Nothing else is going to change until the engine does something else.
    @State private var isSettled = false

    var body: some View {
        TimelineView(.animation(minimumInterval: 1 / 30, paused: isCalm || isSettled)) { time in
            let now = time.date.timeIntervalSinceReferenceDate
            Sign(pose: isCalm ? Pose(face) : motion.pose(face, at: now), size: size, time: isCalm ? 0 : now)
        }
        .task(id: face) {
            isSettled = false
            guard !face.isMoving else { return }
            try? await Task.sleep(for: .seconds(Motion.takes + 0.2))
            isSettled = !Task.isCancelled
        }
    }
}

private extension Face {
    var isMoving: Bool { self != .happy && self != .worried && self != .resting }
}

/// What has been seen of the drop until now, for what comes next to come from there.
@MainActor
private final class Motion {
    /// How long one state takes to give way to another, in seconds.
    static let takes = 0.5
    private var face = Face.idle
    private var since = 0.0
    private var before = Pose.rest
    private var last = Pose.rest
    private var level = 0.0
    private var at = 0.0

    func pose(_ now: Face, at time: Double) -> Pose {
        if now != face { (face, since, before) = (now, time, last) }
        // It goes up with the voice at once, and comes down slowly.
        level = max(face == .listening ? skydive_level() : 0, level * exp((at - time) / 0.25))
        at = time
        let pose = Pose(face, at: time - since, level: level)
        let part = (time - since) / Motion.takes
        last = part < 1 ? before.towards(pose, max(0, part)) : pose
        return last
    }
}
