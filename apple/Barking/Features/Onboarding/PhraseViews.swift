import BarkingKit
import SwiftUI

/// Device and display names before creating the identity.
struct CreateIdentityView: View {
    @Bindable var model: OnboardingModel
    let onCreated: () -> Void

    /// Why "Create my identity" is greyed out, said under it (U-3).
    private var reason: LocalizedStringKey? {
        if model.displayName.trimmingCharacters(in: .whitespaces).isEmpty { return "Type your name to continue." }
        if model.deviceName.trimmingCharacters(in: .whitespaces).isEmpty { return "Name this device to continue." }
        return nil
    }

    var body: some View {
        Group {
            VStack(alignment: .leading, spacing: 0) {
                Track.creation(0).padding(.bottom, Space.s4)
                StepScene("first-key")
                BarkingTextField("Your name", text: $model.displayName,
                                 footer: "Your name travels in your contact card. No phone number, no email.",
                                 identifier: "create.name")
                    .textContentType(.name)
            }
            BarkingTextField("This device's name", text: $model.deviceName,
                             footer: "Shown on your other devices, and to your contacts in your card.",
                             identifier: "create.deviceName")
            if let e = model.errorText {
                Text(LocalizedStringKey(e)).font(.bBodySmall).foregroundStyle(Color.danger)
            }
            VStack(alignment: .leading, spacing: Space.s2) {
                SectionLabel("What your contacts will see")
                ContactCardPreview(name: model.displayName, deviceName: model.deviceName)
                    .accessibilityIdentifier("create.card")
            }
        }
        .barkingScreen()
        .ctaBar {
            PrimaryButton("Create my identity", enabled: model.canCreate, isLoading: model.busy, reason: reason,
                          identifier: "create.create") {
                Task {
                    guard await model.create() != nil else { return }
                    Haptic.success.play()
                    onCreated()
                }
            }
        }
        .navigationTitle(Text("Create my identity"))
        .toolbarTitleDisplayMode(.inline)
    }
}

/// The two names of my contact card as they are typed: what leaves the phone,
/// shown where it is written. Its colour is not the one a contact sees: that
/// one comes from the fingerprint, which does not exist yet.
struct ContactCardPreview: View {
    let name: String
    let deviceName: String
    @ScaledMetric(relativeTo: .subheadline) private var side: CGFloat = 40
    @Environment(\.dynamicTypeSize) private var size

    var body: some View {
        let name = name.trimmingCharacters(in: .whitespaces)
        let side = min(side, 64)
        Card {
            HStack(spacing: Space.s3) {
                Group {
                    if name.isEmpty { PixelIcon("person").foregroundStyle(Color.fgMuted) }
                    else { InitialAvatar.initial(of: name, size: side, color: .accent) }
                }
                .frame(width: side, height: side)
                .background(Color.wash, in: .circle)
                .accessibilityHidden(true)
                // Both lines keep their place, empty or not.
                VStack(alignment: .leading, spacing: 2) {
                    line(name).font(.bBody.weight(.semibold)).foregroundStyle(Color.fg)
                    line(deviceName.trimmingCharacters(in: .whitespaces)).font(.bBodySmall).foregroundStyle(Color.fgMuted)
                }
            }
        }
        .accessibilityElement(children: .combine)
    }

    private func line(_ text: String) -> some View {
        Text(verbatim: text.isEmpty ? " " : text).lineLimit(size.isAccessibilitySize ? 2 : 1).truncationMode(.tail)
            .accessibilityHidden(text.isEmpty)
    }
}

/// Screen 06's rule for a secret on screen (the 24 words, the suggested
/// PDF password): not drawn while the scene is not active, so the
/// app-switcher snapshot never holds it, nor while the screen is recorded
/// or mirrored. (SwiftUI's privacy-sensitive modifier would not do it: it
/// redacts only under a `.privacy` redaction reason, in widgets and
/// Always-On, never in the app.)
enum SecretCover {
    static func hides(phase: ScenePhase, captured: Bool) -> Bool { phase != .active || captured }
}

/// What a hidden phrase leaves on screen.
struct HiddenSecretCard: View {
    var body: some View {
        Text("Hidden while the screen is recorded or the app is in the background.")
            .font(BarkingFont.sans(.body, size: 15)).foregroundStyle(Color.fgMuted)
            .frame(maxWidth: .infinity, minHeight: 200)
            .background(Color.surfaceCard, in: .rect(cornerRadius: Radius.card))
    }
}

/// Screen 2 of the mockup: the 24 words, once.
struct PhraseView: View {
    @Bindable var model: OnboardingModel
    let onContinue: () -> Void
    @State private var screenshotWarning = false
    @Environment(\.scenePhase) private var phase
    @Environment(\.isSceneCaptured) private var captured

    /// Hidden in the app switcher and while the screen is recorded or mirrored.
    private var hidden: Bool { SecretCover.hides(phase: phase, captured: captured) }

    var body: some View {
        Group {
            Track.creation(1)
            ScreenTitle("Your recovery phrase", size: 26)
            Text("24 words. They alone let you recover your identity on a new phone.")
                .font(BarkingFont.sans(.body, size: 15))
                .foregroundStyle(Color.fgMuted)
            if hidden {
                HiddenSecretCard()
            } else if let words = model.phrase {
                PhraseWordsGrid(words: words, identifiers: true)
            }
            Banner(kind: .warning, title: "Write it down offline.",
                   message: "Never in a screenshot or a notes app. The words bring back your identity; your contacts too if you turn on their backup.")
            if let words = model.phrase, !hidden {
                PhraseExportButtons(words: words)
                Text("Shown only once: Barking does not keep the words.")
                    .font(BarkingFont.mono(.caption2, size: 11)).foregroundStyle(Color.fgMuted)
            }
        }
        .barkingScreen(spacing: Space.s4)
        .ctaBar {
            Toggle(isOn: $model.wroteItDown) {
                Text("I wrote the 24 words down").foregroundStyle(Color.fg)
            }
            .toggleStyle(CheckboxStyle())
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityIdentifier("phrase.wroteItDown")
            PrimaryButton("Continue", enabled: model.canContinue, identifier: "phrase.continue", action: onContinue)
        }
        // A short inline title, never an empty one: with an empty title iOS 26
        // draws no bar behind the back button and the words scroll under it.
        .navigationTitle(Text("Recovery phrase"))
        .toolbarTitleDisplayMode(.inline)
        .identityPreparation(model.stamp)
        .onReceive(NotificationCenter.default.publisher(for: UIApplication.userDidTakeScreenshotNotification)) { _ in
            screenshotWarning = true
        }
        .alert(Text("Screenshot taken"), isPresented: $screenshotWarning) {
            Button("OK", role: .cancel) {}
        } message: {
            Text("Delete it: your recovery phrase should never be stored in a photo.")
        }
    }
}

/// 24 pt checkbox in the accent color.
struct CheckboxStyle: ToggleStyle {
    func makeBody(configuration: Configuration) -> some View {
        Button { configuration.isOn.toggle() } label: {
            HStack(spacing: 10) {
                PixelIcon(configuration.isOn ? "box-on" : "box")
                    .foregroundStyle(Color.accent)
                configuration.label.multilineTextAlignment(.leading)
            }
            .frame(minHeight: 44)
        }
        .accessibilityAddTraits(configuration.isOn ? .isSelected : [])
    }
}

/// The 24 words in columns, numbered (screen 06, and "See the 24 words
/// again" from the quiz).
struct PhraseWordsGrid: View {
    let words: [String]
    /// `phrase.word.N` on each word: the UI tests read the phrase there.
    var identifiers = false
    @Environment(\.dynamicTypeSize) private var size

    /// As many as leave room for a word of 8 letters, the longest, on one
    /// line of the narrowest iPhone: a word cut in two is copied wrong.
    static func columns(for size: DynamicTypeSize) -> Int {
        size.isAccessibilitySize ? 1 : size > .large ? 2 : 3
    }

    var body: some View {
        let columns = Self.columns(for: size)
        // Not lazy: VoiceOver finds the 24 words at any text size.
        Grid(horizontalSpacing: 8, verticalSpacing: 8) {
            ForEach(Array(stride(from: 0, to: words.count, by: columns)), id: \.self) { first in
                GridRow {
                    ForEach(first..<min(first + columns, words.count), id: \.self) { tile($0) }
                }
            }
        }
        .padding(12)
        .background(Color.surfaceCard, in: .rect(cornerRadius: Radius.card))
        .overlay(RoundedRectangle(cornerRadius: Radius.card).stroke(Color.border, lineWidth: 1))
    }

    private func tile(_ i: Int) -> some View {
        HStack(spacing: 4) {
            Text(verbatim: "\(i + 1)").font(BarkingFont.mono(.caption2, size: 10.5))
                .foregroundStyle(Color.fgSoft)
            Text(verbatim: words[i]).font(BarkingFont.mono(.footnote, size: 13))
                .foregroundStyle(Color.fg)
                .lineLimit(1).minimumScaleFactor(0.8)
                .accessibilityIdentifier(ifPresent: identifiers ? "phrase.word.\(i + 1)" : nil)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(8)
        .background(Color.surfaceAlt, in: .rect(cornerRadius: Radius.button))
    }
}

/// "See the 24 words again" (U-24): the phrase still in memory, hidden in
/// the app switcher and while the screen is recorded, as on screen 06.
private struct PhraseWordsSheet: View {
    let words: [String]
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var phase
    @Environment(\.isSceneCaptured) private var captured

    var body: some View {
        NavigationStack {
            Group {
                if SecretCover.hides(phase: phase, captured: captured) {
                    Text("Hidden while the screen is recorded or the app is in the background.")
                        .font(.bBody).foregroundStyle(Color.fgMuted)
                        .frame(maxWidth: .infinity, minHeight: 200)
                } else {
                    PhraseWordsGrid(words: words)
                }
            }
            .barkingScreen()
            .navigationTitle(Text("Recovery phrase"))
            .toolbarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close") { dismiss() } } }
        }
        .presentationBackground(Color.surface)
    }
}

/// 3 words to confirm; "Later" keeps a banner on the chats. A wrong set
/// keeps the picks and Confirm (U-24): the error line says what to do.
struct PhraseConfirmView: View {
    @Bindable var model: OnboardingModel
    let onDone: () -> Void
    /// Wrong sets confirmed: each one is felt (U-25).
    @State private var wrongConfirms = 0
    @State private var showingWords = false
    @Environment(\.dynamicTypeSize) private var size
    @Environment(\.scenePhase) private var phase
    @Environment(\.isSceneCaptured) private var captured

    /// Chips per row: four while an 8-letter word and its ✓ fit, two from
    /// xxLarge up.
    static func columns(for size: DynamicTypeSize) -> Int { size >= .xxLarge ? 2 : 4 }

    /// The haptic of a Confirm: success, or an error for each wrong set.
    static func confirmFeedback(passed: Bool) -> Haptic { passed ? .success : .error }

    /// Why Confirm is greyed out (U-3).
    private var reason: LocalizedStringKey? { model.canConfirmQuiz ? nil : "Pick one word per row." }

    var body: some View {
        Group {
            VStack(alignment: .leading, spacing: 0) {
                Track.creation(2).padding(.bottom, Space.s4)
                StepScene("words-checked")
                ScreenTitle("Check three words", size: 26)
            }
            // The choices hold words of the phrase: hidden as on screen 06.
            if SecretCover.hides(phase: phase, captured: captured) {
                HiddenSecretCard()
            } else if let quiz = model.quiz {
                ForEach(Array(quiz.questions.enumerated()), id: \.offset) { qi, q in
                    VStack(alignment: .leading, spacing: Space.s2) {
                        SectionLabel("Word \(q.index + 1)")
                            .accessibilityIdentifier("quiz.question.\(qi)")
                            .accessibilityValue(Text(verbatim: "\(q.index + 1)"))
                        // Four in a row; two at large sizes, so a word never truncates.
                        LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: Space.s2),
                                                 count: Self.columns(for: size)),
                                  spacing: Space.s2) {
                            ForEach(q.choices, id: \.self) { c in choice(c, question: qi) }
                        }
                    }
                }
            }
            if model.quizWrong {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(verbatim: "✗").font(.bSymbol(13, relativeTo: .subheadline, weight: .bold))
                        .accessibilityHidden(true)
                    Text("One of the words is wrong. Check your copy.").font(.bBody)
                }
                .foregroundStyle(Color.danger)
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("quiz.error")
            }
            PrimaryButton("Confirm", enabled: model.canConfirmQuiz, reason: reason) { confirm() }
            // Stays after a new pick: the person may check the other words.
            if model.hadWrongConfirm, model.phrase != nil {
                SecondaryButton("See the 24 words again") { showingWords = true }
            }
            SecondaryButton("Later", action: onDone)
        }
        .barkingScreen(spacing: Space.gutter)
        // A short inline title, never an empty one (B2 rule): the headline is
        // in the content.
        .navigationTitle(Text("Recovery phrase"))
        .toolbarTitleDisplayMode(.inline)
        .identityPreparation(model.stamp)
        .sensoryFeedback(Haptic.error.feedback, trigger: wrongConfirms)
        .sheet(isPresented: $showingWords) { PhraseWordsSheet(words: model.phrase ?? []) }
        .onAppear { if model.quiz == nil { model.startQuiz() } }
    }

    private func choice(_ word: String, question qi: Int) -> some View {
        let selected = model.answers[qi] == word
        return Button { model.pick(word, for: qi) } label: {
            HStack(spacing: Space.s1) {
                if selected {
                    Text(verbatim: "✓").font(.bSymbol(11, relativeTo: .footnote, weight: .bold))
                        .accessibilityHidden(true)
                }
                Text(verbatim: word).font(BarkingFont.mono(.footnote, size: 13))
                    .lineLimit(1).minimumScaleFactor(0.8)
            }
            .padding(.horizontal, Space.s1)
            .frame(maxWidth: .infinity, minHeight: 44)
            .foregroundStyle(selected ? Color.white : Color.fg)
            .background(selected ? Color.accentFill : Color.surfaceAlt, in: .rect(cornerRadius: Radius.button))
        }
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityIdentifier("quiz.\(qi).\(word)")
    }

    private func confirm() {
        let passed = model.confirmQuiz()
        if passed {
            // The view leaves the screen: played now, not by a view state.
            Self.confirmFeedback(passed: true).play()
            onDone()
            return
        }
        wrongConfirms += 1
        AccessibilityNotification.Announcement(String(localized: "One of the words is wrong. Check your copy.")).post()
    }
}

/// Entry of the 24 words (U-31): a 3-column grid of tiles that mirrors the
/// written copy (one column at accessibility sizes), BIP-39 suggestions
/// above the keyboard, and Recover pinned with its count.
struct RecoverView: View {
    @Bindable var model: OnboardingModel
    let onRecovered: (CoreService) -> Void

    /// Why Recover is greyed out (U-3). "7 words left to fill in." is a
    /// plural ("1 word", « Encore 1 mot ») from the stringsdict.
    static func reason(for blocker: OnboardingModel.RecoverBlocker?) -> LocalizedStringKey? {
        switch blocker {
        case .missing(let n)?: "\(n) words left to fill in."
        case .unknownWord(let i)?: "Word \(i) is not in the word list."
        case nil: nil
        }
    }

    var body: some View {
        Group {
            Card {
                VStack(alignment: .leading, spacing: Space.s2) {
                    ComebackLine("Your identity comes back", icon: "check")
                    ComebackLine("Your contacts too, if you had turned on their backup", icon: "people")
                    ComebackLine("Your message history does not come back", icon: "cross")
                }
            }
            PhraseEntry(model: model)
            BarkingTextField("This device's name", text: $model.deviceName,
                             footer: "Shown on your other devices, and to your contacts in your card.",
                             identifier: "recover.deviceName")
            if let e = model.errorText {
                Text(LocalizedStringKey(e)).font(.bBodySmall).foregroundStyle(Color.danger)
            }
        }
        .barkingScreen()
        .ctaBar {
            WordMarks(valid: model.validRecoveryWords)
            PrimaryButton("Recover (\(model.validRecoveryWords)/24)", enabled: model.canRecover,
                          isLoading: model.busy, reason: Self.reason(for: model.recoverBlocker)) {
                Task { if let core = await model.recover() { onRecovered(core) } }
            }
        }
        .navigationTitle(Text("Recover with 24 words"))
        .toolbarTitleDisplayMode(.inline)
    }
}

/// 24 marks, as many lit as there are valid words: how many, never which
/// one is wrong. A state, nothing moves. The button under them says the same,
/// alone for VoiceOver and at the accessibility text sizes.
struct WordMarks: View {
    let valid: Int
    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(\.colorSchemeContrast) private var contrast

    static let count = 24
    /// Two dots by two, one cell apart.
    private static let step = 3

    static func dots(valid: Int) -> [SkyDrawing.Dot] {
        (0..<count).flatMap { mark -> [SkyDrawing.Dot] in
            let kind: SkyKind = mark < valid ? .route : .ahead
            let x = mark * step
            return [.init(x: x, y: 0, kind: kind), .init(x: x + 1, y: 0, kind: kind),
                    .init(x: x, y: 1, kind: kind), .init(x: x + 1, y: 1, kind: kind)]
        }
    }

    var body: some View {
        if !typeSize.isAccessibilitySize {
            let width = CGFloat(Self.count * Self.step - 1) * DotSky.pitch
            Canvas { context, _ in context.draw(Self.dots(valid: valid), left: 0, contrast: contrast) }
                .frame(width: width, height: 2 * DotSky.pitch)
                .accessibilityHidden(true)
        }
    }
}

/// The 24 words typed or pasted (recovery, and sealing the root again,
/// security review M4): "Paste the 24 words", the grid of tiles hidden
/// like the phrase while the app is not in front or the screen is
/// captured, and BIP-39 suggestions above the keyboard.
struct PhraseEntry: View {
    @Bindable var model: OnboardingModel
    @FocusState private var focused: Int?
    @State private var pasted: RecoverPaste.Outcome?
    @Environment(\.dynamicTypeSize) private var size
    @Environment(\.scenePhase) private var phase
    @Environment(\.isSceneCaptured) private var captured

    var body: some View {
        Group {
            VStack(alignment: .leading, spacing: Space.s2) {
                SecondaryButton("Paste the 24 words") { pasted = RecoverPaste.take(from: UIPasteboard.general, into: model) }
                if let pasted { pasteLine(pasted) }
            }
            // The typed words are the phrase: hidden as on screen 06. They
            // stay in the model and come back when the app is active again.
            if SecretCover.hides(phase: phase, captured: captured) {
                HiddenSecretCard()
            } else {
                LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: Space.s2),
                                         count: size.isAccessibilitySize ? 1 : 3),
                          spacing: Space.s2) {
                    ForEach(0..<24, id: \.self) { i in tile(i) }
                }
            }
        }
        .toolbar {
            ToolbarItemGroup(placement: .keyboard) { suggestions }
        }
    }
    /// What the paste did, under its button, and whether the clipboard
    /// was cleared.
    private func pasteLine(_ outcome: RecoverPaste.Outcome) -> some View {
        Text(verbatim: RecoverPaste.message(for: outcome)).font(.bBodySmall)
            .foregroundStyle(RecoverPaste.isProblem(outcome) ? Color.danger : Color.fgMuted)
    }

    /// One word: its number in a fixed 24 pt slot (Fira 11), the word in
    /// Fira 14, on the field slot with the field's focus and error rings.
    private func tile(_ i: Int) -> some View {
        let invalid = model.invalidRecoveryIndexes.contains(i)
        let tokens = FieldTokens.of(FieldState(focused: focused == i, hasError: invalid))
        let shape = RoundedRectangle(cornerRadius: Radius.button)
        return HStack(spacing: Space.s1) {
            Text(verbatim: "\(i + 1)").font(BarkingFont.mono(.caption2, size: 11))
                .foregroundStyle(Color.fgSoft)
                .frame(width: 24, alignment: .trailing)
                .accessibilityHidden(true)
            // No prompt: the number already says which word goes here.
            TextField(text: $model.recoveryWords[i], prompt: Text(verbatim: "")) { Text("Word \(i + 1)") }
                .font(BarkingFont.mono(.subheadline, size: 14))
                .foregroundStyle(invalid ? Color.danger : Color(tokens.text))
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .submitLabel(i < 23 ? .next : .done)
                .onSubmit { focused = i < 23 ? i + 1 : nil }
                .focused($focused, equals: i)
                .accessibilityLabel(Text("Word \(i + 1)"))
                // The word itself stays the value: VoiceOver must let the
                // person check what they typed; an unknown word adds why.
                .accessibilityValue(Text(verbatim: model.recoveryWords[i])
                    + (invalid ? Text(verbatim: ", ") + Text("Not in the word list") : Text(verbatim: "")))
                .accessibilityIdentifier("recover.word.\(i + 1)")
        }
        .padding(.trailing, Space.s2)
        .frame(minHeight: 44)
        .background(Color(tokens.fill), in: shape)
        .overlay { if let b = tokens.border { shape.strokeBorder(Color(b), lineWidth: tokens.borderWidth) } }
        .contentShape(shape)
        .onTapGesture { focused = i }
    }

    /// Up to four BIP-39 words for the focused tile, above the keyboard.
    @ViewBuilder private var suggestions: some View {
        if let i = focused {
            ForEach(model.suggestions(for: model.recoveryWords[i]), id: \.self) { w in
                Button(w) {
                    model.recoveryWords[i] = w
                    focused = i < 23 ? i + 1 : nil
                }
                .font(BarkingFont.mono(.subheadline, size: 14))
            }
            Spacer()
        }
    }
}

/// What `RecoverPaste` needs from a clipboard (the general pasteboard, or
/// a fake in the tests).
@MainActor
protocol PhraseClipboard: AnyObject {
    var changeCount: Int { get }
    var string: String? { get }
    func clear()
}

extension UIPasteboard: PhraseClipboard {
    func clear() { items = [] }
}

/// "Paste the 24 words" (review B4 #2, B5): reads the clipboard once (one
/// paste prompt on a device), then clears it if it still holds what was
/// read, filled or not: a recovery phrase must not stay where Universal
/// Clipboard can carry it to other devices. "Still holds" is decided with
/// `changeCount`, not a second read (which would prompt again). Text with
/// no word in it (blanks, digits) is not a phrase and is left alone.
enum RecoverPaste {
    struct Outcome: Equatable {
        /// nil: nothing was read (no text, or the person denied the paste).
        let result: OnboardingModel.PasteResult?
        let cleared: Bool
    }

    @MainActor
    static func take(from board: some PhraseClipboard, into model: OnboardingModel) -> Outcome {
        let before = board.changeCount
        // nil when there is no text, and when "Don't Allow Paste" is tapped:
        // then nothing is known about the clipboard, and nothing is said.
        guard let text = board.string else { return Outcome(result: nil, cleared: false) }
        let result = model.paste(text)
        guard result != .empty, board.changeCount == before else { return Outcome(result: result, cleared: false) }
        board.clear()
        return Outcome(result: result, cleared: true)
    }

    /// The line under the button. "The clipboard was cleared." only when it was.
    static func message(for outcome: Outcome) -> String {
        switch (outcome.result, outcome.cleared) {
        case (.filled, true): String(localized: "Pasted. The clipboard was cleared.")
        case (.filled, false): String(localized: "Pasted.")
        case (.wrongCount(let n), true): String(localized: "Found \(n) words; 24 are needed. The clipboard was cleared.")
        case (.wrongCount(let n), false): String(localized: "Found \(n) words; 24 are needed.")
        case (.empty, _): String(localized: "The clipboard holds no words.")
        case (nil, _): String(localized: "Nothing was pasted.")
        }
    }

    /// A paste that read text but could not fill the grid is said in `danger`.
    static func isProblem(_ outcome: Outcome) -> Bool {
        switch outcome.result {
        case .wrongCount?, .empty?: true
        case .filled?, nil: false
        }
    }
}
