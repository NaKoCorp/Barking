import SwiftUI

/// What the last page of the onboarding says, read from the real state.
struct ReadyFacts: Equatable {
    enum Origin { case created, linked }
    /// `notHere`: a linked device never sees the phrase.
    enum Phrase { case checked, notChecked, notHere }
    /// `notHere`: a linked device does not hold the identity's key.
    /// `unknown`: it could not be read, and the page does not speak of it.
    enum Lock: Equatable {
        case locked(LockIdentityView.Method), phoneOnly, notHere, unknown

        /// Where the root stands after the lock step; nil: it could not be
        /// read. Face ID cancelled there leaves it locked: it was sealed
        /// before the prompt.
        init(_ status: RootController.Status?, method: LockIdentityView.Method) {
            self = switch status {
            case .locked, .unlocked: .locked(method)
            case .unprotected: .phoneOnly
            case .notHeld: .notHere
            case .keyMissing, .unknown, nil: .unknown
            }
        }
    }

    let origin: Origin
    let phrase: Phrase
    let lock: Lock
    /// What a link brought, when this phone holds some.
    var contacts = false
    var messages = false

    /// Never beside a step put off, nor a lock that is not there.
    var showsBlanche: Bool {
        guard phrase != .notChecked else { return false }
        return switch lock {
        case .locked, .notHere: true
        case .phoneOnly, .unknown: false
        }
    }

    struct Line: Equatable {
        let icon: String
        let text: String
        /// False where a step was put off or could not be done.
        var isDone = true
    }

    func lines(bundle: Bundle = .main, locale: Locale = .current) -> [Line] {
        func text(_ key: String.LocalizationValue) -> String { String(localized: key, bundle: bundle, locale: locale) }
        var lines: [Line] = []
        switch origin {
        case .created: lines.append(Line(icon: "key", text: text("Created on this iPhone")))
        case .linked: lines.append(Line(icon: "device", text: text("Linked to your identity")))
        }
        if contacts { lines.append(Line(icon: "people", text: text("Your contacts are here"))) }
        if messages { lines.append(Line(icon: "chat", text: text("Messages from your other device are here"))) }
        switch phrase {
        case .checked: lines.append(Line(icon: "words", text: text("Phrase written down and checked")))
        case .notChecked: lines.append(Line(icon: "words", text: text("Phrase not checked yet"), isDone: false))
        case .notHere: break
        }
        switch lock {
        case .locked(.faceID): lines.append(Line(icon: "padlock", text: text("Locked with Face ID")))
        case .locked(.touchID): lines.append(Line(icon: "padlock", text: text("Locked with Touch ID")))
        case .locked(.opticID): lines.append(Line(icon: "padlock", text: text("Locked with Optic ID")))
        case .locked(.passcode): lines.append(Line(icon: "padlock", text: text("Locked with the iPhone passcode")))
        case .phoneOnly: lines.append(Line(icon: "device", text: text("Protected like the phone’s data"), isDone: false))
        case .notHere, .unknown: break
        }
        return lines
    }
}

/// The last page of the onboarding: it is done, and what was done. The app
/// opens from its two buttons.
struct ReadyView: View {
    let facts: ReadyFacts
    let onAdd: () -> Void
    let onLater: () -> Void
    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        ViewThatFits(in: .vertical) {
            content.frame(maxHeight: .infinity)
            ScrollView { content }
        }
        .frame(maxWidth: .infinity)
        .background(Color.surface)
        .ctaBar {
            PrimaryButton("Add a contact", identifier: "ready.add", action: onAdd)
            SecondaryButton("Later", action: onLater).accessibilityIdentifier("ready.later")
        }
        // Nothing to go back to: the identity exists, and it is locked.
        .navigationBarBackButtonHidden(true)
        .toolbar(.hidden, for: .navigationBar)
    }

    private var content: some View {
        VStack(spacing: Space.section) {
            if facts.showsBlanche, !typeSize.isAccessibilitySize { Blanche(.standing) }
            ScreenTitle("Your identity is ready", size: 26)
                .multilineTextAlignment(.center)
            Card {
                VStack(alignment: .leading, spacing: Space.s3) {
                    ForEach(facts.lines(bundle: .strings(for: locale), locale: locale), id: \.icon) { line in
                        HStack(alignment: .firstTextBaseline, spacing: Space.s3) {
                            PixelIcon(line.icon).foregroundStyle(line.isDone ? Color.accent : Color.fgMuted)
                            Text(verbatim: line.text).font(.bBody).foregroundStyle(line.isDone ? Color.fg : Color.fgMuted)
                        }
                    }
                }
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .padding(.horizontal, Space.gutter)
        .padding(.vertical, Space.section)
    }
}

#if DEBUG
#Preview("Ready") {
    ReadyView(facts: ReadyFacts(origin: .created, phrase: .checked, lock: .locked(.faceID)), onAdd: {}, onLater: {})
}
#endif
