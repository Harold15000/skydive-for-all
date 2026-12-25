import SwiftUI
import WidgetKit

/// What it does while another app is in front: on the locked screen, and in the island of the phones that have one. The small form of the
/// island never changes while it works: it is on the screen that the engine looks at, which waits until nothing moves.
@main
struct Activities: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: DoingAttributes.self) { context in
            HStack(spacing: 14) {
                Helmet(doing: context.doing).frame(width: 56, height: 56)
                Said(doing: context.doing)
                Spacer(minLength: 0)
                StopButton(doing: context.doing)
            }
            .padding(16)
            .activityBackgroundTint(.ink)
            .activitySystemActionForegroundColor(.white)
        } dynamicIsland: { context in
            DynamicIsland {
                DynamicIslandExpandedRegion(.leading) { Helmet(doing: context.doing).frame(width: 56, height: 56) }
                DynamicIslandExpandedRegion(.center) { Said(doing: context.doing) }
                DynamicIslandExpandedRegion(.trailing) { StopButton(doing: context.doing) }
            } compactLeading: {
                Helmet(doing: Doing())
            } compactTrailing: {
                EmptyView()
            } minimal: {
                Helmet(doing: Doing())
            }
            .keylineTint(.teal)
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

private struct Helmet: View {
    let doing: Doing

    var body: some View {
        Image(.pilot).resizable().scaledToFit()
            .overlay { Eyes(doing.face).fill(doing.tone.light) }
            .accessibilityHidden(true)
    }
}

private struct Said: View {
    let doing: Doing

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(doing.title).font(.headline)
            if let detail = doing.detail { Text(detail).font(.subheadline).foregroundStyle(.white.opacity(0.8)).lineLimit(4) }
        }
        .foregroundStyle(.white)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

private struct StopButton: View {
    let doing: Doing

    var body: some View {
        if doing.active {
            Button(intent: StopIntent()) { Image(systemName: "stop.fill").font(.title3).padding(6) }
                .buttonBorderShape(.circle)
                .tint(.teal)
                .accessibilityLabel("Stop")
        }
    }
}
