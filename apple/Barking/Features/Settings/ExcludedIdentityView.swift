import BarkingKit
import SwiftUI

/// "Your identity is excluded" (anti-abuse spec §6.6, §6.7): the screen of
/// my own exclusion. It says since when, what still works on this phone
/// (reception, reading) and what no longer does (sending), and offers
/// Contest: an e-mail to the support address carrying the signed appeal.
/// Opened from `ExcludedBanner`, and once by itself the first time Chats
/// sees the exclusion (`ExclusionWatch.unseen`).
struct ExcludedIdentityView: View {
    let core: CoreService
    /// The bulletin's `YYYY-MM-DD`; nil if it could not be read.
    let since: String?
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL
    @Environment(\.locale) private var locale
    @State private var preparing = false
    /// The appeal could not be made (a locked database, say).
    @State private var appealFailed = false
    /// No mail app took the e-mail: the address is shown instead.
    @State private var mailUnopened = false

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: Space.section) {
                    VStack(alignment: .leading, spacing: Space.s3) {
                        ScreenTitle("Your identity is excluded", size: 26)
                            .fixedSize(horizontal: false, vertical: true)
                        Text(verbatim: lead).font(.bBody).foregroundStyle(Color.fg)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    VStack(alignment: .leading, spacing: Space.s2) {
                        SectionLabel("On this iPhone")
                        FormCard {
                            FormRow("You still receive messages", subtitle: "From your contacts, as before",
                                    icon: "tray.and.arrow.down")
                            FormRow("Your conversations stay readable", icon: "text.bubble")
                            FormRow("You can’t send anything", subtitle: "No message, invitation or file leaves",
                                    icon: "nosign", iconTint: .danger)
                        }
                        .accessibilityElement(children: .contain)
                    }
                    VStack(alignment: .leading, spacing: Space.s2) {
                        SectionLabel("Contest")
                        Text("If you think this is a mistake, write to NakoCorp. The e-mail carries a signed line that proves this identity is yours, and none of your messages. NakoCorp answers within 7 days, with the reason.")
                            .font(.bBody).foregroundStyle(Color.fg)
                            .fixedSize(horizontal: false, vertical: true)
                        TextLink("How moderation works", glyph: "↗") { openURL(LegalLinks.moderation(for: locale)) }
                            .accessibilityHint(Text("Opens nakocorp.com"))
                            .accessibilityIdentifier("excluded.moderation")
                    }
                }
                .padding(.horizontal, Space.gutter)
                .padding(.vertical, Space.s4)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .scrollBounceBehavior(.basedOnSize)
            .ctaBar {
                if appealFailed {
                    Banner(kind: .warning, title: "The appeal could not be prepared. Try again.")
                }
                PrimaryButton("Contest by e-mail", isLoading: preparing, identifier: "excluded.contest") {
                    Task { await contest() }
                }
                .accessibilityHint(Text("Opens an e-mail to NakoCorp with proof that this identity is yours."))
            }
            .background(Color.surface)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Close") { dismiss() }.accessibilityIdentifier("excluded.close")
                }
            }
        }
        .presentationBackground(Color.surface)
        .accessibilityIdentifier("excluded.screen")
        .supportAddressAlert(isPresented: $mailUnopened)
    }

    /// "NakoCorp excluded it from Barking on 12 December 2026." in the
    /// app's language, without the day when it is unknown.
    private var lead: String {
        let bundle = Bundle.strings(for: locale)
        guard let since else {
            return String(localized: "NakoCorp excluded it from Barking.", bundle: bundle, locale: locale)
        }
        let day = ConversationModel.excludedDay(since, locale: locale)
        return String(localized: "NakoCorp excluded it from Barking on \(day).", bundle: bundle, locale: locale)
    }

    private func contest() async {
        appealFailed = false
        preparing = true
        defer { preparing = false }
        guard let appeal = try? await core.appeal() else {
            appealFailed = true
            return
        }
        let mail = ExclusionAppeal.mail(appeal: appeal, bundle: .strings(for: locale), locale: locale)
        openURL(mail) { accepted in if !accepted { mailUnopened = true } }
    }
}
