import SwiftUI

/// What there is when the app is opened: what it says, the drop, that is also the button to talk, and where to write to it.
struct Home: View {
    @Environment(Engine.self) private var engine
    @Environment(\.openURL) private var openURL
    @Environment(\.dynamicTypeSize) private var typeSize
    @State private var task = ""
    @State private var page: SettingsView.Page?
    @State private var canGoOn = false
    /// How much there is below the drop: what is being written can be some lines, and the type of the person very large.
    @State private var below = 0.0
    @FocusState private var isWriting: Bool

    var body: some View {
        GeometryReader { box in
            // The drop does not move from under the finger, whatever it says: where it is depends only on the room that the keyboard and the field leave.
            let isLarge = typeSize.isAccessibilitySize
            let size = min(box.size.width * 0.75, box.size.height * (isLarge ? 0.25 : 0.39), 300)
            let middle = min(box.size.height * (isLarge ? 0.7 : 0.555), box.size.height - below - size * 0.52)
            VStack(spacing: 0) {
                top
                words.frame(height: max(0, middle - size * 0.46 - Home.bar), alignment: .top)
                Spacer(minLength: 0)
                bottom.onGeometryChange(for: Double.self) { $0.size.height } action: { height in withAnimation(.smooth(duration: 0.2)) { below = height } }
            }
            .overlay {
                // With no room left for it, they are writing.
                TalkButton(size: size, isStill: isWriting).position(x: box.size.width / 2, y: middle).aside(middle - size * 0.5 < Home.bar)
            }
        }
        .background { Color.paper.ignoresSafeArea().onTapGesture { isWriting = false } }
        .sheet(item: $page) { SettingsView(page: $0) }
        .alert(engine.refused ?? "", isPresented: Binding { engine.refused != nil } set: { if !$0 { engine.refused = nil } }) {}
        .sensoryFeedback(.impact, trigger: engine.isHeld) { _, isHeld in isHeld }
        // With a finger on the drop everything stays where it was.
        .onChange(of: engine.doing.resumable, initial: true) { _, resumable in if !engine.isHeld { canGoOn = resumable } }
        .onChange(of: engine.isHeld) { _, isHeld in if !isHeld { canGoOn = engine.doing.resumable } }
    }

    // MARK: Above

    private static let bar = 50.0

    private var top: some View {
        HStack {
            // To turn it off it needs nothing.
            let isOn = engine.doing.handsFree
            Button { Task { await engine.listen(!isOn) } } label: {
                Label("Hands-free", systemImage: "waveform").font(.body.weight(isOn ? .semibold : .regular)).padding(.horizontal, 16).frame(height: 44)
            }
            .foregroundStyle(isOn ? Color.white : .ink)
            .floats(in: .capsule, color: isOn ? .sky : nil)
            .accessibilityAddTraits(isOn ? .isSelected : [])
            .disabled(!isOn && !engine.canListen)
            Spacer()
            Button("Settings", systemImage: "gearshape") { page = .all }
                .labelStyle(.iconOnly)
                .font(.title3)
                .frame(width: 44, height: 44)
                .contentShape(.circle)
                .foregroundStyle(Color.ink)
                .floats(in: .circle)
        }
        .buttonStyle(.plain)
        // They are controls, that say what they are by their picture too. Larger, there would be no room for what it says.
        .dynamicTypeSize(...DynamicTypeSize.accessibility1)
        .frame(height: Home.bar)
        .padding(.horizontal, 16)
        .aside(engine.isHeld)
    }

    /// It is pulled down, or touched outside of the field, to take the keyboard away.
    private var words: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                Said(doing: engine.doing)
                if !engine.isHeld { lacks }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 28)
            .padding(.vertical, 18)
            .contentShape(.rect)
            .onTapGesture { isWriting = false }
        }
        .scrollBounceBehavior(isWriting ? .always : .basedOnSize)
        .scrollDismissesKeyboard(.interactively)
    }

    /// What it needs to work and is not there.
    @ViewBuilder private var lacks: some View {
        if let trouble = engine.trouble {
            Notice(icon: "exclamationmark.triangle", text: trouble)
        } else if let why = engine.hand.why, !(engine.hand.ready && engine.doing.handsFree) {
            Notice(icon: engine.hand.ready ? "moon.zzz" : "cable.connector", text: why)
        }
        if let news = engine.news { Notice(icon: "info.circle", text: news) }
        if engine.settings?.key.is == Settings.Key.Kind.none { fix("Add the key", "key.fill") { page = .key } }
        // In the settings of iOS, on the page of the app.
        if engine.canListen, engine.isHeard == false { fix("Let it listen", "mic.slash.fill") { openURL(.systemSettings) } }
        if engine.canAct, !engine.isSeen { fix("Let it show what it does", "eye.slash.fill") { openURL(.systemSettings) } }
    }

    private func fix(_ what: LocalizedStringKey, _ icon: String, _ act: @escaping () -> Void) -> some View {
        Button(what, systemImage: icon, action: act).font(.body.weight(.medium)).buttonStyle(.bordered).buttonBorderShape(.capsule).controlSize(.large)
    }

    // MARK: Below

    private var bottom: some View {
        VStack(spacing: 10) {
            if canGoOn, !isWriting {
                Button { engine.resume() } label: {
                    Label("Go on", systemImage: "play.fill").font(.headline).frame(maxWidth: .infinity, minHeight: 52).background(Color.ink, in: .capsule)
                }
                .buttonStyle(.plain)
                .foregroundStyle(Color.paper)
                .opacity(engine.canAct ? 1 : 0.35)
                .disabled(!engine.canAct)
            }
            field
        }
        .aside(engine.isHeld)
        .overlay {
            if engine.isHeld { Text("Let go when you finish").foregroundStyle(.secondary).accessibilityHidden(true) }
        }
        .padding(.horizontal, 16)
        .padding(.bottom, isWriting ? 8 : 0)
    }

    private var field: some View {
        HStack(alignment: .bottom, spacing: 8) {
            TextField("Type a task…", text: $task, axis: .vertical)
                .lineLimit(1...5)
                .focused($isWriting)
                .submitLabel(.send)
                .onChange(of: task) { old, new in
                    // Return, which in a field of several lines would only write one.
                    guard new.count == old.count + 1, new.replacing("\n", with: "") == old.replacing("\n", with: "") else { return }
                    task = old
                    send()
                }
                .padding(.leading, 20)
                .padding(.vertical, 15)
            Group {
                // What is written waits for a task to end, but not for whoever only listens.
                if engine.doing.active, task.isEmpty || !isWriting && engine.doing.face != .listening {
                    round("Stop", "stop.fill", isThere: true) { engine.stop() }
                } else {
                    round("Send", "arrow.up", isThere: canSend, act: send)
                }
            }
            .padding(8)
        }
        .floats(in: .rect(cornerRadius: 26))
    }

    private func round(_ name: LocalizedStringKey, _ icon: String, isThere: Bool, act: @escaping () -> Void) -> some View {
        Button(name, systemImage: icon, action: act)
            .labelStyle(.iconOnly)
            .font(.system(size: icon == "stop.fill" ? 13 : 17, weight: .bold))
            .frame(width: 36, height: 36)
            .foregroundStyle(isThere ? AnyShapeStyle(.white) : AnyShapeStyle(.secondary))
            .background(isThere ? AnyShapeStyle(Color.sky) : AnyShapeStyle(.fill), in: .circle)
            .contentShape(.circle)
            .buttonStyle(.plain)
            .disabled(!isThere)
    }

    private var canSend: Bool { engine.canAct && !task.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    private func send() {
        guard canSend else { return }
        // The one below is what it is about: the keyboard goes away with the app.
        isWriting = false
        engine.send(task)
        task = ""
    }
}

/// What the engine says: how it is and, larger, what there is to read.
private struct Said: View {
    let doing: Doing
    @ScaledMetric(relativeTo: .largeTitle) private var alone = 44.0

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if doing.ready {
                title
                Text("Hold the drop and talk.").font(.title3).foregroundStyle(.secondary)
            } else if let words = doing.words {
                name
                Text(words).font(size(words)).textSelection(.enabled)
            } else if doing.face == .listening {
                name
            } else {
                title
            }
        }
        .accessibilityElement(children: .combine)
    }

    private var title: some View { Text(doing.title).font(.system(size: alone, weight: .bold)) }

    private var name: some View {
        HStack(spacing: 5) {
            if doing.tone == .success { Image(systemName: "checkmark").font(.subheadline.bold()) }
            Text(doing.title)
        }
        .font(.headline)
        .foregroundStyle(doing.isNews ? AnyShapeStyle(Color.sky) : AnyShapeStyle(.secondary))
    }

    /// What is short is said loud. An answer can be some lines long.
    private func size(_ words: AttributedString) -> Font {
        switch words.characters.count {
        case ...70: .largeTitle.bold()
        case ...150: .title2.bold()
        default: .title3
        }
    }
}

private extension Doing {
    /// What is said in the color of the drop. What does not go on is in gray.
    var isNews: Bool { tone == .accent || tone == .success || face == .listening }

    /// What there is to read. What the person has said, without its quotes: while they talk, its last word can still be another one.
    var words: AttributedString? {
        guard var said = detail else { return nil }
        guard let quoted else { return AttributedString(said) }
        said = quoted
        guard face == .listening, let gap = said.lastIndex(where: \.isWhitespace) else { return AttributedString(said) }
        var last = AttributedString(said[gap...])
        last.foregroundColor = .secondary
        return AttributedString(said[..<gap]) + last
    }
}

/// The drop, that listens while a finger is on it.
struct TalkButton: View {
    let size: Double
    let isStill: Bool
    @Environment(Engine.self) private var engine
    @GestureState private var isTouched = false
    @State private var isLifted = false

    var body: some View {
        MovingSign(face: isThere ? engine.doing.face : .resting, size: size, isStill: isStill)
            .contentShape(Drop())
            .gesture(touch, isEnabled: isThere)
            .onChange(of: isTouched) { _, isTouched in
                if isTouched {
                    isLifted = false
                    engine.press()
                } else {
                    // Nobody has taken the finger away: iOS has, for something of its own.
                    engine.release(isCancelled: !isLifted)
                }
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("Talk")
            .accessibilityValue(engine.isHeld ? Text("Listening") : Text(verbatim: ""))
            .accessibilityHint("Activate it, talk, and activate it again.")
            .accessibilityAddTraits(.isButton)
            .accessibilityAction { engine.isHeld ? engine.release(isCancelled: false) : engine.press() }
            .accessibilityAction(.escape) { engine.release(isCancelled: true) }
            .accessibilityActions { if engine.isHeld { Button("Cancel") { engine.release(isCancelled: true) } } }
            .disabled(!isThere)
    }

    /// What is being said is not lost because the hand does not answer for a moment.
    private var isThere: Bool { engine.canTalk || engine.isHeld }

    private var touch: some Gesture {
        DragGesture(minimumDistance: 0)
            .updating($isTouched) { _, isTouched, _ in isTouched = true }
            .onEnded { _ in isLifted = true }
    }
}

struct Notice: View {
    let icon: String
    let text: String

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Image(systemName: icon).foregroundStyle(.secondary).accessibilityHidden(true)
            Text(text).frame(maxWidth: .infinity, alignment: .leading)
        }
        .font(.subheadline)
        .padding(14)
        .background(Color.card, in: .rect(cornerRadius: 18))
    }
}

private extension View {
    /// Glass over the paper, where iOS has it. With a color, it is on.
    @ViewBuilder func floats(in shape: some InsettableShape, color: Color? = nil) -> some View {
        if #available(iOS 26, *) {
            glassEffect(.regular.tint(color).interactive(), in: shape)
        } else {
            background(color.map { AnyShapeStyle($0) } ?? AnyShapeStyle(.regularMaterial), in: shape)
                .overlay { shape.strokeBorder(Color.ink.opacity(0.07), lineWidth: 0.5) }
                .shadow(color: .black.opacity(0.08), radius: 12, y: 4)
        }
    }

    /// It goes out of the way without leaving its place.
    func aside(_ isIt: Bool) -> some View {
        opacity(isIt ? 0 : 1).disabled(isIt).accessibilityHidden(isIt).animation(.easeOut(duration: 0.2), value: isIt)
    }
}

extension URL {
    /// The page of this app in the settings of iOS.
    static var systemSettings: URL { URL(string: UIApplication.openSettingsURLString)! }
}
