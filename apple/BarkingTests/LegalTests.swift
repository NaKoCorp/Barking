import SwiftUI
import XCTest
@testable import Barking
@testable import BarkingKit

/// App Review 5.1.1 and 1.2: the legal pages and the support address behind
/// the Settings rows, the terms line of Welcome, and the e-mail a report opens.
@MainActor
final class LegalTests: XCTestCase {
    private func lang(_ code: String) throws -> (bundle: Bundle, locale: Locale) {
        let path = try XCTUnwrap(Bundle.main.path(forResource: code, ofType: "lproj"))
        return (try XCTUnwrap(Bundle(path: path)), Locale(identifier: code))
    }

    private let fingerprint = "zab2-2ccf-kzfa-fsms-q7ws-a2bd-3k1x-pp0e"

    // MARK: Settings rows

    /// Privacy policy and Terms of use: the French page for French, of any
    /// region; the English one for every other language.
    func testPagesFollowTheLanguage() {
        for code in ["fr", "fr_FR", "fr_CA"] {
            let locale = Locale(identifier: code)
            XCTAssertEqual(LegalLinks.privacy(for: locale).absoluteString, "https://www.nakocorp.com/fr/confidentialite/", code)
            XCTAssertEqual(LegalLinks.terms(for: locale).absoluteString, "https://www.nakocorp.com/fr/conditions/", code)
        }
        for code in ["en", "en_FR", "en_US", "de_DE", "ja"] {
            let locale = Locale(identifier: code)
            XCTAssertEqual(LegalLinks.privacy(for: locale).absoluteString, "https://www.nakocorp.com/en/privacy/", code)
            XCTAssertEqual(LegalLinks.terms(for: locale).absoluteString, "https://www.nakocorp.com/en/terms/", code)
        }
    }

    /// Contact support: a blank e-mail to the address the row shows.
    func testSupportIsAnEmail() {
        XCTAssertEqual(LegalLinks.supportAddress, "support@nakocorp.com")
        XCTAssertEqual(LegalLinks.support.absoluteString, "mailto:support@nakocorp.com")
    }

    // MARK: Welcome

    /// The line says what going on accepts, and links the two pages in the
    /// language it is written in; each link is underlined.
    func testTermsLineLinksBothPages() throws {
        let en = try lang("en"), fr = try lang("fr")
        let expected: [(line: AttributedString, text: String, links: [String])] = [
            (WelcomeView.terms(bundle: en.bundle, locale: en.locale),
             "By continuing, you accept the Terms of use and the Privacy policy. Abusive or illegal content is not tolerated.",
             ["Terms of use": "https://www.nakocorp.com/en/terms/",
              "Privacy policy": "https://www.nakocorp.com/en/privacy/"].map { "\($0.key) \($0.value)" }.sorted()),
            (WelcomeView.terms(bundle: fr.bundle, locale: fr.locale),
             "En continuant, tu acceptes les Conditions d’utilisation et la Politique de confidentialité. Les contenus abusifs ou illégaux ne sont pas tolérés.",
             ["Conditions d’utilisation": "https://www.nakocorp.com/fr/conditions/",
              "Politique de confidentialité": "https://www.nakocorp.com/fr/confidentialite/"].map { "\($0.key) \($0.value)" }.sorted()),
        ]
        for e in expected {
            XCTAssertEqual(String(e.line.characters), e.text)
            let linked = e.line.runs.filter { $0.link != nil }
            XCTAssertEqual(linked.map { "\(String(e.line[$0.range].characters)) \($0.link!.absoluteString)" }.sorted(), e.links)
            for run in linked { XCTAssertEqual(run.underlineStyle, .single, e.text) }
            for run in e.line.runs where run.link == nil { XCTAssertNil(run.underlineStyle, e.text) }
        }
    }

    // MARK: Report

    /// The code is the whole fingerprint, grouped as on screen, with plain
    /// spaces only.
    func testReportCodeIsTheWholeFingerprint() {
        XCTAssertEqual(ContactReport.code(fingerprint), "zab2 2ccf · kzfa fsms · q7ws a2bd · 3k1x pp0e")
        XCTAssertFalse(ContactReport.code(fingerprint).contains("\u{00A0}"))
        XCTAssertEqual(ContactReport.code("a11ce0000000000000000000000000000000000000000000000000000000a11c"),
                       "a11c e000 · 0000 0000 · 0000 0000 · 0000 0000 · 0000 0000 · 0000 0000 · 0000 0000 · 0000 a11c")
    }

    /// The report: to support, with a subject, the contact's code and a line
    /// asking what happened; nothing else, and every character encoded.
    func testReportMailInEnglish() throws {
        let en = try lang("en")
        let url = ContactReport.mail(fingerprint: fingerprint, bundle: en.bundle, locale: en.locale)
        XCTAssertEqual(url.absoluteString,
                       "mailto:support@nakocorp.com?subject=Barking%3A%20report%20a%20contact"
                       + "&body=Contact%E2%80%99s%20code%3A%20zab2%202ccf%20%C2%B7%20kzfa%20fsms%20%C2%B7%20q7ws%20a2bd%20%C2%B7%203k1x%20pp0e"
                       + "%0D%0A%0D%0ADescribe%20the%20problem%20here%3A%0D%0A")
        let parts = try XCTUnwrap(URLComponents(url: url, resolvingAgainstBaseURL: false))
        XCTAssertEqual(parts.scheme, "mailto")
        XCTAssertEqual(parts.path, "support@nakocorp.com")
        XCTAssertEqual(parts.queryItems?.map(\.name), ["subject", "body"])
        XCTAssertEqual(parts.queryItems?.first?.value, "Barking: report a contact")
        XCTAssertEqual(parts.queryItems?.last?.value,
                       "Contact’s code: zab2 2ccf · kzfa fsms · q7ws a2bd · 3k1x pp0e\r\n\r\nDescribe the problem here:\r\n")
    }

    func testReportMailInFrench() throws {
        let fr = try lang("fr")
        let url = ContactReport.mail(fingerprint: fingerprint, bundle: fr.bundle, locale: fr.locale)
        let parts = try XCTUnwrap(URLComponents(url: url, resolvingAgainstBaseURL: false))
        XCTAssertEqual(parts.path, "support@nakocorp.com")
        XCTAssertEqual(parts.queryItems?.first?.value, "Barking\u{00A0}: signaler un contact")
        XCTAssertEqual(parts.queryItems?.last?.value,
                       "Code du contact\u{00A0}: zab2 2ccf · kzfa fsms · q7ws a2bd · 3k1x pp0e\r\n\r\nDécris le problème ici\u{00A0}:\r\n")
        XCTAssertNil(url.absoluteString.range(of: "[^A-Za-z0-9%:@?&=._~-]", options: .regularExpression),
                     "a character left unencoded: \(url.absoluteString)")
    }

    /// A `+`, `&`, `=` or `?` of the text stays text: none is left to be
    /// read as a space or as a second field.
    func testMailEncodesEverythingReserved() throws {
        let url = LegalLinks.mail(subject: "a+b & c=d?", body: "é #1\nfin")
        XCTAssertEqual(url.absoluteString,
                       "mailto:support@nakocorp.com?subject=a%2Bb%20%26%20c%3Dd%3F&body=%C3%A9%20%231%0D%0Afin")
        XCTAssertEqual(LegalLinks.mail(subject: "", body: "a\r\nb").absoluteString,
                       "mailto:support@nakocorp.com?subject=&body=a%0D%0Ab", "a CR LF is not doubled")
    }

    /// The request page's Report dialog names the person and says what the
    /// e-mail holds, in both languages.
    func testReportConfirmation() throws {
        let en = try lang("en"), fr = try lang("fr")
        XCTAssertEqual(RequestConfirmation.report.title(name: "“Léa”", bundle: en.bundle, locale: en.locale), "Report “Léa”?")
        XCTAssertEqual(RequestConfirmation.report.message(bundle: en.bundle, locale: en.locale),
                       "An e-mail to NakoCorp opens with this contact’s code. Nothing leaves until you send it, and your messages are not attached.")
        XCTAssertEqual(RequestConfirmation.report.title(name: "« Léa »", bundle: fr.bundle, locale: fr.locale), "Signaler « Léa »\u{202F}?")
        XCTAssertEqual(RequestConfirmation.report.message(bundle: fr.bundle, locale: fr.locale),
                       "Un e-mail à NakoCorp s’ouvre avec le code de ce contact. Rien ne part tant que tu ne l’envoies pas, et tes messages ne sont pas joints.")
    }

    // MARK: French

    func testEveryNewStringHasFrench() throws {
        let path = try XCTUnwrap(Bundle.main.path(forResource: "Localizable", ofType: "strings", inDirectory: nil,
                                                  forLocalization: "fr"))
        let fr = try XCTUnwrap(NSDictionary(contentsOfFile: path))
        let expected: [String: String] = [
            "Privacy policy": "Politique de confidentialité",
            "What Barking and NakoCorp can and cannot see": "Ce que Barking et NakoCorp peuvent voir ou non",
            "Terms of use": "Conditions d’utilisation",
            "What you accepted by using Barking": "Ce que tu as accepté en utilisant Barking",
            "Contact support": "Contacter le support",
            "No mail app could open": "Aucune app de mail n’a pu s’ouvrir",
            "Write to %@ from any mailbox.": "Écris à %@ depuis n’importe quelle boîte mail.",
            "Write to %@ and give this contact’s code: %@": "Écris à %1$@ en donnant le code de ce contact\u{00A0}: %2$@",
            "Report this contact": "Signaler ce contact",
            "Report": "Signaler",
            "Report and block": "Signaler et bloquer",
            "Report %@?": "Signaler %@\u{202F}?",
            "Opens an e-mail to NakoCorp with this contact’s code. Your messages are not attached.":
                "Ouvre un e-mail à NakoCorp avec le code de ce contact. Tes messages ne sont pas joints.",
        ]
        for (key, value) in expected {
            XCTAssertEqual(fr[key] as? String, value, key)
        }
    }

    // MARK: Contesting an exclusion (anti-abuse spec §6.7)

    /// The appeal goes whole on its own line, after room for the reasons,
    /// in both languages.
    func testAppealMail() throws {
        let en = try lang("en"), fr = try lang("fr")
        let appeal = "barking-appeal1:AbC-_9"
        let url = ExclusionAppeal.mail(appeal: appeal, bundle: en.bundle, locale: en.locale)
        let parts = try XCTUnwrap(URLComponents(url: url, resolvingAgainstBaseURL: false))
        XCTAssertEqual(parts.path, "support@nakocorp.com")
        XCTAssertEqual(parts.queryItems?.first?.value, "Barking: contest my exclusion")
        XCTAssertEqual(parts.queryItems?.last?.value,
                       "Why should the exclusion be lifted?\r\n\r\n\r\nLeave the line below as it is: it proves this identity is yours.\r\n"
                       + appeal)
        let frURL = ExclusionAppeal.mail(appeal: appeal, bundle: fr.bundle, locale: fr.locale)
        let frParts = try XCTUnwrap(URLComponents(url: frURL, resolvingAgainstBaseURL: false))
        XCTAssertEqual(frParts.queryItems?.first?.value, "Barking\u{00A0}: contester mon exclusion")
        XCTAssertTrue(frParts.queryItems?.last?.value?.hasSuffix("\r\n" + appeal) == true)
    }

    // MARK: Renew my card, preparing the identity (anti-abuse spec §7.2, §7.3)

    /// The renewal: once per tap, "renewed" after, "failed" on an error;
    /// the warning in both languages.
    func testRenewCard() async throws {
        let d = FakeDevice()
        let m = RenewCardModel(core: CoreService(device: d, runner: DirectRunner()))
        await m.renew()
        XCTAssertEqual(d.renewals, 1)
        XCTAssertTrue(m.renewed)
        XCTAssertFalse(m.failed)
        d.renewError = .Locked
        await m.renew()
        XCTAssertTrue(m.failed)
        XCTAssertEqual(d.renewals, 1)
        let en = try lang("en"), fr = try lang("fr")
        XCTAssertEqual(RenewCardModel.warning(bundle: en.bundle, locale: en.locale),
                       "Whoever saw your card can no longer send you invitations. The QR codes and links you already shared stop working. Your contacts get the new card.")
        XCTAssertEqual(RenewCardModel.warning(bundle: fr.bundle, locale: fr.locale),
                       "Qui a vu ta carte ne pourra plus t’envoyer d’invitation. Les QR codes et les liens déjà partagés cessent de fonctionner. Tes contacts reçoivent la nouvelle carte.")
    }

    /// The progress against the search's average, held under the end; none
    /// before the first slice, whole once ready.
    func testStampFraction() {
        XCTAssertEqual(StampWatch.fraction(nil), 0)
        XCTAssertEqual(StampWatch.fraction(StampProgress(ready: false, found: false, evaluated: 30, expected: 100)), 0.3,
                       accuracy: 1e-9)
        XCTAssertEqual(StampWatch.fraction(StampProgress(ready: false, found: false, evaluated: 400, expected: 100)), 0.95)
        XCTAssertEqual(StampWatch.fraction(StampProgress(ready: false, found: false, evaluated: 5, expected: 0)), 0)
        XCTAssertEqual(StampWatch.fraction(StampProgress(ready: true, found: true, evaluated: 0, expected: 0)), 1)
    }

    /// The banner follows the slices, and goes once the stamp is found.
    func testStampWatchFollowsTheSlices() async throws {
        let d = FakeDevice()
        let pending = StampProgress(ready: false, found: false, evaluated: 10, expected: 100)
        d.stampSlices = [pending, StampProgress(ready: true, found: true, evaluated: 0, expected: 0)]
        let core = CoreService(device: d, runner: DirectRunner())
        let w = StampWatch(core: core)
        XCTAssertFalse(w.preparing, "nothing before the first slice")
        let watching = Task { await w.watch() }
        defer { watching.cancel() }
        try await Task.sleep(for: .milliseconds(50))
        await core.prepareStamp()
        for _ in 0..<50 where w.progress?.ready != true { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertEqual(w.progress?.ready, true)
        XCTAssertFalse(w.preparing)
    }
}
