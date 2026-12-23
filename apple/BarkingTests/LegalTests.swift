import CryptoKit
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

    // MARK: Identity excluded screen (anti-abuse spec §6.6)

    /// The screen opens by itself once per exclusion: seen, it waits for a
    /// new one (another `since`, after a lift), and never when not excluded.
    func testExclusionScreenOpensOncePerExclusion() async throws {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "ExclusionWatchTests"))
        defaults.removePersistentDomain(forName: "ExclusionWatchTests")
        let d = FakeDevice()
        let core = CoreService(device: d, runner: DirectRunner())
        let w = ExclusionWatch(core: core, defaults: defaults)
        await w.load()
        XCTAssertFalse(w.unseen, "not excluded")
        d.moderation = ModerationStatus(issuedAt: 1, expiresAt: 2, exclusions: 1, stale: false,
                                        identityExcluded: true, identityExcludedSince: "2026-12-11")
        await w.load()
        XCTAssertEqual(w.since, "2026-12-11")
        XCTAssertTrue(w.unseen)
        w.markSeen()
        XCTAssertFalse(w.unseen)
        d.moderation = ModerationStatus(issuedAt: 3, expiresAt: 4, exclusions: 1, stale: false,
                                        identityExcluded: true, identityExcludedSince: "2026-12-20")
        await w.load()
        XCTAssertTrue(w.unseen, "a new exclusion opens it again")
    }

    /// The day under the title, in words and in the app's language.
    func testExcludedDayInWords() {
        XCTAssertEqual(ConversationModel.excludedDay("2026-12-11", locale: Locale(identifier: "fr_FR")), "11 décembre 2026")
        XCTAssertEqual(ConversationModel.excludedDay("2026-12-11", locale: Locale(identifier: "en_US")), "December 11, 2026")
    }

    /// The moderation page in the app's language.
    func testModerationLink() {
        XCTAssertEqual(LegalLinks.moderation(for: Locale(identifier: "fr_FR")).absoluteString,
                       "https://www.nakocorp.com/fr/moderation/")
        XCTAssertEqual(LegalLinks.moderation(for: Locale(identifier: "en_US")).absoluteString,
                       "https://www.nakocorp.com/en/moderation/")
    }

    // MARK: Report sheet (anti-abuse spec §5.1)

    private func reportable() -> [ReportableMessage] {
        [ReportableMessage(id: 1, at: 100, sentAt: 90, text: "first", emojis: [], attachments: []),
         ReportableMessage(id: 2, at: 200, sentAt: 190, text: nil, emojis: [],
                           attachments: [ReportAttachment(kind: 5, mime: "image/jpeg", size: 2_411_725,
                                                          durationMs: nil, fileName: nil)]),
         ReportableMessage(id: 3, at: 300, sentAt: 290, text: "third", emojis: [], attachments: [])]
    }

    /// None chosen at first; a tap chooses, a second unchooses; an id that
    /// is not offered is ignored; the chosen keep the conversation's order.
    func testReportSelection() async {
        let d = FakeDevice()
        d.reportable = ["sam": reportable()]
        let m = ReportModel(target: .contact(fingerprint: "sam"), core: CoreService(device: d, runner: DirectRunner()),
                            key: Data(repeating: 1, count: 1216))
        await m.load()
        XCTAssertEqual(m.messages.count, 3)
        XCTAssertTrue(m.selection.isEmpty, "none chosen by default")
        m.toggle(3); m.toggle(1); m.toggle(99)
        XCTAssertEqual(m.chosen.map(\.id), [1, 3])
        m.toggle(1)
        XCTAssertEqual(m.chosen.map(\.id), [3])
    }

    /// The reason opens the next step, the consent the last; a request has
    /// no message step; the file carries the chosen ids and the reason.
    func testReportStepsAndBuild() async {
        let d = FakeDevice()
        d.reportable = ["sam": reportable()]
        let core = CoreService(device: d, runner: DirectRunner())
        let m = ReportModel(target: .contact(fingerprint: "sam"), core: core, key: Data(repeating: 1, count: 1216))
        await m.load()
        XCTAssertFalse(m.canContinue)
        m.next()
        XCTAssertEqual(m.step, .reason, "no reason, no next step")
        m.category = .harassment
        m.next()
        XCTAssertEqual(m.step, .messages)
        XCTAssertEqual(m.position.index, 2)
        m.toggle(2)
        m.next()
        XCTAssertEqual(m.step, .recap)
        XCTAssertFalse(m.canContinue, "the consent gates the e-mail")
        let none = await m.build()
        XCTAssertNil(none)
        XCTAssertTrue(d.builtReports.isEmpty, "nothing built before the consent")
        m.consent = true
        let file = await m.build()
        XCTAssertEqual(file?.name, "signalement.barkingreport")
        XCTAssertEqual(d.builtReports.first?.1, [2])
        XCTAssertEqual(d.builtReports.first?.2, .harassment)
        XCTAssertTrue(m.back())
        XCTAssertEqual(m.step, .messages)

        let r = ReportModel(target: .request(fingerprint: "zab2"), core: core, key: Data(repeating: 1, count: 1216))
        XCTAssertEqual(r.steps, [.reason, .recap])
        r.category = .spam
        r.next()
        XCTAssertEqual(r.step, .recap)
        r.consent = true
        _ = await r.build()
        XCTAssertEqual(d.builtReports.last?.0, "zab2")
        XCTAssertEqual(d.builtReports.last?.3, true)
    }

    /// The recap lists what the file carries; the e-mail's body says the
    /// code and the reason; an attachment is described, never attached.
    func testReportRecapAndMail() async throws {
        let en = try lang("en"), fr = try lang("fr")
        let d = FakeDevice()
        d.reportable = [fingerprint: reportable()]
        let m = ReportModel(target: .contact(fingerprint: fingerprint), core: CoreService(device: d, runner: DirectRunner()),
                            key: Data(repeating: 1, count: 1216))
        await m.load()
        m.category = .harassment
        m.toggle(1)
        let recap = m.recap(bundle: en.bundle, locale: en.locale)
        XCTAssertEqual(recap.first, "Their code: zab2 2ccf · kzfa fsms · q7ws a2bd · 3k1x pp0e")
        XCTAssertEqual(recap.last, "1 message in clear, with its date")
        XCTAssertTrue(recap.contains { $0.hasPrefix("Your code: ") })
        m.toggle(3)
        XCTAssertEqual(m.recap(bundle: fr.bundle, locale: fr.locale).last, "2 messages en clair, avec leurs dates")
        // Each line says what it is with an icon of its own, never one repeated.
        let icons = m.recapLines(bundle: en.bundle, locale: en.locale).map(\.icon)
        XCTAssertEqual(Set(icons).count, icons.count, "\(icons)")
        for icon in icons { XCTAssertNotNil(UIImage.pixel(icon), icon) }
        XCTAssertEqual(m.mailBody(bundle: en.bundle, locale: en.locale),
                       "Contact’s code: zab2 2ccf · kzfa fsms · q7ws a2bd · 3k1x pp0e\nReason: Harassment or threats\n\nDescribe the problem here:\n")
        let photo = ReportAttachment(kind: 5, mime: "image/jpeg", size: 2_411_725, durationMs: nil, fileName: nil)
        XCTAssertEqual(ReportModel.attachmentLine(photo, bundle: en.bundle, locale: en.locale), "Photo · 2.3 MB · not attached")
        XCTAssertEqual(ReportModel.attachmentLine(photo, bundle: fr.bundle, locale: fr.locale), "Photo · 2,3 Mo · non jointe")
        let gif = ReportAttachment(kind: 1, mime: "", size: 0, durationMs: nil, fileName: nil)
        XCTAssertEqual(ReportModel.attachmentLine(gif, bundle: en.bundle, locale: en.locale), "GIF · not attached")
    }

    /// The pinned key: 1216 bytes in hex, or nothing (the plain e-mail).
    func testModerationKey() {
        let hex = String(repeating: "aB", count: 1216)
        XCTAssertEqual(ModerationKey.current(info: ["BarkingModerationPublic": hex], arguments: [])?.count, 1216)
        XCTAssertNil(ModerationKey.current(info: ["BarkingModerationPublic": ""], arguments: []))
        XCTAssertNil(ModerationKey.current(info: ["BarkingModerationPublic": String(repeating: "ab", count: 32)], arguments: []))
        XCTAssertNil(ModerationKey.current(info: ["BarkingModerationPublic": String(repeating: "zz", count: 1216)], arguments: []))
        XCTAssertNil(ModerationKey.current(info: [:], arguments: []))
        // UI tests see the plain e-mail whatever Local.xcconfig holds, unless they ask for the sheet.
        XCTAssertNil(ModerationKey.current(info: ["BarkingModerationPublic": hex], arguments: ["-BarkingUITestReset"]))
        XCTAssertEqual(ModerationKey.current(info: [:], arguments: ["-BarkingUITestModerationKey"])?.count, 1216)
    }

    /// Every build carries NakoCorp's key (Configs/Moderation.xcconfig), CI
    /// and store builds included: the report sheet seals. Its id is the one
    /// docs/en/security/index.md publishes.
    func testBuildCarriesTheModerationKey() throws {
        let key = try XCTUnwrap(ModerationKey.current(info: Bundle.main.infoDictionary ?? [:], arguments: []))
        let id = SHA256.hash(data: key).prefix(8).map { String(format: "%02x", $0) }.joined()
        XCTAssertEqual(id, "69f70909cf6ecbdc", "BARKING_MODERATION_PUBLIC overridden in apple/Local.xcconfig?")
    }
}
