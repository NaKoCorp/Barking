import BarkingKit
import SwiftUI

/// What happened to the contacts after a restore by phrase (spec §11.4):
/// the backup was found, there was none, the nodes did not answer, or the
/// identity stayed locked. It
/// comes before the chats, so the notification alert cannot cover it.
struct RestoreResultView: View {
    let state: RestoreState
    /// No relay answered the search: others are looked for.
    var rescuing = false
    let onAction: (RestoreState.Action) -> Void

    /// The sentence of a state, in the language of `bundle`. `rescuing`:
    /// the search goes through other relays.
    static func message(for state: RestoreState, rescuing: Bool = false, bundle: Bundle = .main, locale: Locale = .current) -> String {
        switch state {
        case .searching where rescuing:
            String(localized: "Looking for other relays…", bundle: bundle, locale: locale)
        case .searching:
            String(localized: "Looking for your backup on the nodes…", bundle: bundle, locale: locale)
        case .found(let n):
            String(localized: "\(n) contacts found. Barking is sending them your new card.", bundle: bundle, locale: locale)
        case .noBackup:
            String(localized: "Your contacts weren’t backed up. Those who write to you will appear in Invitations. Add the others with their code.", bundle: bundle, locale: locale)
        case .unreadable:
            String(localized: "Your backup was found but couldn’t be opened. Try again later.", bundle: bundle, locale: locale)
        case .unreachable:
            String(localized: "The nodes didn’t answer. Your backup couldn’t be read, nothing is lost.", bundle: bundle, locale: locale)
        case .locked:
            String(localized: "Your contacts were not restored: Barking needs your identity to look for their backup, and it is still locked. Try again, or later in Settings › Contacts backup.", bundle: bundle, locale: locale)
        }
    }

    enum Picture: Equatable {
        case blanche(Blanche.Pose)
        /// The scene of the contacts coming back: only once some have.
        case contactsBack
    }

    static func picture(for state: RestoreState) -> Picture {
        switch state {
        case .searching: .blanche(.attentive)
        case .found(let n): n > 0 ? .contactsBack : .blanche(.sitting)
        case .noBackup: .blanche(.sitting)
        case .unreadable, .unreachable, .locked: .blanche(.worried)
        }
    }

    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(\.locale) private var locale

    private static func title(_ action: RestoreState.Action) -> LocalizedStringKey {
        switch action {
        case .continue: "Continue"
        case .addContact: "Add a contact"
        case .later: "Later"
        case .retry: "Try again"
        case .continueWithout: "Continue without"
        }
    }

    var body: some View {
        if state.actions.isEmpty {
            screen
        } else {
            screen.ctaBar {
                ForEach(Array(state.actions.enumerated()), id: \.element) { i, action in
                    if i == 0 {
                        PrimaryButton(Self.title(action)) { onAction(action) }
                    } else {
                        SecondaryButton(Self.title(action)) { onAction(action) }
                    }
                }
            }
        }
    }

    private var content: some View {
        VStack(spacing: Space.s4) {
            switch Self.picture(for: state) {
            case .blanche(let pose): if !typeSize.isAccessibilitySize { Blanche(pose) }
            case .contactsBack: StepScene("contacts-back")
            }
            if state == .searching {
                ProgressView().accessibilityHidden(true)
            }
            Text(verbatim: Self.message(for: state, rescuing: rescuing, bundle: .strings(for: locale), locale: locale))
                .font(.bBody)
                .foregroundStyle(Color.fg)
                .multilineTextAlignment(.center)
                .accessibilityIdentifier("restore.message")
        }
        .fixedSize(horizontal: false, vertical: true)
        .padding(.horizontal, Space.gutter)
        .padding(.vertical, Space.section)
    }

    /// VoiceOver hears the answer when the search ends.
    private func announce(_ old: RestoreState, _ new: RestoreState) {
        guard old == .searching, new != .searching else { return }
        AccessibilityNotification.Announcement(Self.message(for: new)).post()
    }

    private var screen: some View {
        ViewThatFits(in: .vertical) {
            content.frame(maxHeight: .infinity)
            ScrollView { content }
        }
        .frame(maxWidth: .infinity)
        .background(Color.surface)
        .navigationBarBackButtonHidden()
        .onChange(of: state) { announce($0, $1) }
    }
}
