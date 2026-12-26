import SwiftUI
import WidgetKit

/// What it does while another app is in front: on the locked screen, and in the island of the phones that have one.
@main
struct Activities: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: DoingAttributes.self) { context in
            // It is there with the phone locked and without it, and nothing here says which: `privacySensitive` hides something only if the person has
            // asked for it in the settings of iOS. What they said and what it answers is in the island and in the app.
            HStack(spacing: 14) {
                Sign(pose: Pose(context.doing.face), size: 57)
                Text(context.doing.inSight).font(.headline).lineLimit(4).frame(maxWidth: .infinity, alignment: .leading)
                StopButton(doing: context.doing)
            }
            .padding(16)
            .activityBackgroundTint(Color.card)
            .activitySystemActionForegroundColor(Color.ink)
        } dynamicIsland: { context in
            DynamicIsland {
                DynamicIslandExpandedRegion(.leading) { Sign(pose: Pose(context.doing.face), size: 57) }
                DynamicIslandExpandedRegion(.center) { Said(doing: context.doing).padding(.horizontal, 6) }
                DynamicIslandExpandedRegion(.trailing) { StopButton(doing: context.doing).frame(minHeight: 57) }
            } compactLeading: {
                Still()
            } compactTrailing: {
                Listens(doing: context.doing)
            } minimal: {
                Still()
            }
            .keylineTint(Color.sky)
        }
    }
}

private extension ActivityViewContext<DoingAttributes> {
    /// What the app said last, while it is there to say something else.
    var doing: Doing {
        guard isStale else { return state }
        return Doing(title: String(localized: "Skydive was closed"), detail: String(localized: "It stopped half way."), face: .resting)
    }
}

/// The small form of the island never changes while it works, and iOS does not fade it into itself each time that there is something to tell: it is on
/// the screen that the engine looks at, and each picture that is different takes work. To iOS a drawing is another one each time, so this is a picture of
/// it: `Sign(pose: .rest, size: 92 / 3)`, with its room.
private struct Still: View {
    var body: some View {
        Image(.drop).padding(-23 / 3).contentTransition(.identity).accessibilityHidden(true)
    }
}

/// Whoever talks to it from another app sees whether it hears them. It moves no more than the drop.
private struct Listens: View {
    let doing: Doing

    var body: some View {
        if doing.face == .listening {
            Image(systemName: "waveform").foregroundStyle(Color.sky).contentTransition(.identity).accessibilityLabel(doing.title)
        }
    }
}

/// Only for the island, which is not there while the phone is locked.
private struct Said: View {
    let doing: Doing

    var body: some View {
        VStack(alignment: .leading, spacing: 1) {
            Text(doing.title).font(.headline)
            if let detail = doing.detail { Text(detail).font(.subheadline).foregroundStyle(.secondary).lineLimit(4) }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

private struct StopButton: View {
    let doing: Doing

    var body: some View {
        if doing.active || doing.handsFree {
            Button(intent: StopIntent()) {
                RoundedRectangle(cornerRadius: 2.5).frame(width: 14, height: 14).frame(width: 44, height: 44).background(.fill.secondary, in: .circle)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Stop")
        }
    }
}
