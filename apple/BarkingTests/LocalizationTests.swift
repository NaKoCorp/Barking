import XCTest
@testable import Barking
@testable import BarkingKit

final class LocalizationTests: XCTestCase {
    private func table(_ lang: String, _ name: String = "Localizable", _ type: String = "strings") -> NSDictionary? {
        Bundle.main.path(forResource: name, ofType: type, inDirectory: nil, forLocalization: lang)
            .flatMap { NSDictionary(contentsOfFile: $0) }
    }

    func testEveryKeyHasFrench() throws {
        let fr = try XCTUnwrap(table("fr"))
        XCTAssertGreaterThanOrEqual(fr.count, 170)
        for (k, v) in fr {
            XCTAssertFalse((v as? String ?? "").isEmpty, "empty French value for \(k)")
        }
        for key in ["Create my identity", "Chats", "The numbers match", "Link a new device", "Sync now",
                    "This is not a Barking card", "✓ verified · safety code matched", "Make admin",
                    "Transfer pending", "This device was removed from your account", "Reset this device",
                    "Disconnect this device", "Remove %@", "Handing over to %@…",
                    "Everything on this iPhone will be erased. Your contacts will not be told. To get your identity back, you will need the 24-word phrase.",
                    "The handover to %@ did not finish. Nothing was erased: this device is still your admin.",
                    "Your message history doesn’t come back. Your contacts do if you had turned on their backup.",
                    "Your backup was found but couldn’t be opened. Try again later.",
                    "Looking for your backup on the nodes…", "Continue without",
                    "Internet relay · %@", "%@'s phone", "Path not recorded",
                    "a sealed packet of %@ for a mailbox that changes every day. Not the sender, not the text. The IP address of whoever deposited it."] {
            XCTAssertNotNil(fr[key], "missing French for \(key)")
        }
        XCTAssertNil(fr["Contacts and history are not restored"], "the old banner key is gone")
        // R47: no phrase export outside onboarding, where the backup is off.
        XCTAssertNil(fr["Your contacts backup is also encrypted with your phrase"], "the phrase-export line is gone")
    }

    /// Every key the core can log (`logKeys()`) and every arg token has an
    /// English and a French text (in Log.strings, or Log.stringsdict for a
    /// plural), with the same placeholders.
    func testEveryLogKeyHasBothLanguages() throws {
        let keys = logKeys() + logArgTokens().map { "log.arg.\($0)" }
        XCTAssertGreaterThanOrEqual(logKeys().count, 26)
        XCTAssertGreaterThanOrEqual(logArgTokens().count, 31)
        let placeholders = { (s: String) in
            s.matches(of: /%(\d)\$@/).map { String($0.output.1) }.sorted()
        }
        var texts: [String: [String: String]] = [:]
        for lang in ["en", "fr"] {
            let strings = try XCTUnwrap(table(lang, "Log"))
            let plurals = table(lang, "Log", "stringsdict")
            for key in keys {
                var text = strings[key] as? String ?? ""
                if text.isEmpty, let rule = (plurals?[key] as? NSDictionary)?["count"] as? NSDictionary {
                    XCTAssertNotNil(rule["one"], "\(lang) \(key) one")
                    text = rule["other"] as? String ?? ""
                }
                XCTAssertFalse(text.isEmpty, "no \(lang) text for \(key)")
                texts[key, default: [:]][lang] = text
            }
        }
        for (key, t) in texts {
            XCTAssertEqual(placeholders(t["en"] ?? ""), placeholders(t["fr"] ?? ""), "placeholders of \(key)")
        }
    }

    func testTransparencyStringsInFrench() throws {
        let fr = try XCTUnwrap(table("fr"))
        for key in ["Transparency", "Everything", "Keys and devices", "Change the lock",
                    "Keys and devices: key changes, devices added or removed, unreadable messages. These are the events to watch first.", "Where my data is", "Devices",
                    "Database key protected by the Secure Enclave", "Database key protected by the keychain only",
                    "Nothing yet", "Today", "Yesterday", "Wrapped by a key that never leaves this iPhone's chip.",
                    "Kept in the keychain, without the Secure Enclave.",
                    "Your contacts and messages are kept here, encrypted with SQLCipher.",
                    "Tap to show the whole text"] {
            XCTAssertNotNil(fr[key], "missing French for \(key)")
        }
    }

    /// Transparency › Wake-ups (spec iOS push §5.7) has French and a plural.
    func testWakeUpsStringsInFrench() throws {
        let fr = try XCTUnwrap(table("fr"))
        for key in ["Wake-ups", "State", "Subscribed nodes", "Who sees what", "Last wake handled", "Never", "On",
                    "Waiting for Apple's token", "Unavailable", "until %@", "messages", "receipts",
                    "Off: instant notifications are turned off",
                    "Off: notifications are not allowed on this iPhone", "Off: no wake-up relay in this build",
                    "None of them sees the sender or the content."] {
            XCTAssertNotNil(fr[key], "missing French for \(key)")
        }
        for lang in ["en", "fr"] {
            let rule = (try XCTUnwrap(table(lang, "Localizable", "stringsdict"))["%lld mailboxes"] as? NSDictionary)?["n"] as? NSDictionary
            XCTAssertNotNil(rule?["one"], lang)
            XCTAssertNotNil(rule?["other"], lang)
        }
    }

    func testPluralsInBothLanguages() throws {
        for lang in ["en", "fr"] {
            let d = try XCTUnwrap(table(lang, "Localizable", "stringsdict"), lang)
            for key in ["%lld packets pending", "%lld unread", "%lld of 8 devices", "Internet · %lld relays"] {
                let rule = (d[key] as? NSDictionary)?["n"] as? NSDictionary
                XCTAssertNotNil(rule?["one"], "\(lang) \(key)")
                XCTAssertNotNil(rule?["other"], "\(lang) \(key)")
            }
        }
    }

    /// Final review 6: logged before the new list leaves, the removal cannot
    /// say the contacts already stopped encrypting for the device.
    func testDeviceRemovedSaysOnceTheyReceiveTheList() throws {
        let en = try XCTUnwrap(table("en", "Log")?["log.device_removed"] as? String)
        let fr = try XCTUnwrap(table("fr", "Log")?["log.device_removed"] as? String)
        XCTAssertTrue(en.contains("will no longer encrypt anything for it once they receive the new device list"), en)
        XCTAssertTrue(fr.contains("ne chiffreront plus rien pour lui dès qu’ils auront reçu la nouvelle liste d’appareils"), fr)
    }

    /// Final review 8, 9: new texts have French.
    func testFinalReviewStringsInFrench() throws {
        let fr = try XCTUnwrap(table("fr"))
        for key in ["Barking could not finish erasing. Try again.", "Disconnect %@?"] {
            XCTAssertNotNil(fr[key], "missing French for \(key)")
        }
    }

    /// UI review B2: every new form text has French, and the strings the
    /// forms dropped are gone.
    func testFormStringsInFrench() throws {
        let fr = try XCTUnwrap(table("fr"))
        for key in ["Type your name to continue.", "Name this device to continue.", "Your name",
                    "Shown on your other devices, and to your contacts in your card.", "Recovery phrase",
                    "Suggested password", "Type my own password", "Hidden", "Show", "Hide", "Copied", "Paste",
                    "too weak", "strong", "Password strength", "strong, accepted", "too weak, not accepted",
                    "Edit", "Save", "Saved", "Not saved. Try again.", "Show larger",
                    "My QR code. A contact scans it to add you.",
                    "After adding, compare the safety code with %@ to be sure it is them.",
                    "The camera is not available. Linking needs it to scan your other device's code.",
                    "Address", "Lock after", "Immediately"] {
            XCTAssertNotNil(fr[key], "missing French for \(key)")
        }
        XCTAssertEqual(fr["Type your name to continue."] as? String, "Indiquez votre nom pour continuer.")
        // Fix round 1: the PDF reason, the alias failure, natural French for the footer.
        XCTAssertEqual(fr["Choose a password to continue."] as? String, "Choisissez un mot de passe pour continuer.")
        XCTAssertEqual(fr["Shown on your other devices, and to your contacts in your card."] as? String,
                       "Affiché sur vos autres appareils, et transmis à vos contacts dans votre carte.")
        for unused in ["how your messages travel", "weak", "fair", "Your name, as contacts see it"] {
            XCTAssertNil(fr[unused], "unused French string \(unused)")
        }
    }

    /// UI review B3: the safety-code flow, the danger zones and the hold.
    func testSafetyStringsInFrench() throws {
        let fr = try XCTUnwrap(table("fr"))
        for key in ["Verify", "Verified", "The numbers do not match",
                    "Don't send anything sensitive yet. Compare again in person or on a call you trust.",
                    "The history is kept.", "Asks for confirmation first."] {
            XCTAssertNotNil(fr[key], "missing French for \(key)")
        }
        // Review B3 #10: a section label, not a command.
        XCTAssertEqual(fr["Verify"] as? String, "Vérification")
        XCTAssertEqual(fr["Don't send anything sensitive yet. Compare again in person or on a call you trust."] as? String,
                       "N’envoyez encore rien de sensible. Comparez à nouveau en personne ou lors d’un appel de confiance.")
        // The mismatch is a sheet now, and the verified banner has no Undo.
        for unused in ["Do not trust this contact until you meet", "✓ Contact marked as verified"] {
            XCTAssertNil(fr[unused], "unused French string \(unused)")
        }
    }

    /// Blocking a contact: every string of the flow lands in French.
    func testBlockStringsInFrench() throws {
        let fr = try XCTUnwrap(table("fr"))
        for key in ["Block this contact", "Block %@?", "Block", "Blocked contacts", "Unblock", "Unblock %@",
                    "No blocked contacts",
                    "You blocked this person. Unblock them in Settings › Blocked contacts first."] {
            XCTAssertNotNil(fr[key], "missing French for \(key)")
        }
        XCTAssertEqual(fr["Blocked contacts"] as? String, "Contacts bloqués")
    }

    /// Contact requests in the chats and the Invitations screen (Copie table).
    func testInvitationsListStrings() throws {
        let fr = try XCTUnwrap(table("fr"))
        let expected = ["Invitation": "Invitation", "Invitations": "Invitations", "Hidden (invitations)": "Masquées",
                        "Hide": "Masquer", "Show": "Afficher", "Invitation received %@": "Invitation reçue %@",
                        "Invitation resent · %@": "Invitation renvoyée · %@", "No invitations": "Aucune invitation"]
        for (key, value) in expected {
            XCTAssertEqual(fr[key] as? String, value, key)
        }
        // The password field keeps its own "Hidden".
        XCTAssertEqual(fr["Hidden"] as? String, "Masqué")
        XCTAssertEqual(table("en")?["Hidden (invitations)"] as? String, "Hidden")
        for lang in ["en", "fr"] {
            let d = try XCTUnwrap(table(lang, "Localizable", "stringsdict"), lang)
            for key in ["%lld invitations", "%lld messages waiting", "%lld new"] {
                let rule = (d[key] as? NSDictionary)?["n"] as? NSDictionary
                XCTAssertNotNil(rule?["one"], "\(lang) \(key)")
                XCTAssertNotNil(rule?["other"], "\(lang) \(key)")
            }
        }
    }

    /// The request page (Copie table), with the keys it reuses.
    func testRequestPageStrings() throws {
        let fr = try XCTUnwrap(table("fr"))
        let expected = [
            "Show in the list": "Afficher dans la liste",
            "Introduces themselves as %@. This name is not verified.": "Se présente comme %@. Ce nom n’est pas vérifié.",
            "Same name as one of your contacts": "Même nom qu’un de tes contacts",
            "Safety code": "Code de sécurité",
            "Compare it aloud with the person before you accept.":
                "Compare-le de vive voix avec la personne avant d’accepter.",
            "History": "Historique", "Alias (optional)": "Alias (facultatif)", "Accept": "Accepter",
            "Refuse": "Refuser", "Block": "Bloquer", "Hide": "Masquer", "Invitation": "Invitation",
            "Nothing is sent. A new invitation brings it back.":
                "Rien n’est envoyé. Une nouvelle invitation la fera revenir.",
            "Their invitations and messages are dropped. They are not told.":
                "Ses invitations et ses messages sont ignorés. Cette personne n’est pas prévenue.",
            "This alias is already used": "Cet alias est déjà pris",
        ]
        for (key, value) in expected {
            XCTAssertEqual(fr[key] as? String, value, key)
        }
        let waiting = "%lld messages waiting. You can read them once you accept."
        for lang in ["en", "fr"] {
            let d = try XCTUnwrap(table(lang, "Localizable", "stringsdict"), lang)
            let rule = (d[waiting] as? NSDictionary)?["n"] as? NSDictionary
            XCTAssertNotNil(rule?["one"], "\(lang) \(waiting)")
            XCTAssertNotNil(rule?["other"], "\(lang) \(waiting)")
        }
        let french = try XCTUnwrap(Bundle.main.path(forResource: "fr", ofType: "lproj").flatMap(Bundle.init(path:)))
        XCTAssertEqual(String(localized: "\(2) messages waiting. You can read them once you accept.", bundle: french),
                       "2 messages en attente. Tu pourras les lire après avoir accepté.")
    }

    /// The invitation sent when adding a contact (Copie table, design decision 5).
    func testAddInvitationStrings() throws {
        let fr = try XCTUnwrap(table("fr"))
        let expected = [
            "Send an invitation": "Envoyer une invitation",
            "Your card goes, encrypted, to their devices. Without it, they see your messages only after adding you.":
                "Ta carte part chiffrée vers ses appareils. Sans invitation, cette personne ne verra tes messages qu’après t’avoir ajouté.",
            "Your card is too large for an invitation": "Ta carte est trop grande pour une invitation",
            "Show them your code instead.": "Montre-lui ton code à la place.",
            "Show my code": "Montrer mon code",
            "Opens your code.": "Ouvre ton code.",
            "The invitation was not sent": "L’invitation n’est pas partie",
        ]
        for (key, value) in expected {
            XCTAssertEqual(fr[key] as? String, value, key)
        }
    }

    /// The invitation on the contact page (Copie table, design decision 6).
    func testContactInvitationStrings() throws {
        let fr = try XCTUnwrap(table("fr"))
        let expected = [
            "Invitation": "Invitation",
            "Invitation sent · %@": "Invitation envoyée · %@",
            "No answer · sent %@": "Sans réponse · envoyée %@",
            "Accepted": "Acceptée",
            "Resend the invitation": "Renvoyer l’invitation",
            "Not sent. Try again in a moment.": "Non envoyé. Réessaie dans un instant.",
        ]
        for (key, value) in expected {
            XCTAssertEqual(fr[key] as? String, value, key)
        }
        for lang in ["en", "fr"] {
            let d = try XCTUnwrap(table(lang, "Localizable", "stringsdict"), lang)
            let rule = (d["Possible in %lld h"] as? NSDictionary)?["n"] as? NSDictionary
            XCTAssertNotNil(rule?["one"], lang)
            XCTAssertNotNil(rule?["other"], lang)
        }
        let french = try XCTUnwrap(Bundle.main.path(forResource: "fr", ofType: "lproj").flatMap(Bundle.init(path:)))
        XCTAssertEqual(String(localized: "Possible in \(5) h", bundle: french), "Possible dans 5 h")
    }

    /// The invitations setting and the changed-device line (Copie table,
    /// design decisions 7 and 8).
    func testInvitesSettingAndDeviceChangeStrings() throws {
        let fr = try XCTUnwrap(table("fr"))
        let expected = [
            "Notify invitations": "Notifier les invitations",
            "Off, an invitation still arrives in your list.": "Coupé, une invitation arrive quand même dans ta liste.",
            "%@ changed device · %@": "%1$@ a changé d’appareil · %2$@",
        ]
        for (key, value) in expected {
            XCTAssertEqual(fr[key] as? String, value, key)
        }
        let french = try XCTUnwrap(Bundle.main.path(forResource: "fr", ofType: "lproj").flatMap(Bundle.init(path:)))
        let name = "Léa", ago = "il y a 2 j"
        XCTAssertEqual(String(localized: "\(name) changed device · \(ago)", bundle: french),
                       "Léa a changé d’appareil · il y a 2 j")
    }

    /// The invitation notification texts (BarkingKit, read by the extension)
    /// exist in English and French, with their one placeholder.
    func testInvitationNotificationStrings() throws {
        let kit = Bundle(for: NotificationContent.Marker.self)
        for lang in ["en", "fr"] {
            let path = try XCTUnwrap(kit.path(forResource: "Localizable", ofType: "strings", inDirectory: nil,
                                              forLocalization: lang))
            let t = try XCTUnwrap(NSDictionary(contentsOfFile: path))
            for key in ["INVITE_NEW", "INVITE_RESENT", "INVITE_GENERIC"] {
                XCTAssertNotNil(t[key], "missing \(lang) for \(key)")
            }
            XCTAssertTrue((t["INVITE_NEW"] as? String ?? "").contains("%@"))
            XCTAssertTrue((t["INVITE_RESENT"] as? String ?? "").contains("%@"))
        }
    }

    /// UI review B4: messaging and status strings land in both languages.
    func testMessagingStringsInFrench() throws {
        let fr = try XCTUnwrap(table("fr"))
        let frPlurals = try XCTUnwrap(table("fr", "Localizable", "stringsdict"))
        let enPlurals = try XCTUnwrap(table("en", "Localizable", "stringsdict"))
        for key in ["Pick one word per row.", "See the 24 words again", "Word %lld", "Recover (%lld/24)",
                    "Word %lld is not in the word list.", "Check now",
                    "Opens the 3-word check.", "Check three words while you still have your copy.",
                    "Opens the safety code.", "verified", "not verified", "Unreachable · nothing is lost",
                    "Checking…", "Up to date", "Still unreachable · nothing waits", "%lld KB", "expires %@"] where fr[key] == nil {
            XCTFail("missing French for \(key)")
        }
        for key in ["Still unreachable · %lld packets wait", "Sent %lld packets", "%lld messages received"] {
            XCTAssertNotNil(frPlurals[key], "missing French plural for \(key)")
            XCTAssertNotNil(enPlurals[key], "missing English plural for \(key)")
        }
        XCTAssertEqual(fr["%lld KB"] as? String, "%lld Ko")
        for unused in ["Word no. %lld", "Check three words before you close the app.", "Unreachable", "word", "Recover"] {
            XCTAssertNil(fr[unused], "unused French string \(unused)")
        }
    }

    /// Every journal title exists in English and French (Log.strings).
    func testEveryLogTitleHasBothLanguages() throws {
        for lang in ["en", "fr"] {
            let strings = try XCTUnwrap(table(lang, "Log"))
            for key in logKeys() where key != "log.packet_sealed" {
                XCTAssertNotNil(strings["log.title.\(key.dropFirst(4))"], "\(lang) title of \(key)")
            }
            for variant in ["intro_mailbox", "daily_mailbox"] {
                XCTAssertNotNil(strings["log.title.packet_sealed.\(variant)"], "\(lang) packet title \(variant)")
            }
            XCTAssertNotNil(strings["log.body.packet_sealed"], "\(lang) packet body")
        }
    }

    /// Review B4 fix round: the paste lines, the wording nits, and no key
    /// written twice in the French table (a later edit to one copy would
    /// be shadowed by the other).
    func testFixRoundStringsInFrench() throws {
        let fr = try XCTUnwrap(table("fr"))
        let frPlurals = try XCTUnwrap(table("fr", "Localizable", "stringsdict"))
        let enPlurals = try XCTUnwrap(table("en", "Localizable", "stringsdict"))
        for key in ["The clipboard holds no words.", "Pasted. The clipboard was cleared.", "Pasted."] {
            XCTAssertNotNil(fr[key], "missing French for \(key)")
        }
        let found = "Found %lld words; 24 are needed. The clipboard was cleared."
        XCTAssertNotNil(frPlurals[found])
        XCTAssertNotNil(enPlurals[found])
        XCTAssertEqual(fr["Still unreachable · nothing waits"] as? String, "Toujours injoignable · rien en attente")
        for lang in ["en", "fr"] {
            let log = try XCTUnwrap(table(lang, "Log"))
            XCTAssertEqual(log["log.title.seal_skipped"] as? String,
                           lang == "en" ? "Not encrypted for a device of %1$@" : "Non chiffré pour un appareil de %1$@")
        }
        // The bundle's copy is compiled; read the keys from the source.
        let source = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Barking/fr.lproj/Localizable.strings")
        let text = try String(contentsOf: source, encoding: .utf8)
        let keys = text.split(separator: "\n").compactMap { line -> String? in
            guard line.hasPrefix("\""), let end = line.dropFirst().firstIndex(of: "\"") else { return nil }
            return String(line[line.index(after: line.startIndex)..<end])
        }
        let dupes = Dictionary(grouping: keys, by: { $0 }).filter { $0.value.count > 1 }.keys
        XCTAssertTrue(dupes.isEmpty, "French keys written twice: \(dupes.sorted())")
    }

    /// UI review B5: no em-dash in any user-facing text (U-39), the words
    /// left on Recover as a plural (one and other, EN and FR), and the new
    /// link-sheet and paste lines in French.
    func testPolishStrings() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
        for lang in ["en", "fr"] {
            for name in ["Localizable", "Log"] {
                for type in ["strings", "stringsdict"] {
                    guard let t = table(lang, name, type) else { continue }
                    let text = "\(t)"
                    XCTAssertFalse(text.contains("—"), "em-dash in \(lang) \(name).\(type)")
                }
            }
        }
        // String literals in the app's Swift code (comments may keep theirs).
        let files = FileManager.default.enumerator(at: root.appendingPathComponent("Barking"), includingPropertiesForKeys: nil)?
            .compactMap { $0 as? URL }.filter { $0.pathExtension == "swift" } ?? []
        XCTAssertGreaterThan(files.count, 40)
        for file in files {
            let lines = try String(contentsOf: file, encoding: .utf8).split(separator: "\n")
            for line in lines {
                let code = line.components(separatedBy: "//").first ?? ""
                XCTAssertFalse(code.contains("—"), "em-dash in \(file.lastPathComponent): \(line)")
            }
        }
        for lang in ["en", "fr"] {
            let plurals = try XCTUnwrap(table(lang, "Localizable", "stringsdict"))
            let rule = try XCTUnwrap((plurals["%lld words left to fill in."] as? NSDictionary)?["n"] as? NSDictionary, lang)
            XCTAssertEqual(rule["one"] as? String, lang == "en" ? "%lld word left to fill in." : "Encore %lld mot à saisir.")
            XCTAssertEqual(rule["other"] as? String, lang == "en" ? "%lld words left to fill in." : "Encore %lld mots à saisir.")
            let found = try XCTUnwrap((plurals["Found %lld words; 24 are needed."] as? NSDictionary)?["n"] as? NSDictionary, lang)
            XCTAssertNotNil(found["one"])
        }
        let fr = try XCTUnwrap(table("fr"))
        XCTAssertNil(fr["Words left to fill in: %lld."], "the old reason is gone")
        XCTAssertNil(fr["The clipboard holds no text."], "the old paste line is gone")
        for unused in ["⚠︎ not sent, tap to retry", "queued", "not sent"] {
            XCTAssertNil(fr[unused], "unused French string \(unused)")
        }
        XCTAssertEqual(fr["Link this device"] as? String, "Lier cet appareil")
        XCTAssertEqual(fr["Link a device"] as? String, "Lier un appareil")
        XCTAssertEqual(fr["Nothing was pasted."] as? String, "Rien n’a été collé.")
        XCTAssertEqual(fr["The clipboard holds no words."] as? String, "Le presse-papiers ne contient aucun mot.")
        for key in ["Pasted.", "Expires in %@ · usable once", "Valid until %@ and usable once.", "This code has expired.", "New code",
                    "On the new device, tap Link to an existing device and scan this code.",
                    "Then tap Scan the new device's code and scan the code it shows.",
                    "Link code. The new device scans it.",
                    "everything: it is the sender.", "everything: it is the recipient."] {
            XCTAssertNotNil(fr[key], "missing French for \(key)")
        }
    }

    /// Spec reply and reactions §5.6: the menu, the quote, the banner, the
    /// chips and the update row in French, with the plurals in both languages.
    func testReplyReactionStringsInFrench() throws {
        let fr = try XCTUnwrap(table("fr"))
        let keys = ["Reply", "React", "You", "Original message unavailable", "Replying to %@", "Cancel reply",
                    "Reply to %@: %@", "More emoji", "20 reactions at most on a message.",
                    "This message needs a newer version of Barking.", "Show original"]
        for key in keys {
            let value = fr[key] as? String ?? ""
            XCTAssertFalse(value.isEmpty, "missing French for \(key)")
            XCTAssertNotEqual(value, key, "French is English for \(key)")
        }
        XCTAssertEqual(fr["Reply"] as? String, "Répondre")
        XCTAssertEqual(fr["React"] as? String, "Réagir")
        XCTAssertEqual(fr["Reply to %@: %@"] as? String, "Réponse à %1$@\u{00A0}: %2$@")
        XCTAssertEqual(fr["Replying to %@"] as? String, "Réponse à %@")
        XCTAssertEqual(fr["More emoji"] as? String, "Plus d’emoji")
        let plurals = ["%@, %lld reactions, including yours": ("réaction, dont la vôtre", "réactions, dont la vôtre"),
                       "%@, %lld reactions": ("réaction", "réactions")]
        for lang in ["en", "fr"] {
            let table = try XCTUnwrap(table(lang, "Localizable", "stringsdict"))
            for (key, french) in plurals {
                let rule = try XCTUnwrap((table[key] as? NSDictionary)?["n"] as? NSDictionary, "\(lang) \(key)")
                let one = try XCTUnwrap(rule["one"] as? String, "\(lang) \(key) one")
                let other = try XCTUnwrap(rule["other"] as? String, "\(lang) \(key) other")
                if lang == "fr" {
                    XCTAssertTrue(one.hasSuffix(french.0) && other.hasSuffix(french.1), "\(key): \(one) / \(other)")
                } else {
                    XCTAssertTrue(one.contains("reaction") && other.contains("reactions"), "\(key): \(one) / \(other)")
                }
            }
        }
    }

    func testReactionStateLabels() throws {
        let fr = try XCTUnwrap(table("fr"))
        let keys = ["reaction pending": "en attente", "reaction on the network": "sur le réseau",
                    "reaction received": "reçue", "reaction not delivered": "non distribuée",
                    "Resend reaction": "Renvoyer la réaction", "Your reaction · %@": "Votre réaction · %@",
                    "Your reaction · removed": "Votre réaction · retirée",
                    "Couldn't resend the reaction.": "Impossible de renvoyer la réaction."]
        let en = Bundle.strings(for: Locale(identifier: "en"))
        for (key, french) in keys {
            XCTAssertEqual(fr[key] as? String, french, key)
            XCTAssertEqual(en.localizedString(forKey: key, value: nil, table: nil), key, "English is the key for \(key)")
        }
        let locale = Locale(identifier: "fr")
        let bundle = Bundle.strings(for: locale)
        let chip = ReactionChip(emoji: "❤️", count: 1, mine: true)
        XCTAssertTrue(chip.label(state: .pending, bundle: bundle, locale: locale).hasSuffix(", en attente"))
        XCTAssertEqual(chip.label(state: nil, bundle: bundle, locale: locale), chip.label(bundle: bundle, locale: locale))
        let other = ReactionChip(emoji: "❤️", count: 1, mine: false)
        XCTAssertEqual(other.label(state: .pending, bundle: bundle, locale: locale), other.label(bundle: bundle, locale: locale))
        let english = Locale(identifier: "en")
        XCTAssertTrue(chip.label(state: .notDelivered, bundle: .strings(for: english), locale: english)
            .hasSuffix(", reaction not delivered"))
        let notice = ConversationModel.Notice.reactionResendFailed
        XCTAssertEqual(notice.text(bundle: bundle, locale: locale), "Impossible de renvoyer la réaction.")
        XCTAssertEqual(notice.text(bundle: .strings(for: english), locale: english), "Couldn't resend the reaction.")
    }

    /// Spec Lot M §7.1: the bubble's states, menu, VoiceOver values and
    /// announcements, in both languages.
    func testDeliveryBubbleStrings() throws {
        let fr = try XCTUnwrap(table("fr"))
        let expected: [String: String] = [
            "Pending": "En attente", "On the network": "Sur le réseau", "Received": "Reçu",
            "Not delivered": "Non distribué", "Retry": "Réessayer",
            "Copy": "Copier", "Details": "Détails", "Delete": "Supprimer",
            "Pending since %@": "En attente depuis %@", "On the network since %@": "Sur le réseau depuis %@",
            "Received at %@": "Reçu à %@", "Not delivered. Expired at %@.": "Non distribué. Expiré à %@.",
            "Sent from another of your devices": "Envoyé depuis un autre de vos appareils",
            "Opens the message details.": "Ouvre le détail du message.",
            "Message received by %@.": "Message reçu par %@.",
            "Message not delivered. Retry is in the actions.": "Message non distribué. Réessayer est dans les actions.",
            "Keep": "Garder",
        ]
        for (key, value) in expected {
            XCTAssertEqual(fr[key] as? String, value, key)
        }
        for lang in ["en", "fr"] {
            let plurals = try XCTUnwrap(table(lang, "Localizable", "stringsdict"))
            for key in ["%lld messages received by %@.", "Received at %@, on %lld of %lld devices"] {
                XCTAssertNotNil(plurals[key], "\(lang) plural \(key)")
            }
        }
        let en = "%lld messages received by %@."
        XCTAssertEqual(String.localizedStringWithFormat(NSLocalizedString(en, comment: ""), 2, "Sam"), "2 messages received by Sam.")
    }

    /// Spec Lot M §7.2: the message sheet, in French, with a non-breaking
    /// space before the colon; its numbers through the stringsdict.
    func testMessageSheetStrings() throws {
        let fr = try XCTUnwrap(table("fr"))
        let expected: [String: String] = [
            "Show all": "Tout afficher", "Delivery": "Acheminement",
            "Sealed and saved on this iPhone": "Scellé et enregistré sur cet iPhone",
            "Deposited on relay %@": "Déposé sur le relais %@", "Deposited on a relay": "Déposé sur un relais",
            "Received on all their devices": "Reçu sur tous ses appareils",
            "%@’s devices": "Appareils de %@", "Removed device": "Appareil retiré",
            "pending": "en attente", "not delivered": "non distribué", "on the network %@": "sur le réseau %@",
            "Copy for your other devices: pending.": "Copie pour vos autres appareils\u{00A0}: en attente.",
            "Sent from another of your devices. Its delivery is tracked there.":
                "Envoyé depuis un autre de vos appareils. Son acheminement est suivi là-bas.",
            "Delete message": "Supprimer le message",
            "Details unavailable. The message itself is unchanged.": "Détails indisponibles. Le message lui-même n’a pas changé.",
            "everything: it is the sender.": "tout\u{00A0}: c’est l’expéditeur.",
            "Expired before a relay accepted it. It never left this iPhone.":
                "Expiré avant qu’un relais l’accepte. Il n’a jamais quitté cet iPhone.",
            "Could see: a sealed packet of %@ for a mailbox that changes every day. Not the sender, not the text. The IP address of whoever deposited it.":
                "A pu voir\u{00A0}: un paquet scellé de %@ pour une boîte aux lettres qui change chaque jour. Ni l’expéditeur, ni le texte. L’adresse IP de qui l’a déposé.",
            "Could see: a sealed packet for a mailbox that changes every day. Not the sender, not the text. The IP address of whoever deposited it.":
                "A pu voir\u{00A0}: un paquet scellé pour une boîte aux lettres qui change chaque jour. Ni l’expéditeur, ni le texte. L’adresse IP de qui l’a déposé.",
        ]
        for (key, value) in expected {
            XCTAssertEqual(fr[key] as? String, value, key)
        }
        for lang in ["en", "fr"] {
            let plurals = try XCTUnwrap(table(lang, "Localizable", "stringsdict"))
            for key in ["%lld devices · %@", "%lld devices", "Received on %lld of %lld devices",
                        "Received on %lld of %lld devices."] {
                XCTAssertNotNil(plurals[key], "\(lang) plural \(key)")
            }
        }
    }

    /// Sent invitations, readable (invitations/rescue §11.1): the
    /// conversation banner and its resend.
    func testSentInvitationStrings() throws {
        let fr = try XCTUnwrap(table("fr"))
        let expected: [String: String] = [
            "%@ hasn’t accepted your invitation yet": "%@ n’a pas encore accepté ton invitation",
            "Your messages will reach them once it’s accepted.": "Tes messages lui arriveront dès qu’elle sera acceptée.",
            "Resend": "Renvoyer",
            "Resend possible in %@": "Renvoi possible dans %@",
            "%@ hasn’t received your invitation": "%@ n’a pas reçu ton invitation",
            "Send it again so your messages can reach them.": "Renvoie-la pour que tes messages lui arrivent.",
        ]
        for (key, value) in expected {
            XCTAssertEqual(fr[key] as? String, value, key)
        }
        // R40: the former "too soon" sentence is gone, replaced by the wait.
        XCTAssertNil(fr["Invitation already sent less than 24 h ago. You can resend it from their page."])
    }

    /// Spec invitations/rescue §10: the rescued state and "Awaiting
    /// acceptance", in French, the one term « copie de secours », a
    /// no-break space before the colon.
    func testRescueStrings() throws {
        let fr = try XCTUnwrap(table("fr"))
        let expected: [String: String] = [
            "Rescue sent": "Secours envoyé",
            "Rescue sent on %@. Not received yet.": "Secours envoyé le %@. Pas encore reçu.",
            "Awaiting acceptance": "En attente d’acceptation",
            "Rescue copy dropped off": "Copie de secours déposée",
            "Could see: a sealed packet, like an invitation, for a mailbox that changes every day. Not the sender, not the text. The IP address of whoever dropped it off.":
                "A pu voir\u{00A0}: un paquet scellé, pareil à une invitation, pour une boîte aux lettres qui change chaque jour. Ni l’expéditeur, ni le texte. L’adresse IP de qui l’a déposé.",
            "No device of %1$@ confirmed receipt. A rescue copy left on %2$@: %1$@ can read it even on a new phone.":
                "Aucun appareil de %1$@ n’a confirmé la réception. Une copie de secours est partie le %2$@\u{00A0}: %1$@ pourra la lire même sur un nouveau téléphone.",
        ]
        for (key, value) in expected {
            XCTAssertEqual(fr[key] as? String, value, key)
        }
    }

    /// §5.3: no text states the old 24 hour lifetime; the days come through
    /// the stringsdict, in both languages.
    func testNoStringStatesTheOldLifetime() throws {
        // The 24 hours between two invitations is another delay, not the lifetime.
        for lang in ["en", "fr"] {
            for (key, value) in table(lang) ?? [:] {
                let text = "\(key) \(value)"
                XCTAssertFalse(text.contains("24 hours") || text.contains("24 h"), "\(lang): \(key)")
            }
            let plurals = try XCTUnwrap(table(lang, "Localizable", "stringsdict"))
            for key in ["Packets stay there at most %lld days.",
                        "None of %@’s devices picked it up within %lld days. The relay erased it on %@.",
                        "None of %@’s devices picked it up within %lld days. The relay erased it."] {
                XCTAssertNotNil(plurals[key], "\(lang) plural \(key)")
            }
        }
        let fr = try XCTUnwrap(table("fr"))
        XCTAssertNotNil(fr["It waits on the relays until %@."])
        XCTAssertEqual(fr["It waits on the relays until %@."] as? String, "Il attend sur les relais jusqu’au %@.")
    }

    func testPendingStrings() throws {
        let fr = try XCTUnwrap(table("fr"))
        let expected: [String: String] = [
            "Nothing pending": "Rien en attente", "Select": "Sélectionner", "Done": "OK",
            "Couldn’t read the list. Your messages are unchanged.": "Impossible de lire la liste. Vos messages n’ont pas changé.",
            "Select all": "Tout sélectionner", "Cancel all · %lld": "Tout annuler · %lld",
            "Select messages to delete.": "Sélectionnez des messages à supprimer.",
            "Nothing pending. Everything has gone out.": "Rien en attente. Tout est parti.",
            "None of your messages are waiting.": "Aucun de vos messages n’attend.",
            "Only your messages. Sync packets stay.": "Seulement vos messages. Les paquets de synchronisation restent.",
        ]
        for (key, value) in expected { XCTAssertEqual(fr[key] as? String, value, key) }
        for lang in ["en", "fr"] {
            let plurals = try XCTUnwrap(table(lang, "Localizable", "stringsdict"))
            for key in ["Your messages · %lld messages · %lld packets", "Sync · %lld packets", "Delete %lld messages?", "Cancel %lld messages?",
                        "Delete %lld", "Delete (%lld)", "%lld selected", "%lld haven’t left and will be cancelled.",
                        "%lld are already on the network: %@ will still receive it.%lld",
                        "They haven’t left this iPhone. %@ won’t receive them.%lld%lld",
                        "already left for %lld of %lld devices"] {
                XCTAssertNotNil(plurals[key], "\(lang) plural \(key)")
            }
        }
    }

    /// "Pending": the header counts the messages listed and their packets
    /// (one message leaves as one packet per device), so the two differ.
    func testPendingHeaderCountsMessagesAndPackets() throws {
        let key = "Your messages · %lld messages · %lld packets"
        let cases: [(String, Int, Int, String)] = [
            ("en", 2, 3, "Your messages · 2 messages · 3 packets"),
            ("en", 1, 1, "Your messages · 1 message · 1 packet"),
            ("fr", 2, 3, "Vos messages · 2 messages · 3 paquets"),
            ("fr", 1, 1, "Vos messages · 1 message · 1 paquet"),
        ]
        for (lang, messages, packets, expected) in cases {
            let path = try XCTUnwrap(Bundle.main.path(forResource: lang, ofType: "lproj"))
            let format = try XCTUnwrap(Bundle(path: path)).localizedString(forKey: key, value: nil, table: nil)
            XCTAssertEqual(String.localizedStringWithFormat(format, messages, packets), expected, lang)
        }
    }

    /// No em dash (U+2014) in the EN and FR string tables, read from the sources.
    func testNoEmDashInStrings() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
        var read = 0
        for lang in ["en", "fr"] {
            for file in ["Localizable.strings", "Localizable.stringsdict", "Log.strings", "Log.stringsdict"] {
                let url = root.appendingPathComponent("Barking/\(lang).lproj/\(file)")
                guard let text = try? String(contentsOf: url, encoding: .utf8) else { continue }
                read += 1
                for (n, line) in text.split(separator: "\n", omittingEmptySubsequences: false).enumerated()
                where line.contains("\u{2014}") {
                    XCTFail("em dash in \(lang)/\(file):\(n + 1): \(line)")
                }
            }
        }
        XCTAssertEqual(read, 8)
    }
    /// French typography: a no-break space (U+00A0) before « : » and inside
    /// « », a narrow no-break space (U+202F) before « ? », « ! » and « ; ».
    func testFrenchPunctuationSpacing() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
        var values: [(String, String)] = []
        func collect(_ any: Any, _ path: String) {
            if let s = any as? String {
                values.append((path, s))
            } else if let d = any as? NSDictionary {
                for (k, v) in d { collect(v, "\(path) \(k)") }
            }
        }
        var read = 0
        for dir in ["Barking", "BarkingKit"] {
            for file in ["Localizable.strings", "Localizable.stringsdict", "Log.strings", "Log.stringsdict",
                         "InfoPlist.strings"] {
                let url = root.appendingPathComponent("\(dir)/fr.lproj/\(file)")
                guard let table = NSDictionary(contentsOf: url) else { continue }
                read += 1
                collect(table, "\(dir)/\(file)")
            }
        }
        XCTAssertGreaterThanOrEqual(read, 6)
        XCTAssertGreaterThan(values.count, 400)
        for (path, text) in values {
            let chars = Array(text)
            for (i, c) in chars.enumerated() where i > 0 {
                let before = chars[i - 1]
                if before == "«" && c.isWhitespace {
                    XCTAssertEqual(c, "\u{00A0}", "space inside « » in \(path): \(text)")
                }
                guard before.isWhitespace else { continue }
                switch c {
                case ":":
                    XCTAssertEqual(before, "\u{00A0}", "space before « : » in \(path): \(text)")
                case "?", "!", ";":
                    XCTAssertEqual(before, "\u{202F}", "space before « \(c) » in \(path): \(text)")
                case "»":
                    XCTAssertEqual(before, "\u{00A0}", "space inside « » in \(path): \(text)")
                default:
                    break
                }
            }
        }
    }
}
