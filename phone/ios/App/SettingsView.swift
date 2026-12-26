import SwiftUI

struct SettingsView: View {
    /// What it opens with.
    enum Page: Identifiable {
        case all, key, agent
        var id: Self { self }
    }

    @Environment(Engine.self) private var engine
    @Environment(\.dismiss) private var dismiss
    private let page: Page
    /// What is open over the list of them.
    @State private var path: [Page]
    /// What there is to say of the last change.
    @State private var said = ""
    /// The key or the agent is being tried, or a limit is being written. It is not in place yet, and whoever left now would think that it is.
    @State private var isTrying = false
    @FocusState private var isLimiting: Bool

    init(page: Page) {
        self.page = page
        _path = State(initialValue: page == .all ? [] : [page])
    }

    var body: some View {
        NavigationStack(path: $path) {
            Form {
                if let settings = engine.settings {
                    SpendingSection(spending: settings.spending, isWriting: $isLimiting, change: change)
                    Section {
                        NavigationLink(value: Page.key) { LabeledContent("OpenAI API key", value: settings.key.is.name) }
                    }
                    voice(settings.voice)
                    Section {
                        Toggle("Learn from what you do", isOn: value(settings.memory.on, "memory")).tint(.accentColor)
                        NavigationLink("What it already knows how to do") { LearnedView(mark: settings.memory.mark, change: change) }
                    } header: {
                        Text("Memory")
                    } footer: {
                        // Also while it is on: whoever turns it off loses something, and has to know it before.
                        Text("Turned off, it keeps nothing new and uses neither the recipes nor the advice it gave itself. What you had asked is deleted.")
                    }
                    Section {
                        NavigationLink {
                            StepsView(general: settings.general, change: change)
                        } label: {
                            LabeledContent("Steps per task", value: settings.general.name)
                        }
                        if let apps = settings.blockedApps {
                            NavigationLink {
                                NamesView(
                                    title: "Apps it stays out of",
                                    about: "It already stays out of banks, wallets and password managers: it does not open them, look at them or touch them. Add here those that are missing, by the whole name under their icon.",
                                    name: "blocked_apps", list: { $0.blockedApps ?? [] }, change: change)
                            } label: {
                                LabeledContent("Apps it stays out of", value: apps.count.formatted())
                            }
                        }
                        NavigationLink(value: Page.agent) {
                            let isThere = engine.agent?.address.isEmpty == false
                            LabeledContent(isThere ? "Your agent" : "Connect your agent", value: isThere ? String(localized: "Connected") : "")
                        }
                        NavigationLink("How it works, and what it never does") { AboutView() }
                    } footer: {
                        Text("Version \(settings.version)").frame(maxWidth: .infinity).padding(.top, 8)
                    }
                } else {
                    // The engine is still starting, or it could not.
                    Text(engine.trouble ?? String(localized: "One moment…"))
                }
            }
            .listSectionSpacing(18)
            .navigationTitle("Settings")
            .navigationBarTitleDisplayMode(.inline)
            .navigationDestination(for: Page.self) { one in
                if one == .agent {
                    AgentView(isTrying: $isTrying, said: $said)
                } else {
                    // Whoever has come only for this has finished, unless there is something to read.
                    KeyView(isTrying: $isTrying, change: change) { if page == .key, said.isEmpty { dismiss() } else { path = [] } }
                }
            }
            .toolbar {
                // While a limit is written, its own are there.
                if !isLimiting { ToolbarItem(placement: .topBarTrailing) { Button("Done", systemImage: "checkmark") { dismiss() } } }
            }
        }
        // On all of it: the list of them may not have been on the screen yet.
        .alert(said, isPresented: Binding { !said.isEmpty } set: { if !$0 { said = "" } }) {}
        .interactiveDismissDisabled(isTrying || isLimiting)
        .onAppear { engine.read() }
    }

    private func voice(_ voice: Settings.Voice) -> some View {
        Section {
            NavigationLink {
                LanguagesView(voice: voice, change: change)
            } label: {
                LabeledContent("Languages you speak", value: voice.auto ? String(localized: "Automatic") : voice.languages.count.formatted())
            }
            NavigationLink {
                NamesView(
                    title: "Names it should recognize", about: "People, projects or brands, as you write them.", name: "words", list: \.voice.words,
                    change: change)
            } label: {
                LabeledContent("Names it should recognize", value: voice.words.count.formatted())
            }
        } header: {
            Text("Voice")
        } footer: {
            Text("It only hears you while you hold the drop, in hands-free, or when you ask it to with a shortcut.")
        }
    }

    /// Something that is changed as soon as it is chosen. If it could not be, it goes back to what it was.
    private func value<Value: Equatable>(_ now: Value, _ name: String) -> Binding<Value> {
        Binding { now } set: { new in
            guard new != now else { return }
            Task { await change(name, new) }
        }
    }

    /// Whether it is in place.
    @discardableResult
    private func change(_ name: String, _ value: @autoclosure @escaping () -> Any) async -> Bool {
        do {
            let news = try await engine.change(name, to: value())
            // What was wrong with the one before is still to be read.
            if !news.isEmpty { said = news }
            return true
        } catch {
            said = error.localizedDescription
            return false
        }
    }
}

typealias Change = (String, @autoclosure @escaping () -> Any) async -> Bool

private struct KeyView: View {
    @Environment(Engine.self) private var engine
    /// OpenAI is being asked whether it is good.
    @Binding var isTrying: Bool
    let change: Change
    let done: () -> Void
    @State private var written = ""
    private var key: Settings.Key.Kind { engine.settings?.key.is ?? .kept }

    var body: some View {
        Form {
            Section {
                if key != .none { LabeledContent("OpenAI API key", value: key.name) }
                if key != .env, key != .test {
                    HStack {
                        SecureField(key == .none ? "OpenAI API key" : "New key", text: $written)
                            .textContentType(.password)
                            .autocorrectionDisabled()
                            .textInputAutocapitalization(.never)
                            .onSubmit(save)
                        if isTrying { ProgressView() } else { Button("Save", action: save).fixedSize().disabled(written.isEmpty) }
                    }
                }
            } footer: {
                Text("You get it at [platform.openai.com](https://platform.openai.com/api-keys), under “API keys”. It is kept in the Keychain of this iPhone, and does not come out again.")
            }
        }
        .navigationTitle("OpenAI API key")
        .navigationBarTitleDisplayMode(.inline)
        .navigationBarBackButtonHidden(isTrying)
    }

    private func save() {
        let tried = written
        guard !tried.isEmpty, !isTrying else { return }
        isTrying = true
        Task {
            let isGood = await change("key", tried)
            isTrying = false
            if isGood { done() }
        }
    }
}

/// Where the agent of the person is. What it is and what it does is theirs.
private struct AgentView: View {
    @Environment(Engine.self) private var engine
    @Environment(\.openURL) private var openURL
    /// It is being asked whether it is there.
    @Binding var isTrying: Bool
    @Binding var said: String
    @State private var address = ""
    @State private var key = ""
    @State private var isScanning = false
    /// They do not let it use the camera.
    @State private var isBlind = false

    var body: some View {
        Form {
            Section {
                if let agent = engine.agent, !agent.address.isEmpty {
                    LabeledContent("Address", value: agent.address)
                    if agent.hasKey { LabeledContent("Key", value: Settings.Key.Kind.kept.name) }
                } else {
                    // Both are seen until it is connected: whoever has scanned them can read what they are. And iOS would take a hidden key for the
                    // password of an account, and would want to keep it.
                    Group {
                        TextField("Address", text: $address, prompt: Text(verbatim: "http://192.168.1.20:8080")).keyboardType(.URL)
                        TextField("Key, if it has one", text: $key).onSubmit { connect(address, key) }
                    }
                    .autocorrectionDisabled()
                    .textInputAutocapitalization(.never)
                }
            } footer: {
                Text("A program of yours: it can give it texts about you, search your things and take the long jobs. It is told what you ask for and what was done.")
            }
            Section {
                if engine.agent?.address.isEmpty == false {
                    Button("Disconnect", role: .destructive) { connect("", "") }
                } else {
                    Button { connect(address, key) } label: {
                        HStack {
                            Text("Connect")
                            Spacer()
                            if isTrying { ProgressView() }
                        }
                    }
                    .disabled(address.isEmpty || isTrying)
                    if Scanner.isThere {
                        if isBlind {
                            Button("Let it use the camera", systemImage: "camera") { openURL(.systemSettings) }
                        } else {
                            Button("Scan its QR code", systemImage: "qrcode.viewfinder", action: scan).disabled(isTrying)
                        }
                    }
                }
                if let guide = engine.agent?.guide { Link("How to make one", destination: guide) }
            }
        }
        .navigationTitle("Your agent")
        .navigationBarTitleDisplayMode(.inline)
        .navigationBarBackButtonHidden(isTrying)
        .sheet(isPresented: $isScanning) {
            // Whoever has scanned it sees what it says before it is connected.
            ScannerView { (address, key) = ($0.address, $0.key) }
        }
    }

    private func connect(_ address: String, _ key: String) {
        guard !isTrying else { return }
        isTrying = true
        Task {
            do {
                try await engine.connect(address, key: key)
                (self.address, self.key) = ("", "")
            } catch {
                said = error.localizedDescription
            }
            isTrying = false
        }
    }

    private func scan() {
        Task {
            isScanning = await Scanner.isAllowed()
            isBlind = !isScanning
        }
    }
}

private extension Settings.Key.Kind {
    var name: String {
        switch self {
        case .test: String(localized: "Test model")
        case .none: String(localized: "Missing")
        case .env: "OPENAI_API_KEY"
        case .kept: String(localized: "Kept")
        }
    }
}

private extension Settings.General {
    /// How the steps that there are now are called.
    var name: String { stepsChoices.first { $0.count == steps }?.name ?? steps.formatted() }
}

private struct StepsView: View {
    @Environment(Engine.self) private var engine
    let general: Settings.General
    let change: Change
    private var now: Settings.General { engine.settings?.general ?? general }

    var body: some View {
        List {
            Section {
                ForEach(now.stepsChoices, id: \.count) { choice in
                    Choice(name: choice.name, isOn: choice.count == now.steps) { Task { _ = await change("steps", choice.count) } }
                }
            } footer: {
                Text("When it runs out of them, it stops.")
            }
        }
        .navigationTitle("Steps per task")
        .navigationBarTitleDisplayMode(.inline)
    }
}

/// A row to choose, with its mark.
private struct Choice: View {
    let name: String
    let isOn: Bool
    let choose: () -> Void

    var body: some View {
        Button(action: choose) {
            HStack {
                Text(name).foregroundStyle(Color.primary)
                Spacer()
                if isOn { Image(systemName: "checkmark").fontWeight(.semibold) }
            }
        }
        .accessibilityAddTraits(isOn ? .isSelected : [])
    }
}

private struct SpendingSection: View {
    let spending: Settings.Spending
    let isWriting: FocusState<Bool>.Binding
    let change: Change
    @State private var limit = ""

    var body: some View {
        Section {
            VStack(alignment: .leading, spacing: 4) {
                Text("Spent on OpenAI").font(.subheadline).foregroundStyle(.secondary)
                Text(spending.total, format: .currency(code: "USD")).font(.largeTitle.bold())
                if spending.limit > 0 { bar }
            }
            .accessibilityElement(children: .combine)
            LabeledContent("Limit") {
                TextField("Without limit", text: $limit)
                    .keyboardType(.decimalPad)
                    .multilineTextAlignment(.trailing)
                    .focused(isWriting)
                    // Its keyboard has no key to end with, and covers what is next to the field.
                    .toolbar {
                        if isWriting.wrappedValue {
                            ToolbarItem(placement: .cancellationAction) { Button("Cancel") { isWriting.wrappedValue = false } }
                            ToolbarItem(placement: .confirmationAction) { Button("Save", action: save) }
                        }
                    }
            }
        } footer: {
            if isWriting.wrappedValue { Text("By its own count, in dollars. When it reaches the limit it stops acting and tells you.") }
        }
        .onChange(of: spending.limit, initial: true) { limit = written }
        .onChange(of: isWriting.wrappedValue) { limit = written }
    }

    /// How much of the limit is gone.
    private var bar: some View {
        Capsule().fill(.fill).frame(height: 6).overlay(alignment: .leading) {
            GeometryReader { box in
                Capsule().fill(.tint).frame(width: spending.total > 0 ? max(6, box.size.width * min(1, spending.total / spending.limit)) : 0)
            }
        }
        .padding(.vertical, 6)
        .accessibilityHidden(true)
    }

    /// With what it is in, unless it is being written.
    private var written: String {
        let cents = 0...2
        guard spending.limit > 0 else { return "" }
        guard isWriting.wrappedValue else { return spending.limit.formatted(.currency(code: "USD").precision(.fractionLength(cents))) }
        return spending.limit.formatted(.number.grouping(.never).precision(.fractionLength(cents)))
    }

    private func save() {
        let new = limit.isEmpty ? "0" : limit
        Task {
            _ = await change("limit", new)
            isWriting.wrappedValue = false
        }
    }
}

extension String {
    /// The code of a language, by its name.
    var asLanguage: String { Locale.current.localizedString(forLanguageCode: self)?.localizedCapitalized ?? self }
}

private struct LanguagesView: View {
    @Environment(Engine.self) private var engine
    let voice: Settings.Voice
    let change: Change
    private var chosen: Settings.Voice { engine.settings?.voice ?? voice }

    var body: some View {
        List {
            Section {
                row(String(localized: "Automatic"), isOn: chosen.auto) { [] }
            } footer: {
                Text("The one of your iPhone, and English.")
            }
            Section {
                ForEach(chosen.allLanguages.sorted { $0.asLanguage.localizedCompare($1.asLanguage) == .orderedAscending }, id: \.self) { code in
                    let isOn = !chosen.auto && chosen.languages.contains(code)
                    row(code.asLanguage, isOn: isOn) {
                        isOn ? chosen.languages.filter { $0 != code } : (chosen.auto ? [] : chosen.languages) + [code]
                    }
                }
            }
        }
        .navigationTitle("Languages you speak")
        .navigationBarTitleDisplayMode(.inline)
    }

    /// `languages`: which ones there will be, worked out when its turn comes.
    private func row(_ name: String, isOn: Bool, _ languages: @escaping () -> [String]) -> some View {
        Choice(name: name, isOn: isOn) { Task { _ = await change("voice_languages", languages()) } }
    }
}

/// Names that the person adds, and takes away, one by one.
private struct NamesView: View {
    @Environment(Engine.self) private var engine
    let title: LocalizedStringKey
    let about: LocalizedStringKey
    /// How the engine calls them all, and where they are in what it tells.
    let name: String
    let list: (Settings) -> [String]
    let change: Change
    @State private var new = ""
    private var kept: [String] { engine.settings.map(list) ?? [] }

    var body: some View {
        List {
            Section {
                HStack {
                    TextField("New name", text: $new).autocorrectionDisabled().onSubmit(add)
                    Button("Add", action: add).disabled(new.isEmpty)
                }
            } footer: {
                Text(about)
            }
            Section {
                ForEach(kept, id: \.self) { Text($0) }.onDelete { places in
                    let gone = places.map { kept[$0] }
                    Task { _ = await change(name, kept.filter { !gone.contains($0) }) }
                }
            }
        }
        .navigationTitle(title)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar { if !kept.isEmpty { EditButton() } }
    }

    private func add() {
        let added = new
        guard !added.isEmpty else { return }
        Task { if await change(name, kept + [added]), new == added { new = "" } }
    }
}

private struct LearnedView: View {
    @Environment(Engine.self) private var engine
    let mark: String
    let change: Change
    @State private var learned: Learned?

    var body: some View {
        List {
            if let learned {
                let own = learned.recipes.filter { !$0.factory }
                if own.isEmpty, learned.facts.isEmpty, learned.lessons.isEmpty {
                    Text("It has learned nothing yet. It will as you use it.").foregroundStyle(.secondary)
                }
                list("Learned here", own, "forget_recipe", \.id) { Text($0.name) }
                list("About your apps", learned.facts, "forget_fact", \.id) { fact in
                    VStack(alignment: .leading) {
                        Text(fact.text)
                        Text(fact.app).font(.footnote).foregroundStyle(.secondary)
                    }
                }
                list("Advice it gave itself", learned.lessons, "forget_lesson", \.self) { Text($0) }
                Section {
                    LabeledContent("What you asked in the last two days", value: learned.asked.formatted())
                    if learned.asked > 0 { Button("Forget it all", role: .destructive) { forget("forget_asked", "") } }
                } footer: {
                    Text("It lets you go on where you left off.")
                }
                if let catalog = learned.catalog {
                    Section {
                        Toggle("Use what came with it", isOn: Binding { catalog } set: { isOn in forget("catalog", isOn) })
                        ForEach(learned.recipes.filter(\.factory)) { Text($0.name).foregroundStyle(.secondary) }
                    }
                }
            }
        }
        .navigationTitle("What it already knows how to do")
        .navigationBarTitleDisplayMode(.inline)
        .task(id: engine.settings?.memory.mark ?? mark) { learned = await engine.learned() }
    }

    @ViewBuilder
    private func list<Item: Equatable, Row: View>(
        _ title: LocalizedStringKey, _ items: [Item], _ forgets: String, _ id: KeyPath<Item, String>, @ViewBuilder row: @escaping (Item) -> Row
    ) -> some View {
        if !items.isEmpty {
            Section(title) {
                ForEach(items, id: id) { item in
                    row(item).swipeActions { Button("Forget", role: .destructive) { forget(forgets, item[keyPath: id]) } }
                }
            }
        }
    }

    private func forget(_ what: String, _ value: Any) {
        Task {
            _ = await change(what, value)
            learned = await engine.learned()
        }
    }
}

private struct AboutView: View {
    var body: some View {
        List {
            Section("How it works") {
                Text("It goes back to the app that you were in or, on an iPhone with a home button, to the home screen. There it looks at the screen and touches it as you would. To stop it, open this app: to touch its activity, at the top of the screen, is enough.")
                Text("Without opening this app, it listens with the Action button, with two taps on the back of the iPhone or with Siri. In the settings of the iPhone, give them the shortcut “Talk to Skydive”.")
                Text("What touches the screen is the hand, another app that you start from your Mac. When the iPhone restarts, start it again.")
                Text("What is on the screen, except what is said below, goes to OpenAI with your key, and nowhere else.")
                Text("If you connect an agent of yours, it is told what you ask for and what was done, with what was typed.")
            }
            Section("What it never does") {
                Text("Write or read a password.")
                Text("Open or look at banks, wallets and password managers.")
                Text("Pay, buy, subscribe or move money: the last button is always yours.")
                Text("Unlock the iPhone.")
            }
        }
        .navigationTitle("How it works")
        .navigationBarTitleDisplayMode(.inline)
    }
}
