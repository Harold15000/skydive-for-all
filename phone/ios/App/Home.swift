import SwiftUI

/// What there is when the app is opened: the pilot, what it is doing, and how to talk to it or write to it.
struct Home: View {
    @Environment(Engine.self) private var engine
    @Environment(\.openURL) private var openURL
    @Environment(\.dynamicTypeSize) private var typeSize
    @State private var task = ""
    @State private var isInSettings = false
    @FocusState private var isWriting: Bool

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                ScrollView {
                    VStack(spacing: 16) {
                        Pilot(face: engine.doing.face, tone: engine.doing.tone)
                            .frame(maxWidth: isWriting || typeSize.isAccessibilitySize ? 120 : 250)
                            .animation(.snappy, value: isWriting)
                        said
                        lacks
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.horizontal, 24)
                    .padding(.bottom, 16)
                }
                // Under the keyboard is the button to talk. It goes away when this is pulled down, and with a touch outside of the field.
                .scrollBounceBehavior(isWriting ? .always : .basedOnSize)
                .scrollDismissesKeyboard(.interactively)
                .onTapGesture { isWriting = false }
                controls
            }
            .background { Sky() }
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    Button("Settings", systemImage: "gearshape") { isInSettings = true }
                }
            }
        }
        .sheet(isPresented: $isInSettings) { SettingsView() }
        .alert(engine.refused ?? "", isPresented: Binding { engine.refused != nil } set: { if !$0 { engine.refused = nil } }) {}
        .sensoryFeedback(.impact, trigger: engine.isHeld) { _, isHeld in isHeld }
    }

    /// What the capsule of a computer says.
    private var said: some View {
        VStack(spacing: 6) {
            Text(engine.doing.title).font(.title2.bold())
            if let detail = engine.doing.detail {
                Text(detail).font(.body).foregroundStyle(.secondary).textSelection(.enabled)
            }
        }
        .multilineTextAlignment(.center)
        .accessibilityElement(children: .combine)
    }

    /// What it needs to work and is not there.
    @ViewBuilder private var lacks: some View {
        if let trouble = engine.trouble {
            Notice(icon: "exclamationmark.triangle.fill", text: trouble)
        } else if let why = engine.hand.why {
            Notice(icon: "cable.connector", text: why)
        } else if engine.hand.ready, !engine.hand.awake {
            Notice(icon: "moon.zzz.fill", text: String(localized: "iOS does not let it go on when you leave the app: keep it in front."))
        }
        if engine.settings?.key.is == Settings.Key.Kind.none {
            Button("Add the key", systemImage: "key.fill") { isInSettings = true }.buttonStyle(.borderedProminent)
        }
        if engine.canListen, engine.isHeard == false { permit("Let it listen", "mic.slash.fill") }
        if engine.canAct, !engine.isSeen { permit("Let it show what it does", "eye.slash.fill") }
    }

    /// In the settings of iOS, on the page of the app.
    private func permit(_ what: LocalizedStringKey, _ icon: String) -> some View {
        Button(what, systemImage: icon) { openURL(URL(string: UIApplication.openSettingsURLString)!) }.buttonStyle(.bordered)
    }

    private var controls: some View {
        VStack(spacing: 16) {
            if !isWriting {
                HStack(alignment: .top) {
                    // To turn it off it needs nothing.
                    let isOn = engine.doing.handsFree
                    side("Hands-free", isOn ? "waveform.circle.fill" : "waveform.circle", isThere: isOn || engine.canListen) {
                        Task { await engine.listen(!isOn) }
                    }
                    .accessibilityAddTraits(isOn ? .isSelected : [])
                    TalkButton()
                    if engine.doing.resumable {
                        side("Go on", "play.circle", isThere: engine.canAct) { engine.resume() }
                    } else {
                        side("Stop", "stop.circle", isThere: engine.doing.active) { engine.stop() }
                    }
                }
                .multilineTextAlignment(.center)
                // The words under a button, which already says what it is by its picture. Larger, there would be no room for what the pilot says.
                .dynamicTypeSize(...DynamicTypeSize.accessibility1)
            }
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
                    .padding(.vertical, 8)
                Button("Send", systemImage: "arrow.up.circle.fill", action: send)
                    .labelStyle(.iconOnly)
                    .font(.title)
                    .disabled(!canSend)
            }
            .padding(.leading, 16)
            .padding([.vertical, .trailing], 4)
            .background(.regularMaterial, in: .rect(cornerRadius: 24))
        }
        .padding(.horizontal, 16)
        .padding(.bottom, 8)
    }

    private func side(_ name: LocalizedStringKey, _ icon: String, isThere: Bool, _ act: @escaping () -> Void) -> some View {
        Button(action: act) {
            VStack(spacing: 4) {
                Image(systemName: icon).font(.system(size: 40, weight: .light)).contentTransition(.symbolEffect(.replace))
                Text(name).font(.footnote)
            }
            .frame(maxWidth: .infinity)
        }
        .disabled(!isThere)
        .padding(.top, 20)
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

/// It listens while a finger is on it.
struct TalkButton: View {
    @Environment(Engine.self) private var engine
    @GestureState private var isTouched = false
    @State private var isLifted = false

    var body: some View {
        VStack(spacing: 8) {
            Image(systemName: "mic.fill")
                .font(.system(size: 36))
                .foregroundStyle(Color.ink)
                .frame(width: 96, height: 96)
                .background(engine.isHeld ? Tone.warning.light : .teal, in: .circle)
                .scaleEffect(engine.isHeld ? 1.12 : 1)
                .animation(.snappy(duration: 0.15), value: engine.isHeld)
                .opacity(isThere ? 1 : 0.35)
                .contentShape(.circle)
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
            Text("Hold and talk").font(.footnote).foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Talk")
        .accessibilityValue(engine.isHeld ? Text("Listening") : Text(verbatim: ""))
        .accessibilityHint("Activate it, talk, and activate it again.")
        .accessibilityAddTraits(.isButton)
        .accessibilityAction { engine.isHeld ? engine.release(isCancelled: false) : engine.press() }
        .disabled(!isThere)
        // Another finger has gone to write, and this one is on nothing.
        .onDisappear { engine.release(isCancelled: true) }
    }

    /// What is being said is not lost because the hand does not answer for a moment.
    private var isThere: Bool { engine.canListen || engine.isHeld }

    private var touch: some Gesture {
        DragGesture(minimumDistance: 0)
            .updating($isTouched) { _, isTouched, _ in isTouched = true }
            .onEnded { _ in isLifted = true }
    }
}

/// The pilot of the project, whose eyes say what the engine does.
struct Pilot: View {
    let face: Face
    let tone: Tone
    @Environment(\.accessibilityReduceMotion) private var isStill
    @State private var since = Date.now

    var body: some View {
        Image(.pilot).resizable().scaledToFit()
            .overlay {
                GeometryReader { box in
                    let side = box.size.width
                    TimelineView(.animation(minimumInterval: 1 / 24, paused: isStill || !face.isMoving)) { time in
                        eyes(at: time.date).fill(tone.light).frame(width: side * 0.94, height: side * 0.94).position(x: side * 0.499, y: side * 0.712)
                    }
                }
            }
            .onChange(of: face) { since = .now }
            .accessibilityHidden(true)
    }

    private func eyes(at now: Date) -> Eyes {
        isStill ? Eyes(face) : Eyes(face, at: now.timeIntervalSince(since) * 1000, level: face == .listening ? skydive_level() : 0)
    }
}

private extension Face {
    var isMoving: Bool { self == .listening || self == .thinking || self == .working }
}

struct Notice: View {
    let icon: String
    let text: String

    var body: some View {
        Label(text, systemImage: icon)
            .font(.subheadline)
            .padding(12)
            .background(.regularMaterial, in: .rect(cornerRadius: 14))
    }
}

struct Sky: View {
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let colors = scheme == .dark ? [Color(hex: 0x0D1729), Color(hex: 0x213453)] : [Color(hex: 0xA8D6FA), Color(hex: 0xE9F9FB)]
        LinearGradient(colors: colors, startPoint: .top, endPoint: .bottom).ignoresSafeArea()
    }
}
