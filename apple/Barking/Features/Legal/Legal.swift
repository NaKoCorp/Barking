import SwiftUI
import UIKit

/// NakoCorp's public pages and its support address. Every one of them
/// leaves the app (Safari, the mail app): nothing is fetched from here, so
/// through them nakocorp.com only sees whoever taps. The app itself contacts
/// www.nakocorp.com for one thing: the signed relay list, when no relay
/// answers and "Backup relay list" is on (`CoreService.relayListWeb`).
enum LegalLinks {
    static let supportAddress = "support@nakocorp.com"

    /// A blank e-mail to the support address.
    static let support = URL(string: "mailto:\(supportAddress)")!

    /// The privacy policy in `locale`'s language: French, or English for
    /// every other language.
    static func privacy(for locale: Locale) -> URL {
        URL(string: isFrench(locale) ? "https://www.nakocorp.com/fr/confidentialite/"
                                     : "https://www.nakocorp.com/en/privacy/")!
    }

    /// The terms of use, by the same rule.
    static func terms(for locale: Locale) -> URL {
        URL(string: isFrench(locale) ? "https://www.nakocorp.com/fr/conditions/"
                                     : "https://www.nakocorp.com/en/terms/")!
    }

    /// How NakoCorp moderates (anti-abuse spec §9.2): what an exclusion
    /// is, the figures, how to check the bulletin and how to contest.
    static func moderation(for locale: Locale) -> URL {
        URL(string: isFrench(locale) ? "https://www.nakocorp.com/fr/moderation/"
                                     : "https://www.nakocorp.com/en/moderation/")!
    }

    private static func isFrench(_ locale: Locale) -> Bool {
        locale.language.languageCode?.identifier == "fr"
    }

    /// An e-mail to the support address, its subject and body filled in
    /// (RFC 6068): everything but unreserved characters is percent-encoded,
    /// a `+` or `&` of the text too, and a line ends with CR LF.
    static func mail(subject: String, body: String) -> URL {
        let encode = { (text: String) in
            text.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\n", with: "\r\n")
                .addingPercentEncoding(withAllowedCharacters: unreserved) ?? ""
        }
        return URL(string: "mailto:\(supportAddress)?subject=\(encode(subject))&body=\(encode(body))") ?? support
    }

    private static let unreserved = CharacterSet(
        charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~")
}

/// Reporting a contact. Messages are end-to-end encrypted and no server
/// moderates them, so a report is an e-mail the person sends themselves: it
/// opens filled in with the contact's code, nothing leaves before they send
/// it, and no message is attached.
enum ContactReport {
    /// The contact's whole fingerprint in the groups the screens show
    /// (`FingerprintFormat`), with plain spaces: a mail app may break a line
    /// anywhere.
    static func code(_ fingerprint: String) -> String {
        FingerprintFormat.grouped(fingerprint, form: .full).replacingOccurrences(of: "\u{00A0}", with: " ")
    }

    static func subject(bundle: Bundle = .main, locale: Locale = .current) -> String {
        String(localized: "Barking: report a contact", bundle: bundle, locale: locale)
    }

    /// The code, then room for what happened.
    static func body(fingerprint: String, bundle: Bundle = .main, locale: Locale = .current) -> String {
        [String(localized: "Contact’s code: \(code(fingerprint))", bundle: bundle, locale: locale),
         "",
         String(localized: "Describe the problem here:", bundle: bundle, locale: locale),
         ""].joined(separator: "\n")
    }

    static func mail(fingerprint: String, bundle: Bundle = .main, locale: Locale = .current) -> URL {
        LegalLinks.mail(subject: subject(bundle: bundle, locale: locale),
                        body: body(fingerprint: fingerprint, bundle: bundle, locale: locale))
    }

    /// What the dialog says before the e-mail opens.
    static func message(bundle: Bundle = .main, locale: Locale = .current) -> String {
        String(localized: "An e-mail to NakoCorp opens with this contact’s code. Nothing leaves until you send it, and your messages are not attached.",
               bundle: bundle, locale: locale)
    }
}

/// Contesting my own identity's exclusion (anti-abuse spec §6.7): an
/// e-mail to the support address carrying the appeal, a dated statement my
/// device signs, which proves I control the excluded identity. Nothing
/// leaves until the person sends it.
enum ExclusionAppeal {
    static func subject(bundle: Bundle = .main, locale: Locale = .current) -> String {
        String(localized: "Barking: contest my exclusion", bundle: bundle, locale: locale)
    }

    /// Room for the reasons, then the appeal on its own line, whole.
    static func body(appeal: String, bundle: Bundle = .main, locale: Locale = .current) -> String {
        [String(localized: "Why should the exclusion be lifted?", bundle: bundle, locale: locale),
         "",
         "",
         String(localized: "Leave the line below as it is: it proves this identity is yours.", bundle: bundle, locale: locale),
         appeal].joined(separator: "\n")
    }

    static func mail(appeal: String, bundle: Bundle = .main, locale: Locale = .current) -> URL {
        LegalLinks.mail(subject: subject(bundle: bundle, locale: locale),
                        body: body(appeal: appeal, bundle: bundle, locale: locale))
    }
}

extension View {
    /// No app took the e-mail (no mail app on this iPhone): the address is
    /// shown and can be copied, with the reported contact's `code` when the
    /// e-mail was a report. `then` runs once the alert is answered.
    func supportAddressAlert(isPresented: Binding<Bool>, code: String? = nil,
                             then: @escaping () -> Void = {}) -> some View {
        alert(Text("No mail app could open"), isPresented: isPresented) {
            Button("Copy") {
                UIPasteboard.general.string = [LegalLinks.supportAddress, code].compactMap { $0 }.joined(separator: "\n")
                then()
            }
            .accessibilityIdentifier("support.copy")
            Button("OK", role: .cancel) { then() }
        } message: {
            if let code {
                Text("Write to \(LegalLinks.supportAddress) and give this contact’s code: \(code)")
            } else {
                Text("Write to \(LegalLinks.supportAddress) from any mailbox.")
            }
        }
    }
}
