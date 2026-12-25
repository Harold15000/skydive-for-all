import SwiftUI

struct SettingsView: View {
    @Environment(Engine.self) private var engine
    @Environment(\.dismiss) private var dismiss
    /// What there is to say of the last change.
    @State private var said = ""
    /// The key is being tried, or a limit is being written. Neither is in place yet, and whoever left now would think that it is.
    @State private var isTrying = false
    @FocusState private var isLimiting: Bool

    var body: some View {
        NavigationStack {
            Form {
                if let settings = engine.settings {
                    KeySection(key: settings.key.is, isTrying: $isTrying, change: change)
                    voice(settings.voice)
                    SpendingSection(spending: settings.spending, isWriting: $isLimiting, change: change)
                    Section {
                        Picker("Steps per task", selection: value(settings.general.steps, "steps")) {
                            ForEach(settings.general.stepsChoices, id: \.count) { Text($0.name).tag($0.count) }
                        }
                    } footer: {
                        Text("When it runs out of them, it stops.")
                    }
                    Section {
                        Toggle("Learn from what you do", isOn: value(settings.memory.on, "memory"))
                        NavigationLink("What it already knows how to do") { LearnedView(mark: settings.memory.mark, change: change) }
                    } header: {
                        Text("Memory")
                    } footer: {
                        Text("Turned off, it neither keeps new recipes nor uses any. The advice it gave itself still counts.")
                    }
                    Section {
                        NavigationLink("How it works, and what it never does") { AboutView() }
                    } footer: {
                        Text("Version \(settings.version)")
                    }
                } else {
                    // The engine is still starting, or it could not.
                    Text(engine.trouble ?? String(localized: "One moment…"))
                }
            }
            .navigationTitle("Settings")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                // While a limit is written, its own are there.
                if !isLimiting { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() }.disabled(isTrying) } }
            }
            .alert(said, isPresented: Binding { !said.isEmpty } set: { if !$0 { said = "" } }) {}
        }
        .interactiveDismissDisabled(isTrying || isLimiting)
        .onAppear { engine.read() }
    }

    private func voice(_ voice: Settings.Voice) -> some View {
        Section {
            NavigationLink {
                LanguagesView(voice: voice, change: change)
            } label: {
                LabeledContent("Languages you speak", value: voice.auto ? String(localized: "Automatic") : voice.languages.map(\.asLanguage).formatted())
            }
            NavigationLink {
                WordsView(words: voice.words, change: change)
            } label: {
                LabeledContent("Names it should recognize", value: voice.words.count.formatted())
            }
        } header: {
            Text("Voice")
        } footer: {
            Text("It only hears you while you hold the button, except in hands-free.")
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

private struct KeySection: View {
    let key: Settings.Key.Kind
    /// OpenAI is being asked whether it is good.
    @Binding var isTrying: Bool
    let change: Change
    @State private var written = ""

    var body: some View {
        Section {
            if key != .none { LabeledContent("OpenAI API key", value: state) }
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
        } header: {
            Text("OpenAI")
        } footer: {
            Text("You get it at [platform.openai.com](https://platform.openai.com/api-keys), under “API keys”. It is kept in the Keychain of this iPhone, and does not come out again.")
        }
    }

    private var state: String {
        switch key {
        case .test: String(localized: "Test model")
        case .env: "OPENAI_API_KEY"
        default: String(localized: "Kept")
        }
    }

    private func save() {
        let tried = written
        guard !tried.isEmpty, !isTrying else { return }
        isTrying = true
        Task {
            if await change("key", tried), written == tried { written = "" }
            isTrying = false
        }
    }
}

private struct SpendingSection: View {
    let spending: Settings.Spending
    let isWriting: FocusState<Bool>.Binding
    let change: Change
    @State private var limit = ""

    var body: some View {
        Section {
            LabeledContent("Spent since the beginning", value: spending.total.formatted(.currency(code: "USD")))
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
        } header: {
            Text("What it spends on OpenAI")
        } footer: {
            Text("By its own count, in dollars. When it reaches the limit it stops acting and tells you.")
        }
        .onChange(of: spending.limit, initial: true) { limit = written }
        .onChange(of: isWriting.wrappedValue) { _, isWriting in if !isWriting { limit = written } }
    }

    private var written: String {
        spending.limit == 0 ? "" : spending.limit.formatted(.number.grouping(.never).precision(.fractionLength(0...2)))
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
                row("Automatic", isOn: chosen.auto) { [] }
            } footer: {
                Text("The one of your iPhone, and English.")
            }
            Section {
                ForEach(chosen.allLanguages.sorted { $0.asLanguage.localizedCompare($1.asLanguage) == .orderedAscending }, id: \.self) { code in
                    let isOn = !chosen.auto && chosen.languages.contains(code)
                    row(LocalizedStringKey(code.asLanguage), isOn: isOn) {
                        isOn ? chosen.languages.filter { $0 != code } : (chosen.auto ? [] : chosen.languages) + [code]
                    }
                }
            }
        }
        .navigationTitle("Languages you speak")
        .navigationBarTitleDisplayMode(.inline)
    }

    /// `languages`: which ones there will be, worked out when its turn comes.
    private func row(_ name: LocalizedStringKey, isOn: Bool, _ languages: @escaping () -> [String]) -> some View {
        Button {
            Task { _ = await change("voice_languages", languages()) }
        } label: {
            HStack {
                Text(name).foregroundStyle(Color.primary)
                Spacer()
                if isOn { Image(systemName: "checkmark").fontWeight(.semibold) }
            }
        }
        .accessibilityAddTraits(isOn ? .isSelected : [])
    }
}

private struct WordsView: View {
    @Environment(Engine.self) private var engine
    let words: [String]
    let change: Change
    @State private var new = ""
    private var kept: [String] { engine.settings?.voice.words ?? words }

    var body: some View {
        List {
            Section {
                HStack {
                    TextField("New name", text: $new).autocorrectionDisabled().onSubmit(add)
                    Button("Add", action: add).disabled(new.isEmpty)
                }
            } footer: {
                Text("People, projects or brands, as you write them.")
            }
            Section {
                ForEach(kept, id: \.self) { Text($0) }.onDelete { places in
                    let gone = places.map { kept[$0] }
                    Task { _ = await change("words", kept.filter { !gone.contains($0) }) }
                }
            }
        }
        .navigationTitle("Names it should recognize")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar { if !kept.isEmpty { EditButton() } }
    }

    private func add() {
        let added = new
        guard !added.isEmpty else { return }
        Task { if await change("words", kept + [added]), new == added { new = "" } }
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
                Text("What touches the screen is the hand, another app that you start from your Mac. When the iPhone restarts, start it again.")
                Text("What is on the screen, except what is said below, goes to OpenAI with your key, and nowhere else.")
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
