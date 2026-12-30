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
                    "Your message history does not come back",
                    "Your backup was found but couldn’t be opened. Try again later.",
                    "Looking for your backup on the nodes…", "Continue without",
                    "Internet relay · %@", "%@'s phone", "Path not recorded",
                    "Star Barking on GitHub", "Its code is open: a star helps others find it",
                    "Your identity is locked: the key that opened it on this iPhone is gone.",
                    "Lock your identity on this iPhone", "Use Face ID", "step %lld of %lld",
                    "Set a passcode on the iPhone to lock it",
                    "%@ MB", "%@ / %@ MB", "%lld / %lld KB", "%@ of %@ MB", "%lld of %lld KB",
                    "Preparing", "Tap to download · %@", "Expired", "Ask again", "No longer available",
                    "Already asked today", "Asked 3 times already", "preparing", "uploading, %@",
                    "downloading, %@", "failed", "to download", "no longer available",
                    "Open", "Download", "Double-tap to open the photo", "Double-tap to download",
                    "Double-tap to retry", "Double-tap to ask again",
                    "expires %@", "received · removed from the nodes", "Removed: %@", "GPS", "device model",
                    "date (removed metadata)", "%@ before compression, %@ sent", "Photo", "Attachments",
                    "%@ megabytes", "received, removed from the nodes", "removed from the nodes",
                    "a sealed packet of %@ for a mailbox that changes every day. Not the sender, not the text. The IP address of whoever deposited it."] {
            XCTAssertNotNil(fr[key], "missing French for \(key)")
        }
        XCTAssertNil(fr["Contacts and history are not restored"], "the old banner key is gone")
        // App Review 3.1.1: no row that funds the developer outside in-app purchase.
        XCTAssertNil(fr["Sponsor Barking"], "the sponsor row is gone")
        // R47: no phrase export outside onboarding, where the backup is off.
        XCTAssertNil(fr["Your contacts backup is also encrypted with your phrase"], "the phrase-export line is gone")
    }

    /// A new string goes in both tables. The older ones, whose English is the
    /// key itself, are only in the French one: their number may
    /// only go down. A string added to one table alone raises it.
    func testANewStringIsInBothTables() throws {
        let en = Set(try XCTUnwrap(table("en")?.allKeys as? [String]))
        let fr = Set(try XCTUnwrap(table("fr")?.allKeys as? [String]))
        XCTAssertEqual(en.subtracting(fr), [], "missing in French")
        XCTAssertLessThanOrEqual(fr.subtracting(en).count, 1078, "a new string is missing in English")
    }

    /// The composer's "+" menu and the camera's permission alert (spec
    /// partie H "Barre de saisie", plan Decisions).
    func testAttachMenuStrings() throws {
        let fr = try XCTUnwrap(table("fr"))
        let expected: [String: String] = [
            "Attach": "Joindre",
            "Photos": "Photos",
            "Camera": "Appareil photo",
            "Disappearing messages": "Messages éphémères",
            "Voice message": "Message vocal",
            "Barking can’t use the camera. Allow it in Settings.":
                "Barking ne peut pas utiliser l’appareil photo. Autorise-le dans Réglages.",
            "Open Settings": "Ouvrir Réglages",
            "Cancel": "Annuler",
            "The camera isn’t available on this device.": "La caméra n’est pas disponible sur cet appareil.",
            "OK": "OK",
        ]
        for (key, value) in expected {
            XCTAssertEqual(fr[key] as? String, value, key)
        }
        // English is the key itself: no English table overrides these.
        let en = table("en")
        for key in expected.keys { XCTAssertNil(en?[key], "English override for \(key)") }
    }

    /// The preview sheet before an album is sent and its sender (spec
    /// partie H "Écran d'aperçu avant envoi").
    @MainActor
    func testSendPreviewStrings() throws {
        let fr = try XCTUnwrap(table("fr"))
        let expected: [String: String] = [
            "Couldn’t prepare this photo": "Impossible de préparer cette photo",
            "Couldn’t load the photos": "Impossible de charger les photos",
            "Some photos couldn’t be loaded": "Certaines photos n’ont pas pu être chargées",
            "Add a caption": "Ajouter une légende",
            "Caption": "Légende",
            "Add photos": "Ajouter des photos",
            "Photo %lld of %lld": "Photo %1$lld sur %2$lld",
            "Photo, selected": "Photo sélectionnée",
            "Remove photo %lld": "Retirer la photo %lld",
            "Disappearing messages, %@": "Messages éphémères, %@",
            "Close": "Fermer",
            "%lld of %lld max": "%1$lld sur %2$lld max",
            "%@ before compression · %@ sent": "%1$@ avant compression · %2$@ envoyés",
            "Remove": "Retirer",
            "Send": "Envoyer",
        ]
        for (key, value) in expected {
            XCTAssertEqual(fr[key] as? String, value, key)
        }
        let strings = Bundle.strings(for: Locale(identifier: "fr"))
        XCTAssertEqual(AttachMenu.delayValue(3600, bundle: strings, locale: Locale(identifier: "fr")),
                       "Messages éphémères, 1 heure")
        XCTAssertEqual(AttachMenu.delayValue(nil), "")
    }

    /// The full screen viewer (spec partie H "Plein écran").
    func testPhotoViewerStrings() throws {
        let fr = try XCTUnwrap(table("fr"))
        let expected: [String: String] = [
            "%lld of %lld": "%1$lld sur %2$lld",
            "Next photo": "Photo suivante",
            "Previous photo": "Photo précédente",
            "Share": "Partager",
            "Save to Photos": "Enregistrer dans Photos",
            "Saved to Photos": "Enregistrée dans Photos",
            "Barking can’t add to Photos. Allow it in Settings.":
                "Barking ne peut pas ajouter à Photos. Autorise-le dans Réglages.",
            "Couldn’t save the photo": "Impossible d’enregistrer la photo",
            "Details": "Détails",
            "Reply": "Répondre",
            "You": "Toi",
        ]
        for (key, value) in expected {
            XCTAssertEqual(fr[key] as? String, value, key)
        }
    }

    /// The camera takes photos and videos and scans codes, the microphone
    /// records their sound; the library is only written to (add-only), in
    /// both languages (plan Decisions).
    func testInfoPlistStrings() throws {
        let en = try XCTUnwrap(table("en", "InfoPlist"))
        let fr = try XCTUnwrap(table("fr", "InfoPlist"))
        XCTAssertEqual(en["NSCameraUsageDescription"] as? String,
                       "Take photos and videos to send, and scan a contact's or a relay's Barking code.")
        XCTAssertEqual(fr["NSCameraUsageDescription"] as? String,
                       "Prends des photos et des vidéos à envoyer et scanne le code Barking d’un contact ou d’un relais.")
        XCTAssertEqual(en["NSPhotoLibraryAddUsageDescription"] as? String,
                       "Save the photos and videos you receive to your library.")
        XCTAssertEqual(fr["NSPhotoLibraryAddUsageDescription"] as? String,
                       "Enregistre dans ta photothèque les photos et vidéos reçues.")
        // The camera records sound with a video: without this text the
        // system ends the app (plan Decisions).
        // Widened for voice messages (partie E Decisions "microphone access").
        XCTAssertEqual(en["NSMicrophoneUsageDescription"] as? String,
                       "Record voice messages and the sound of the videos you film.")
        XCTAssertEqual(fr["NSMicrophoneUsageDescription"] as? String,
                       "Enregistre des messages vocaux et le son des vidéos que tu filmes.")
        XCTAssertNotNil(Bundle.main.object(forInfoDictionaryKey: "NSMicrophoneUsageDescription"))
        XCTAssertNil(Bundle.main.object(forInfoDictionaryKey: "NSPhotoLibraryUsageDescription"),
                     "the picker needs no library access: never ask to read it")
        XCTAssertNotNil(Bundle.main.object(forInfoDictionaryKey: "NSPhotoLibraryAddUsageDescription"))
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

    /// Card validity and stale card (spec post-quantum §2, B11): no
    /// exclamation mark, full sentences with a period. The spec's French says
    /// « vous »; the app's ruling R50 says « tu », so the texts do.
    func testCardValidityStringsInFrench() throws {
        let fr = try XCTUnwrap(table("fr"))
        XCTAssertEqual(fr["This card lets people reach you for about a month."] as? String,
                       "Cette carte permet de t’écrire pendant environ un mois.")
        XCTAssertEqual(fr["This card is too old. Ask for a new one."] as? String,
                       "Carte trop ancienne. Demande-en une nouvelle.")
        for (k, v) in fr {
            guard let key = k as? String, key.hasPrefix("This card ") else { continue }
            XCTAssertFalse(key.contains("!") || (v as? String ?? "").contains("!"), key)
        }
    }

    /// Spec B11: the device conflict (B4), the name quoted by `DeclaredName`.
    /// Spec B11: the Face ID prompts name the action, in both languages.
    func testSensitiveActionReasons() throws {
        let fr = try XCTUnwrap(Bundle.main.path(forResource: "fr", ofType: "lproj").flatMap(Bundle.init(path:)))
        let en = try XCTUnwrap(Bundle.main.path(forResource: "en", ofType: "lproj").flatMap(Bundle.init(path:)))
        let expected: [(SensitiveAction, String, String)] = [
            (.link, "Lier un nouvel appareil", "Link a new device"),
            (.transferAdmin, "Rendre cet appareil admin", "Make this device admin"),
            (.lengthenLockDelay, "Allonger le délai de verrouillage", "Lengthen the lock delay"),
        ]
        for (action, french, english) in expected {
            XCTAssertEqual(action.reason(bundle: fr), french)
            XCTAssertEqual(action.reason(bundle: en), english)
        }
        // The other actions keep the reasons they had.
        XCTAssertEqual(SensitiveAction.exportPhrase.reason(bundle: fr), "Exporter ta phrase de récupération")
        XCTAssertEqual(SensitiveAction.changeLock.reason(bundle: fr), "Modifier le verrouillage")
        for action in [SensitiveAction.removeDevice, .disconnect, .handOver, .backup] {
            XCTAssertEqual(action.reason(bundle: fr), "Confirme que c’est toi")
        }
    }

    func testDeviceTakenStringInFrench() throws {
        let fr = try XCTUnwrap(table("fr"))
        XCTAssertEqual(fr["This device already belongs to %@."] as? String,
                       "Cet appareil appartient déjà à %@.")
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

    /// Videos (spec partie D, plan Task 5): their states, refusals and
    /// controls. Their kind words are the kit's (F21).
    func testVideoStrings() throws {
        let fr = try XCTUnwrap(table("fr"))
        let expected: [String: String] = [
            "This video is over 200 MB, even compressed": "Cette vidéo dépasse 200 Mo, même compressée",
            "Not enough space to prepare this video": "Pas assez d’espace pour préparer cette vidéo",
            "Couldn’t prepare this video": "Impossible de préparer cette vidéo",
            "%@ · about %@ once compressed": "%1$@ · environ %2$@ une fois compressée",
            "Add photos or videos": "Ajouter des photos ou des vidéos",
            "Play": "Lire",
            "Double-tap to play the video": "Touche deux fois pour lire la vidéo",
            "Video %lld of %lld": "Vidéo %1$lld sur %2$lld",
            "Video, selected": "Vidéo sélectionnée",
            "Remove video %lld": "Retirer la vidéo %lld",
            "Couldn’t save the video": "Impossible d’enregistrer la vidéo",
            "Preparing a video": "Préparation d’une vidéo",
            "Preparing · %@": "Préparation · %@",
            "preparing, %@": "préparation, %@",
            "about %@": "environ %@",
            "Next video": "Vidéo suivante",
            "Previous video": "Vidéo précédente",
        ]
        for (key, value) in expected {
            XCTAssertEqual(fr[key] as? String, value, key)
        }
        let en = table("en")
        for key in expected.keys { XCTAssertNil(en?[key], "English override for \(key)") }
        let plurals = try XCTUnwrap(table("fr", "Localizable", "stringsdict"))
        for (key, other) in ["downloaded items (%lld)": "téléchargés", "sent items (%lld)": "envoyés",
                             "expired items (%lld)": "expirés"] {
            let rule = (plurals[key] as? NSDictionary)?["n"] as? NSDictionary
            XCTAssertEqual(rule?["other"] as? String, other, key)
        }
    }

    /// Voice messages (partie E, Task 4): the composer's words, the bubble's
    /// VoiceOver words and the failures, in French with « tu ».
    func testVoiceStrings() throws {
        let fr = try XCTUnwrap(table("fr"))
        let expected: [String: String] = [
            "Hold to record": "Maintiens pour enregistrer",
            "‹ Slide to cancel": "‹ Glisse pour annuler",
            "Record a voice message": "Enregistrer un message vocal",
            "Stop recording": "Arrêter l’enregistrement",
            "Listen again": "Réécouter",
            "Delete": "Supprimer",
            "Pause": "Pause",
            "not played": "non écouté",
            "playing": "en lecture",
            "paused, %@": "en pause, %@",
            "Speed %@": "Vitesse %@",
            "Double-tap to listen": "Touche deux fois pour écouter",
            "Recording": "Enregistrement",
            "Voice message": "Message vocal",
            "Barking can’t use the microphone. Allow it in Settings.":
                "Barking ne peut pas utiliser le micro. Autorise-le dans Réglages.",
            "Couldn’t record the voice message": "Impossible d’enregistrer le message vocal",
            "Couldn’t play this voice message": "Impossible de lire ce message vocal",
        ]
        for (key, value) in expected {
            XCTAssertEqual(fr[key] as? String, value, key)
        }
        let en = table("en")
        for key in expected.keys { XCTAssertNil(en?[key], "English override for \(key)") }
    }

    /// Files (plan partie F, Decisions "copy"): French in "tu", the gendered
    /// state words under explicit keys in both languages (P20).
    func testFileStrings() throws {
        let fr = try XCTUnwrap(table("fr"))
        let en = try XCTUnwrap(table("en"))
        let expected: [String: String] = [
            "File": "Fichier",
            "The file is sent as is": "Le fichier est envoyé tel quel",
            "Sent as is": "Envoyé tel quel",
            "This file is over 200 MB": "Ce fichier dépasse 200 Mo",
            "Not enough space for this file": "Pas assez d’espace pour ce fichier",
            "Couldn’t read this file": "Impossible de lire ce fichier",
            "Couldn’t open this file": "Impossible d’ouvrir ce fichier",
            "File, %@": "Fichier, %@",
            "Double-tap to open the file": "Touche deux fois pour ouvrir le fichier",
            "Double-tap to share the file": "Touche deux fois pour partager le fichier",
        ]
        for (key, value) in expected {
            XCTAssertEqual(fr[key] as? String, value, key)
            XCTAssertNil(en[key], "English override for \(key)")
        }
        let states: [String: (String, String)] = [
            "file.state.downloaded": ("downloaded", "téléchargé"),
            "file.state.sent": ("sent", "envoyé"),
            "file.state.expired": ("expired", "expiré"),
        ]
        for (key, (english, french)) in states {
            XCTAssertEqual(en[key] as? String, english, key)
            XCTAssertEqual(fr[key] as? String, french, key)
        }
    }

    /// Transparency › Wake-ups (spec iOS push §5.7) has French and a plural.
    func testWakeUpsStringsInFrench() throws {
        let fr = try XCTUnwrap(table("fr"))
        for key in ["Wake-ups", "State", "Subscribed nodes", "Who sees what", "Last wake handled", "Never", "On",
                    "Waiting for Apple's token", "Unavailable", "until %@", "messages", "receipts",
                    "Off: instant notifications are turned off",
                    "Off: notifications are not allowed on this iPhone", "Off: no wake-up relay in this build",
                    "Off: Barking has not asked to send notifications yet",
                    "Neither the nodes, nor the wake-up relay, nor Apple sees the sender or the content."] {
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
            for key in ["%lld messages waiting", "%lld unread", "%lld of 8 devices", "Internet · %lld relays",
                        "downloaded (%lld)", "sent (%lld)", "downloaded items (%lld)", "sent items (%lld)",
                        "expired items (%lld)"] {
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
        XCTAssertEqual(fr["Type your name to continue."] as? String, "Indique ton nom pour continuer")
        // Fix round 1: the PDF reason, the alias failure, natural French for the footer.
        XCTAssertEqual(fr["Choose a password to continue."] as? String, "Choisis un mot de passe pour continuer")
        XCTAssertEqual(fr["Shown on your other devices, and to your contacts in your card."] as? String,
                       "Affiché sur tes autres appareils, et transmis à tes contacts dans ta carte.")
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
                       "N’envoie encore rien de sensible. Compare à nouveau en personne ou lors d’un appel de confiance.")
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

    /// Spec B11: the full list line of the Invitations screen, a plural in
    /// both languages, without exclamation mark, the French in « tu ».
    func testRequestOverflowStrings() throws {
        let keys = ["The list is full. %lld unopened invitations were removed.",
                    "The list is full. %lld new invitations were ignored. Remove some to receive more."]
        for lang in ["en", "fr"] {
            let d = try XCTUnwrap(table(lang, "Localizable", "stringsdict"), lang)
            for key in keys {
                let rule = try XCTUnwrap((d[key] as? NSDictionary)?["n"] as? NSDictionary, "\(lang) \(key)")
                for form in ["one", "other"] {
                    let text = try XCTUnwrap(rule[form] as? String, "\(lang) \(key) \(form)")
                    XCTAssertTrue(text.contains("%lld"), "\(lang) \(key) \(form)")
                    XCTAssertFalse(text.contains("!"), "\(lang) \(key) \(form)")
                    XCTAssertTrue(text.hasSuffix("."), "\(lang) \(key) \(form)")
                    if lang == "fr" { XCTAssertFalse(text.contains("Retirez"), "tutoiement: \(form)") }
                }
            }
        }
        let fr = try XCTUnwrap(table("fr", "Localizable", "stringsdict"))
        let ignored = (fr[keys[1]] as? NSDictionary)?["n"] as? NSDictionary
        XCTAssertEqual(ignored?["other"] as? String,
                       "La liste est pleine. %lld nouvelles invitations ont été ignorées. Retire-en pour en recevoir d’autres.")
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
            "Decline": "Refuser", "Block": "Bloquer", "Hide": "Masquer", "Invitation": "Invitation",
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
            "Show them your code instead.": "Montre-lui ton code à la place",
            "Show my code": "Montrer mon code",
            "Opens your code.": "Ouvre ton code",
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
                    "Opens the safety code.", "verified", "not verified", "Up to date", "Still unreachable · nothing waits",
                    "Could not sync just now", "Could not sync just now.", "The last sync was stopped on this iPhone.",
                    "Something on this iPhone stopped the sync. Barking tries again on its own while the app is open.", "%lld KB", "expires %@"] where fr[key] == nil {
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
            XCTAssertEqual(rule["one"] as? String, lang == "en" ? "%lld word left to fill in." : "Encore %lld mot à saisir")
            XCTAssertEqual(rule["other"] as? String, lang == "en" ? "%lld words left to fill in." : "Encore %lld mots à saisir")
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
        XCTAssertEqual(fr["Nothing was pasted."] as? String, "Rien n’a été collé")
        XCTAssertEqual(fr["The clipboard holds no words."] as? String, "Le presse-papiers ne contient aucun mot.")
        for key in ["Pasted.", "Expires in %@ · usable once", "Valid until %@ and usable once.", "This code has expired.", "New code",
                    "Tap I already have an identity, then I still have my other device. Scan this code.",
                    "Then tap Scan the new device's code and scan the code it shows.",
                    "Link code. The new device scans it.",
                    "everything: it is the sender.", "everything: it is the recipient."] {
            XCTAssertNotNil(fr[key], "missing French for \(key)")
        }
    }

    /// The choice of a way back, in both tables, and the buttons the link
    /// sheet names are those of the screens.
    func testIdentityChoiceStrings() throws {
        let en = try XCTUnwrap(table("en"))
        let fr = try XCTUnwrap(table("fr"))
        let expected: [String: String] = [
            "I already have an identity": "J’ai déjà une identité",
            "I still have my other device": "J’ai encore mon autre appareil",
            "Your identity and your contacts": "Ton identité et tes contacts",
            "Your history, if you choose it": "Ton historique, si tu le choisis",
            "It must be your admin device: the one where you created or recovered your identity, or the one you handed that role to.":
                "Ce doit être ton appareil administrateur\u{a0}: celui où tu as créé ou restauré ton identité, ou celui à qui tu as transmis ce rôle.",
            "Show your code from your admin device": "Affiche ton code depuis ton appareil administrateur",
            "I only have my 24 words": "Je n’ai que mes 24 mots",
            "Your identity": "Ton identité",
            "Your contacts, if you had turned on their backup": "Tes contacts, si tu avais activé leur sauvegarde",
            "Your history does not come back": "Ton historique ne revient pas",
            "If you have both, use your other device: it transfers the most.":
                "Si tu as les deux, prends ton autre appareil\u{a0}: c’est lui qui transfère le plus.",
        ]
        for (key, french) in expected {
            XCTAssertEqual(en[key] as? String, key)
            XCTAssertEqual(fr[key] as? String, french)
        }
        for gone in ["Only your first device can link new ones", "Show your code from your first device"] {
            XCTAssertNil(fr[gone], "false once the role was handed over")
        }
        let step = "Tap I already have an identity, then I still have my other device. Scan this code."
        let steps = try XCTUnwrap(fr[step] as? String)
        for button in ["I already have an identity", "I still have my other device"] {
            XCTAssertTrue(step.contains(button))
            XCTAssertTrue(steps.contains(try XCTUnwrap(expected[button])), steps)
        }
    }

    /// The steps of a link, what it brought, and what a recovery brings
    /// back, in both tables; the button an instruction names is the screen's.
    func testTransferAndRecoveryStrings() throws {
        let en = try XCTUnwrap(table("en"))
        let fr = try XCTUnwrap(table("fr"))
        let expected: [String: String] = [
            "1st code": "1er code",
            "2nd code": "2e code",
            "file": "fichier",
            "On this device": "Sur cet appareil",
            "On your other device": "Sur ton autre appareil",
            "Then on the new device": "Puis sur le nouvel appareil",
            "Usable once, within a day.": "Utilisable une seule fois, pendant un jour.",
            "Your contacts are here": "Tes contacts sont là",
            "Messages from your other device are here": "Des messages de ton autre appareil sont là",
            "Your identity comes back": "Ton identité revient",
            "Your contacts too, if you had turned on their backup": "Tes contacts aussi, si tu avais activé leur sauvegarde",
            "Your message history does not come back": "Ton historique de messages ne revient pas",
        ]
        for (key, french) in expected {
            XCTAssertEqual(en[key] as? String, key)
            XCTAssertEqual(fr[key] as? String, french)
        }
        let button = "Scan the new device's code"
        let frenchButton = try XCTUnwrap(fr[button] as? String)
        for step in ["Tap Scan the new device's code, then scan this code.",
                     "Then tap Scan the new device's code and scan the code it shows."] {
            XCTAssertTrue(step.contains(button))
            XCTAssertTrue(try XCTUnwrap(fr[step] as? String).contains(frenchButton), step)
        }
        XCTAssertNil(fr["Valid for 10 minutes and usable once. Hand the file to the new device over a channel you control."],
                     "false of the file: ten minutes are the code's")
    }

    /// The steps of creation and the page that ends them, in both tables.
    func testCreationStrings() throws {
        let en = try XCTUnwrap(table("en"))
        let fr = try XCTUnwrap(table("fr"))
        let expected: [String: String] = [
            "your name": "ton nom",
            "your phrase": "ta phrase",
            "check": "contrôle",
            "lock": "verrou",
            "What your contacts will see": "Ce que tes contacts verront",
            "Never in a screenshot or a notes app. The words bring back your identity; your contacts too if you turn on their backup.":
                "Jamais dans une capture d’écran ni une app de notes. Les mots ramènent ton identité\u{202f}; tes contacts aussi si tu actives leur sauvegarde.",
            "Your identity is ready": "Ton identité est prête",
            "Created on this iPhone": "Créée sur cet iPhone",
            "Linked to your identity": "Lié à ton identité",
            "Phrase written down and checked": "Phrase notée et contrôlée",
            "Phrase not checked yet": "Phrase pas encore contrôlée",
            "Locked with Face ID": "Verrouillée avec Face ID",
            "Locked with Touch ID": "Verrouillée avec Touch ID",
            "Locked with Optic ID": "Verrouillée avec Optic ID",
            "Locked with the iPhone passcode": "Verrouillée avec le code de l’iPhone",
            "Protected like the phone’s data": "Protégée comme les données du téléphone",
        ]
        for (key, french) in expected {
            XCTAssertEqual(en[key] as? String, key)
            XCTAssertEqual(fr[key] as? String, french)
        }
        for table in [en, fr] {
            XCTAssertNotNil(table["Step %lld of %lld: %@"])
            XCTAssertNotNil(table["step %lld of %lld"])
            for gone in ["step 2 of 3", "step 3 of 3", "confirm"] { XCTAssertNil(table[gone], gone) }
            for key in table.allKeys.compactMap({ $0 as? String }) {
                XCTAssertFalse(key.contains("does not restore contacts"), "out of date: \(key)")
            }
        }
    }

    /// The words on and under the sky of a message's path, in both tables.
    func testPathSkyStrings() throws {
        let en = try XCTUnwrap(table("en"))
        let fr = try XCTUnwrap(table("fr"))
        let expected: [String: String] = [
            "Path of the message": "Trajet du message",
            "you": "toi",
            "phone": "téléphone",
            "message received": "message reçu",
            "relay": "relais",
            "relay where the message was left": "relais où le message a été laissé",
            "path taken": "chemin parcouru",
            "message": "message",
        ]
        for (key, french) in expected {
            XCTAssertEqual(en[key] as? String, key)
            XCTAssertEqual(fr[key] as? String, french)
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
                    "Resend reaction": "Renvoyer la réaction", "Your reaction · %@": "Ta réaction · %@",
                    "Your reaction · removed": "Ta réaction · retirée",
                    "Couldn't resend the reaction.": "Impossible de renvoyer la réaction"]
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
        XCTAssertEqual(notice.text(bundle: bundle, locale: locale), "Impossible de renvoyer la réaction")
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
            "Sent from another of your devices": "Envoyé depuis un autre de tes appareils",
            "Opens the message details.": "Ouvre le détail du message",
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
            "Copy for your other devices: pending.": "Copie pour tes autres appareils\u{00A0}: en attente.",
            "Sent from another of your devices. Its delivery is tracked there.":
                "Envoyé depuis un autre de tes appareils. Son acheminement est suivi là-bas.",
            "Delete message": "Supprimer le message",
            "Details unavailable. The message itself is unchanged.": "Détails indisponibles. Le message lui-même n’a pas changé.",
            "everything: it is the sender.": "tout\u{00A0}: c’est l’expéditeur",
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
            "Rescue prepared": "Secours préparé",
            "Rescue prepared on %@. Not received yet.": "Secours préparé le %@. Pas encore reçu.",
            "Awaiting acceptance": "En attente d’acceptation",
            "Rescue copy dropped off": "Copie de secours déposée",
            "Rescue copy prepared": "Copie de secours préparée",
            "Could see: a sealed packet, like an invitation, for a mailbox that changes every day. Not the sender, not the text. The IP address of whoever dropped it off.":
                "A pu voir\u{00A0}: un paquet scellé, pareil à une invitation, pour une boîte aux lettres qui change chaque jour. Ni l’expéditeur, ni le texte. L’adresse IP de qui l’a déposé.",
            "No device of %1$@ confirmed receipt. A rescue copy prepared on %2$@ has left: %1$@ can read it even on a new phone.":
                "Aucun appareil de %1$@ n’a confirmé la réception. Une copie de secours préparée le %2$@ est partie\u{00A0}: %1$@ pourra la lire même sur un nouveau téléphone.",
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
            "Nothing waits on this iPhone": "Rien n’attend sur cet iPhone", "Select": "Sélectionner", "Done": "OK",
            "Couldn’t read the list. Your messages are unchanged.": "Impossible de lire la liste. Tes messages n’ont pas changé.",
            "Select all": "Tout sélectionner", "Cancel all · %lld": "Tout annuler · %lld",
            "Select messages to delete.": "Sélectionne des messages à supprimer.",
            "Nothing pending.": "Rien en attente.",
            "None of your messages are waiting.": "Aucun de tes messages n’attend.",
            "Only your messages. Sync packets stay.": "Seulement tes messages. Les paquets de synchronisation restent.",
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
            ("fr", 2, 3, "Tes messages · 2 messages · 3 paquets"),
            ("fr", 1, 1, "Tes messages · 1 message · 1 paquet"),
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

    // MARK: - One voice for invitations, rescue and backup

    /// Values that may break a rule on purpose, each with its reason.
    /// "Message received by %@." is one sentence of a longer spoken
    /// announcement (`DeliveryAnnouncements`): it keeps its full stop so the
    /// sentences stay apart when they are joined.
    private static let voiceExceptions: Set<String> = ["Message received by %@."]

    /// Keys of Localizable.strings shown by the touched screens.
    private static let touchedScreenKeys: [String] = [
        "%@ already received it and keeps it.",
        "%@ at %@",
        "%@ changed device · %@",
        "%@ has no reachable device left. The message can’t be sent again.",
        "%@ hasn’t accepted your invitation yet",
        "%@ hasn’t received your invitation",
        "%@ is not verified.",
        "%@ keeps their copy.",
        "%@ leaves your contacts on all your devices. They are not told.",
        "%@ receives the admin key, then removes this device. Everything on this iPhone will then be erased.",
        "%@ will no longer receive or send your messages.",
        "%@ · change it in the iPhone's Settings",
        "%@'s key changed.",
        "%@'s phone",
        "%@’s devices",
        "%lld KB",
        "%lld d",
        "%lld h",
        "%lld min",
        "%lld of 8 devices",
        ", disappearing message, disappears in %@",
        "// only you and %@ can read it",
        "1 day",
        "1 h",
        "1 hour",
        "1 min",
        "1 week",
        "20 reactions at most on a message.",
        "24 words. They alone let you recover your identity on a new phone.",
        "5 min",
        "A node that never answers cannot confirm. It drops its copy by itself, on %@ at the latest.",
        "Accept",
        "Accepted",
        "Add a contact",
        "Add someone from their code, or show them yours.",
        "After reading",
        "Alias",
        "Alias (optional)",
        "Appearance",
        "Arrived as a rescue copy",
        "At least 12 characters.",
        "Avatar of %@",
        "Awaiting acceptance",
        "Backed up: your contacts, their aliases, compared codes, blocks, and removed contacts so they don’t come back.",
        "Backup is managed from the device that holds your phrase",
        "Barking could not erase everything. Try again.",
        "Barking recovery phrase",
        "Being erased",
        "Block",
        "Block %@?",
        "Block this contact",
        "Blocked contacts",
        "Cancel",
        "Cancel reply",
        "Check three words",
        "Choose a password to continue.",
        "Choose a photo",
        "Choose a photo or an emoji. Your linked devices get it, not the contact.",
        "Choose an emoji",
        "Choose the next admin",
        "Close",
        "Compare it aloud with the person before you accept.",
        "Compare with %@",
        "Compare your safety code again.",
        "Compare your safety code before sending anything sensitive.",
        "Confirm",
        "Contact",
        "Contacts",
        "Contacts backup",
        "Continue",
        "Continue without",
        "Copied",
        "Copy",
        "Copy for your other devices: left at %@.",
        "Copy for your other devices: left.",
        "Copy for your other devices: pending.",
        "Could see:",
        "Could see: a sealed packet for a mailbox that changes every day. Not the sender, not the text. The IP address of whoever deposited it.",
        "Could see: a sealed packet of %@ for a mailbox that changes every day. Not the sender, not the text. The IP address of whoever deposited it.",
        "Could see: a sealed packet, like an invitation, for a mailbox that changes every day. Not the sender, not the text. The IP address of whoever dropped it off.",
        "Couldn't resend the reaction.",
        "Create my identity",
        "Create the PDF",
        "Custom delay",
        "Custom…",
        "Data and font Barking ships with",
        "Decline",
        "Decline %@’s invitation?",
        "Delete",
        "Delete %@?",
        "Delete and cancel",
        "Delete and cancel the rest",
        "Delete from all your devices?",
        "Delete from this iPhone?",
        "Delete it: your recovery phrase should never be stored in a photo.",
        "Delete message",
        "Delete this contact",
        "Delete this message from all your devices?",
        "Delete this message from this iPhone?",
        "Delete this message?",
        "Deletion failed. Nothing has changed.",
        "Delivery",
        "Deposited on a relay",
        "Deposited on relay %@",
        "Details",
        "Details unavailable. The message itself is unchanged.",
        "Development",
        "Devices",
        "Disappearing delay",
        "Disappears %1$@ after sending for you, %1$@ after reading for %2$@. %2$@ can take a screenshot.",
        "Disappears after",
        "Disappears at",
        "Disconnect %@?",
        "Disconnect this device",
        "Don't send anything sensitive yet. Compare again in person or on a call you trust.",
        "Edit",
        "Encrypted PDF",
        "End-to-end encrypted, post-quantum",
        "English",
        "Erase",
        "Erase Barking",
        "Erase backup",
        "Erase your backup from the network?",
        "Erasing…",
        "Everything on this iPhone will be erased. Your contacts will not be told. To get your identity back, you will need the 24-word phrase.",
        "Expired at %@. Checking with the relays at the next sync.",
        "Expired at %@. Couldn’t be confirmed with the relays.",
        "Expired before a relay accepted it. It never left this iPhone.",
        "Expired on %@ before a relay accepted it. It never left this iPhone.",
        "Export your recovery phrase",
        "Face ID, Touch ID or the iPhone's passcode opens it. Messages keep arriving; while it is locked, notifications only say “New message”.",
        "Fingerprint",
        "Français",
        "GIF",
        "GIFs",
        "GIFs and stickers",
        "Go on without your backup",
        "Go on without your backup?",
        "Hand over to %@ and disconnect",
        "Handing over to %@…",
        "Hidden",
        "Hidden (invitations)",
        "Hidden while the screen is recorded or the app is in the background.",
        "Hide",
        "History",
        "I wrote the 24 words down",
        "If %@ deleted you, a new invitation lets them add you back.",
        "If you change phones without a backup, your contacts can still reach you: their messages arrive as rescue copies. Whoever has your phrase can read these copies.",
        "Immediately",
        "In chats",
        "Instant wake-ups and previews",
        "Internet",
        "Internet relay · %@",
        "Introduces themselves as %@. This name is not verified.",
        "Invitation",
        "Invitation received %@",
        "Invitation resent · %@",
        "Invitation sent · %@",
        "Invitations",
        "Invite again",
        "It had already left: %@ will still receive it.",
        "It hasn’t left this iPhone. %@ won’t receive it.",
        "It receives the admin key, then removes this device.",
        "It waits on the relays until %@.",
        "It’s already on the network: %@ will still receive it.",
        "Keep",
        "Keep the password apart from the file, in your password manager or on paper.",
        "Kept 90 days after the last write.",
        "Language",
        "Last backup · %@",
        "Later",
        "Licenses",
        "Link a new device",
        "Link to an existing device",
        "Linked devices",
        "Load automatically ›",
        "Lock Barking",
        "Lock after",
        "Lock, wipe, rescue key",
        "Looking for your backup on the nodes…",
        "Make admin",
        "Media (settings)",
        "Message",
        "Message not delivered. Retry is in the actions.",
        "Message received by %@.",
        "Messages that get through. Even when the internet doesn't.",
        "More emoji",
        "My code",
        "My identity",
        "Name this device to continue.",
        "Network and relays",
        "Never backed up: messages, photos, invitations.",
        "Never in a screenshot or a notes app. The words bring back your identity; your contacts too if you turn on their backup.",
        "New message",
        "No answer · sent %@",
        "No central server",
        "No contacts yet",
        "No delay",
        "No device of %1$@ confirmed receipt. A rescue copy prepared on %2$@ has left: %1$@ can read it even on a new phone.",
        "No device of theirs ever received it.",
        "No invitation sent",
        "No invitations",
        "No messages yet",
        "No more invitations or messages from them. They aren’t told. You can unblock them in Settings.",
        "No phone number",
        "Nodes can see: an encrypted block whose size is rounded (16 KB to 1 MB), the time of each write, that these writes come from the same person, and the IP address of whoever writes. Not your identity, not your contacts.",
        "Not backed up yet",
        "Not backed up yet · no node reachable",
        "Not in the word list",
        "Not saved. Try again.",
        "Not sent. Try again in a moment.",
        "Nothing is sent. A new invitation brings it back.",
        "Nothing was pasted.",
        "Notifications",
        "OK",
        "Off (media)",
        "Off (backup)",
        "On · %@",
        "On · %@ sees your IP address",
        "One identity on several devices.",
        "One of the words is wrong. Check your copy.",
        "Only your admin device can link new ones",
        "Opens the message details.",
        "Opens the safety code.",
        "Opens your code.",
        "Password",
        "Password strength",
        "Paste the 24 words",
        "Pasted.",
        "Pasted. The clipboard was cleared.",
        "Path not recorded",
        "Pick one word per row.",
        "Press and hold for 2 seconds",
        "Print",
        "React",
        "Reaction not saved. Try again.",
        "Read the numbers aloud, in person or on a call you trust. If they match, nobody sits between you.",
        "Received",
        "Received on all their devices",
        "Recover (%lld/24)",
        "Recover with 24 words",
        "Recovery phrase",
        "Remove",
        "Remove %@",
        "Remove the avatar",
        "Remove the verified mark",
        "Removed device",
        "Reply",
        "Replying to %@",
        "Rescue copy dropped off",
        "Rescue copy prepared",
        "Rescue key and identity",
        "Protected by Face ID",
        "Not protected: no passcode on the iPhone",
        "Locked: its key is gone",
        "Lock again with your 24 words",
        "Resend",
        "Resend possible in %@",
        "Resend reaction",
        "Resend the invitation",
        "Retry",
        "Retry erasing",
        "Retry restore",
        "Safety code",
        "Same name as one of your contacts",
        "Same password again",
        "Save",
        "Saved",
        "Screenshot taken",
        "Sealed and saved on this iPhone",
        "Security",
        "See the 24 words again",
        "Send",
        "Send a message",
        "Send an invitation",
        "Send it again so your messages can reach them.",
        "Sending the request to your other devices…",
        "Sent from another of your devices",
        "Sent from another of your devices. Its delivery is tracked there.",
        "Set",
        "Set a passcode on the iPhone first",
        "Settings",
        "Show",
        "Show all",
        "Show in the list",
        "Show my code",
        "Show original",
        "Show them your code instead.",
        "Shown on your other devices, and to your contacts in your card.",
        "Shown only once: Barking does not keep the words.",
        "Something went wrong. Your data is safe.",
        "Suggest a strong password",
        "Suggested password",
        "The PDF is only as safe as its password: anyone who gets the file can try passwords offline, as fast as they like.",
        "The admin key is on its way to your other device.",
        "The app tries again by itself while it is open on the iPhone that holds your phrase.",
        "The clipboard holds no words.",
        "The contacts in your backup won’t come back. You can then turn on a new backup.",
        "The handover to %@ did not finish. Nothing was erased: this device is still your admin.",
        "The history is kept.",
        "The invitation was not sent",
        "The nodes didn’t answer. Your backup couldn’t be read, nothing is lost.",
        "The nodes holding it erase it. Your contacts stay on this phone.",
        "The numbers do not match",
        "The numbers match",
        "The removal could not start. Sync, then try again.",
        "The request has not left this iPhone yet. Nothing was erased: try again.",
        "The same code shows on all your linked devices: verifying here is enough.",
        "The transfer could not start. Sync, then try again.",
        "The two passwords differ.",
        "Their invitations and messages are dropped. They are not told.",
        "Their messages no longer reach you",
        "Their messages stop reaching you. They are not told.",
        "Their messages will no longer reach you and they leave your chats, on all your devices. They are not told. You can unblock them in Settings.",
        "These 24 words alone let you recover your identity on a new phone. Keep this page offline, somewhere safe. Anyone who reads it can become you.",
        "These 24 words do not match an identity.",
        "They aren’t told. If they invite you again, the invitation will come back here.",
        "They don't match",
        "This alias is already used",
        "This contact was removed. Nothing can be sent to them.",
        "This device",
        "This device was removed from your account",
        "This device will lose the admin key once the transfer is received.",
        "This device's name",
        "This message needs a newer version of Barking.",
        "Today",
        "Too easy to guess: use the suggestion or several random words.",
        "Too large",
        "Transfer pending",
        "Transparency",
        "Try again",
        "Turn off and erase from the network",
        "Turn on backup",
        "Type my own password",
        "Type your name to continue.",
        "Use %@?",
        "Verified",
        "Verify",
        "Verify now",
        "What this phone did, and who could see it",
        "What you write to %@ is end-to-end encrypted, post-quantum.",
        "Whoever has your phrase can read your contact list.",
        "Word %lld",
        "Word %lld is not in the word list.",
        "Write it down offline.",
        "Yesterday",
        "You",
        "You can react with 20 emoji at most on one message.",
        "You can turn it on once your backup is found",
        "Your backup was found but couldn’t be opened. Try again later.",
        "Your card is too large for an invitation",
        "Your contact list is over 1 MB and can’t be backed up.",
        "Your contacts weren’t backed up. Those who write to you will appear in Invitations. Add the others with their code.",
        "Your messages will reach them once it’s accepted.",
        "Your name",
        "Your name travels in your contact card. No phone number, no email.",
        "Your other device",
        "Your other devices",
        "Your other devices will remove this one, then everything on this iPhone will be erased.",
        "Your other devices · %@",
        "Your reaction · %@",
        "Your reaction · removed",
        "Your recovery phrase",
        "a sealed packet for a mailbox that changes every day. Not the sender, not the text. The IP address of whoever deposited it.",
        "a sealed packet for a mailbox that changes every day. Not the sender, not the text. The IP address of whoever fetched it.",
        "a sealed packet of %@ for a mailbox that changes every day. Not the sender, not the text. The IP address of whoever deposited it.",
        "added %@",
        "by NakoCorp · AGPL-3.0",
        "check",
        "copy encrypted · %@",
        "days",
        "decrypted · %@ · receipt queued",
        "deposited · %@",
        "everything: it is the recipient.",
        "everything: it is the sender.",
        "fetched · %@",
        "fingerprint",
        "hidden sender",
        "hours",
        "minutes",
        "new",
        "not delivered",
        "not recorded",
        "not yet",
        "on the network",
        "on the network %@",
        "pending",
        "receipt %@",
        "receipt received · %@",
        "receive, write, send",
        "received",
        "received %@",
        "sent %@",
        "step %lld of %lld",
        "strong",
        "strong, accepted",
        "synced %@",
        "synced copy · %@",
        "the message, encrypted between your own devices.",
        "this device",
        "too weak",
        "too weak, not accepted",
        "welcome",
        "wrote and encrypted",
        "wrote and encrypted · %@",
        "“%@”",
        "✓ verified · safety code matched",
    ]

    /// Keys of Localizable.stringsdict shown by the touched screens.
    private static let touchedScreenPluralKeys: [String] = [
        "%@, %@ and %lld others",
        "%lld contacts found. Barking is sending them your new card.",
        "%lld days",
        "%lld devices",
        "%lld devices · %@",
        "%lld had already left and will still be delivered.",
        "%lld had already left: %@ will still receive it.%lld",
        "%lld hours",
        "%lld invitations",
        "%lld messages received by %@.",
        "%lld messages waiting",
        "%lld messages waiting. You can read them once you accept.",
        "%lld new",
        "%lld nodes",
        "%lld words left to fill in.",
        "Backed up on %lld of 5 nodes",
        "Being erased: %lld nodes left",
        "Found %lld words; 24 are needed.",
        "Found %lld words; 24 are needed. The clipboard was cleared.",
        "Internet · %lld relays",
        "It already left for %lld of %@’s %lld devices: that one keeps it. The rest is cancelled.",
        "None of %@’s devices picked it up within %lld days. The relay erased it on %@.",
        "None of %@’s devices picked it up within %lld days. The relay erased it.",
        "Part of it had already left: %@ will receive it on %lld of their %lld devices.",
        "Possible in %lld h",
        "Received on %lld of %lld devices",
        "Received on %lld of %lld devices.",
    ]

    /// Every French text of a key: the value, or each plural form.
    private func frenchTexts(_ key: String, strings: NSDictionary, plurals: NSDictionary?) -> [String] {
        if let value = strings[key] as? String { return [value] }
        guard let entry = plurals?[key] as? NSDictionary else { return [] }
        return entry.allValues.flatMap { variable -> [String] in
            guard let rule = variable as? NSDictionary else { return [] }
            return ["zero", "one", "two", "few", "many", "other"].compactMap { rule[$0] as? String }
        }
    }

    /// The length of a French text for the « short label » rule: a
    /// placeholder counts for 10 characters, a name or a date, so that rows
    /// next to each other agree.
    private func labelLength(_ text: String) -> Int {
        text.replacing(/%(\d+\$)?(@|lld)/, with: String(repeating: "x", count: 10)).count
    }

    /// Ruling R50: the French of the whole app says « tu », in every value
    /// of Localizable and Log, strings and .stringsdict (every plural form).
    func testFrenchSpeaksTutoiementEverywhere() throws {
        var texts: [String: String] = [:]
        for name in ["Localizable", "Log"] {
            let strings = try XCTUnwrap(table("fr", name), name)
            let plurals = try XCTUnwrap(table("fr", name, "stringsdict"), name)
            for case let (key as String, value as String) in strings { texts["\(name)/\(key)"] = value }
            for case let (key as String, entry as NSDictionary) in plurals {
                for case let rule as NSDictionary in entry.allValues {
                    for case let (form as String, text as String) in rule where !form.hasPrefix("NSStringFormat") {
                        texts["\(name)/\(key)#\(form)"] = text
                    }
                }
                if let format = entry["NSStringLocalizedFormatKey"] as? String { texts["\(name)/\(key)#format"] = format }
            }
        }
        // The app's Info.plist texts and the Kit's own table, read from the sources.
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
        for path in ["Barking/fr.lproj/InfoPlist.strings", "BarkingKit/fr.lproj/Localizable.strings"] {
            let table = try XCTUnwrap(NSDictionary(contentsOf: root.appendingPathComponent(path)), path)
            XCTAssertGreaterThan(table.count, 0, path)
            for case let (key as String, value as String) in table { texts["\(path)/\(key)"] = value }
        }
        XCTAssertGreaterThan(texts.count, 600)
        for (key, text) in texts {
            XCTAssertNil(text.firstMatch(of: /(?i)\b(vous|votre|vos)\b/), "vouvoiement: \(key) → \(text)")
            for word in text.matches(of: /\b\p{L}+ez\b/) where !["chez", "assez", "nez"].contains(String(word.output).lowercased()) {
                XCTFail("vouvoiement (word in -ez): \(key) → \(text)")
            }
        }
    }

    /// The French copy of the touched screens speaks with one voice:
    /// « tu », no « Demande » for an invitation, « copie de secours » as the
    /// only term, French typography, and no full stop on a short label. The
    /// list of keys is explicit (what these screens display), not a prefix.
    func testTouchedScreensVoice() throws {
        let strings = try XCTUnwrap(table("fr"))
        let plurals = table("fr", "Localizable", "stringsdict")
        let imperativeEz = /\b\p{L}{3,}ez\b/
        var checked = 0
        for key in Self.touchedScreenKeys + Self.touchedScreenPluralKeys {
            let texts = frenchTexts(key, strings: strings, plurals: plurals)
            XCTAssertFalse(texts.isEmpty, "no French text for \(key)")
            for text in texts {
                checked += 1
                let at = "\(key) → \(text)"
                XCTAssertNil(text.firstMatch(of: /(?i)\b(vous|votre|vos)\b/), "vouvoiement: \(at)")
                // « Demande » (capital) for an invitation; « la demande » of a
                // device request and the verb « Demande d’abord » are fine.
                XCTAssertNil(text.firstMatch(of: /\bDemandes?\b(?! d’abord)/), "« Demande » for an invitation: \(at)")
                if let m = text.firstMatch(of: imperativeEz), !["chez", "assez"].contains(String(m.output).lowercased()) {
                    XCTFail("vouvoiement (imperative in -ez): \(at)")
                }
                XCTAssertFalse(text.contains("!"), "exclamation mark: \(at)")
                XCTAssertFalse(text.contains("'"), "straight apostrophe, use ’: \(at)")
                // U+00A0 before « : », U+202F before « ? » and « ! ».
                XCTAssertNil(text.firstMatch(of: /[^\u{00A0}]:(\s|$)/), "no U+00A0 before « : »: \(at)")
                XCTAssertNil(text.firstMatch(of: /[^\u{202F}][?!]/), "no U+202F before « ? »: \(at)")
                // Full stops: none on a short one-sentence label, one on every longer text.
                let sentences = text.replacing(/[.?!…]\s+/, with: "\u{0}").split(separator: "\u{0}")
                if !Self.voiceExceptions.contains(key), sentences.count == 1, labelLength(text) < 40 {
                    XCTAssertFalse(text.hasSuffix("."), "full stop on a short label: \(at)")
                }
                if sentences.count > 1 {
                    XCTAssertTrue(text.hasSuffix("."), "a text of several sentences ends with a full stop: \(at)")
                }
                // One term for the copy: « copie de secours » (and « clé de secours »,
                // the key); « Secours préparé » is the fixed label.
                let leftover = text.replacing(/(?i)copies? de secours|clé de secours|Secours préparé/, with: "")
                XCTAssertFalse(leftover.lowercased().contains("secours"), "« copie de secours » is the only term: \(at)")
            }
        }
        XCTAssertGreaterThan(checked, 400, "the list of keys shrank")
    }

    /// The share extension has its own tables (spec partie G, ruling "copy"):
    /// every English key has a French text, the ruling's table is there, and
    /// its Face ID and display name are in both languages.
    func testShareExtensionHasFrench() throws {
        let plugins = try XCTUnwrap(Bundle.main.builtInPlugInsURL)
        let ext = try XCTUnwrap(Bundle(url: plugins.appending(path: "ShareExtension.appex")), "ShareExtension.appex is embedded")
        func table(_ lang: String, _ name: String) throws -> [String: String] {
            let path = try XCTUnwrap(ext.path(forResource: name, ofType: "strings", inDirectory: nil, forLocalization: lang),
                                     "\(lang).lproj/\(name).strings")
            return try XCTUnwrap(NSDictionary(contentsOfFile: path) as? [String: String])
        }
        let en = try table("en", "Localizable")
        let fr = try table("fr", "Localizable")
        for key in en.keys {
            XCTAssertFalse((fr[key] ?? "").isEmpty, "no French for \(key)")
        }
        let expected: [String: String] = [
            "Barking": "Barking",
            "Send": "Envoyer",
            "Cancel": "Annuler",
            "Search": "Rechercher",
            "Recent": "Récents",
            "Add a caption": "Ajoute une légende",
            "Message": "Message",
            "Up to 5 recipients": "5 destinataires au plus",
            "Up to 10 items": "10 éléments au plus",
            "This item is over 200 MB": "Cet élément dépasse 200 Mo",
            "Couldn’t read this item": "Impossible de lire cet élément",
            "Not enough space on this iPhone": "Pas assez d’espace sur cet iPhone",
            "Too long": "Trop long",
            "Barking is busy. Try again in a moment.": "Barking est occupé. Réessaie dans un instant.",
            "Barking is locked": "Barking est verrouillé",
            "Unlock": "Déverrouiller",
            "Unlock Barking to share": "Déverrouille Barking pour partager",
            "Open Barking to get started": "Ouvre Barking pour commencer",
            "Close": "Fermer",
            "No conversations yet": "Aucune conversation pour l’instant",
            "No results": "Aucun résultat",
            "Remove": "Retirer",
            "%lld of %lld max": "%1$lld sur %2$lld max",
        ]
        for (key, value) in expected {
            XCTAssertNotNil(en[key], "English key missing: \(key)")
            XCTAssertEqual(fr[key], value, key)
        }
        let enInfo = try table("en", "InfoPlist")
        let frInfo = try table("fr", "InfoPlist")
        XCTAssertEqual(enInfo["NSFaceIDUsageDescription"], "Confirm it’s you to share with Barking")
        XCTAssertEqual(frInfo["NSFaceIDUsageDescription"], "Confirme que c’est toi pour partager avec Barking")
        XCTAssertEqual(enInfo["CFBundleDisplayName"], "Barking")
        XCTAssertEqual(frInfo["CFBundleDisplayName"], "Barking")
        XCTAssertNotNil(ext.object(forInfoDictionaryKey: "NSFaceIDUsageDescription"))
    }
}
