import SwiftUI
import XCTest
@testable import Barking
@testable import BarkingKit

/// Settings › Transparency, the map "Who sees what": each sentence of its
/// cards in both languages, the state of each point, its drawing and its
/// buttons.
@MainActor
final class DataMapTests: XCTestCase {
    private let en = Locale(identifier: "en_US"), fr = Locale(identifier: "fr_FR")

    private func map(wake: NotificationsState? = .on, subscribed: Bool? = true, media: Bool? = true, provider: String? = "Klipy",
                     backup: DataMap.Backup? = .notHeld) -> DataMap {
        .make(wake: wake, subscribed: subscribed, media: media, provider: provider, backup: backup)
    }

    private func expect(_ p: DataPoint, _ part: KeyPath<DataMap.Card, [String]>, _ english: [String], _ french: [String],
                        in map: DataMap? = nil, line: UInt = #line) {
        let map = map ?? self.map()
        XCTAssertEqual(map.card(p, locale: en)[keyPath: part], english, line: line)
        XCTAssertEqual(map.card(p, locale: fr)[keyPath: part].map(plain), french, line: line)
    }

    /// French with plain spaces, as the tests write it.
    private func plain(_ text: String) -> String { text.replacingOccurrences(of: "\u{a0}", with: " ") }

    // MARK: The cards

    func testYou() {
        expect(.you, \.sees, ["Everything: your contacts and your messages, in an encrypted database."],
               ["Tout : tes contacts et tes messages, dans une base de données chiffrée."])
        expect(.you, \.not, [], [])
        expect(.you, \.canWorkOut, [], [])
        expect(.you, \.keeps, ["The journal and the paths of messages: 30 days, never sent."],
               ["Le journal et les trajets des messages : 30 jours, jamais envoyés."])
    }

    func testRelays() {
        expect(.relays, \.sees,
               ["Sealed packets, their size, and mailboxes: a conversation’s changes every day.",
                "Whether a packet is a message or a receipt, and which message a receipt answers.",
                "Which mailboxes you ask for, and when.",
                "The IP address of whoever leaves a packet and of whoever fetches it.",
                "For instant notifications: a sealed token they cannot open, and the wake-up relay’s address."],
               ["Des paquets scellés, leur taille, et des boîtes aux lettres : celle d’une discussion change chaque jour.",
                "Si un paquet est un message ou un accusé de réception, et à quel message l’accusé répond.",
                "Quelles boîtes aux lettres tu demandes, et quand.",
                "L’adresse IP de qui dépose un paquet et de qui le relève.",
                "Pour les notifications instantanées : un jeton scellé qu’ils ne peuvent pas ouvrir, et l’adresse du relais de réveil."])
        expect(.relays, \.not, ["The text of your messages, your name."], ["Le texte de tes messages, ton nom."])
        expect(.relays, \.canWorkOut,
               ["That two IP addresses are in contact.", "That several mailboxes belong to one person.",
                "That a first message waits for you, if they hold your card."],
               ["Que deux adresses IP sont en contact.", "Que plusieurs boîtes aux lettres sont à une même personne.",
                "Qu’un premier message t’attend, s’ils ont ta carte."])
        expect(.relays, \.keeps, ["A message: 7 days at most.", "The sealed token: 9 days at most after your iPhone last left it."],
               ["Un message : 7 jours au plus.", "Le jeton scellé : 9 jours au plus après le dernier dépôt par ton iPhone."])
        XCTAssertEqual(MessageSheetModel.lifetimeDays, 7)
        XCTAssertEqual(map().card(.relays, locale: en).limit, "Limit: a relay run by someone else may keep more.\n"
                       + "If no relay answers, the app may download the backup relay list from www.nakocorp.com, unless you turned it off: GitHub, which hosts the site, then sees your IP address.")
        XCTAssertEqual(plain(map().card(.relays, locale: fr).limit ?? ""), "Limite : un relais géré par quelqu’un d’autre peut garder plus.\n"
                       + "Si aucun relais ne répond, l’app peut télécharger la liste de secours sur www.nakocorp.com, sauf si tu l’as désactivée : GitHub, qui héberge le site, voit alors ton adresse IP.")
    }

    func testContact() {
        expect(.contact, \.sees, ["What you send them, and your card: your name and the names of your devices."],
               ["Ce que tu lui envoies, et ta carte : ton nom et les noms de tes appareils."])
        expect(.contact, \.not, [], [])
        expect(.contact, \.canWorkOut, [], [])
        expect(.contact, \.keeps,
               ["A proof that you wrote each message, which can be shown to anyone.", "What their app keeps: Barking does not control it."],
               ["Une preuve que tu as écrit chaque message, qui peut être montrée à n’importe qui.",
                "Ce que son app garde : Barking ne le contrôle pas."])
    }

    func testWakeRelay() {
        expect(.wakeRelay, \.sees,
               ["That a node asks to wake a token, which node, when, and whether it is for a message or a receipt.",
                "Your iPhone’s notification token."],
               ["Qu’un nœud demande de réveiller un jeton, quel nœud, quand, et si c’est pour un message ou un accusé de réception.",
                "Le jeton de notification de ton iPhone."])
        expect(.wakeRelay, \.not, ["The sender, the content."], ["L’expéditeur, le contenu."])
        expect(.wakeRelay, \.canWorkOut, [], [])
        expect(.wakeRelay, \.keeps, ["Nothing but counters in memory, says the project’s software."],
               ["Rien que des compteurs en mémoire, d’après le logiciel du projet."])
    }

    func testApple() {
        expect(.apple, \.sees, ["That this iPhone receives a Barking notification, when, and whether it is for a message or a receipt."],
               ["Que cet iPhone reçoit une notification Barking, quand, et si c’est pour un message ou un accusé de réception."])
        expect(.apple, \.not, ["The sender, the content."], ["L’expéditeur, le contenu."])
        expect(.apple, \.canWorkOut, [], [])
        expect(.apple, \.keeps, ["Not known."], ["On ne le sait pas."])
    }

    /// The sentence on a node that cooperates with them stays in sight.
    func testTheLimitOfTheWakeUps() {
        for point in [DataPoint.wakeRelay, .apple] {
            for wake in [NotificationsState.on, .off, .notAsked, .denied, .noRelay, nil] {
                let map = map(wake: wake)
                XCTAssertEqual(map.card(point, locale: en).limit,
                               "Limit: a node that cooperates with the relay or with Apple can link a mailbox to this iPhone. Turning instant notifications off prevents it once the nodes have dropped your subscription.")
                XCTAssertEqual(plain(map.card(point, locale: fr).limit ?? ""),
                               "Limite : un nœud qui coopère avec le relais ou avec Apple peut relier une boîte aux lettres à cet iPhone. Désactiver les notifications instantanées l’empêche une fois que les nœuds ont retiré ton abonnement.")
            }
        }
    }

    func testMedia() {
        expect(.media, \.sees, ["Your IP address, your searches, and which GIFs, stickers, clips and memes you send and show, and when."],
               ["Ton adresse IP, tes recherches, et les GIF, stickers, clips et mèmes que tu envoies et affiches, et quand."])
        expect(.media, \.not, ["Your messages, your contact list."], ["Tes messages, ta liste de contacts."])
        expect(.media, \.canWorkOut,
               ["Who you exchange these items with, by matching requests.", "Roughly where you are, from your IP address."],
               ["Avec qui tu échanges ces éléments, en recoupant les demandes.", "À peu près où tu es, d’après ton adresse IP."])
        expect(.media, \.keeps, ["Not known."], ["On ne le sait pas."])
        XCTAssertEqual(map().title(.media, locale: en), "Media service: Klipy")
        XCTAssertEqual(plain(map().title(.media, locale: fr)), "Service de médias : Klipy")
        XCTAssertEqual(map(provider: nil).title(.media, locale: en), "Media service")
        XCTAssertEqual(map(provider: nil).title(.media, locale: fr), "Service de médias")
    }

    func testAdmission() {
        expect(.admission, \.sees,
               ["Which identity and which device ask for sending tokens, the device’s name, the day, and roughly how many."],
               ["Quelle identité et quel appareil demandent des jetons d’envoi, le nom de l’appareil, le jour, et à peu près combien."])
        expect(.admission, \.not, ["Your messages, your contacts, your IP address."], ["Tes messages, tes contacts, ton adresse IP."])
        expect(.admission, \.canWorkOut, [], [])
        expect(.admission, \.keeps, ["The day’s count, says the project’s software."],
               ["Le compte du jour, d’après le logiciel du projet."])
        XCTAssertEqual(map().card(.admission, locale: en).limit,
                       "Limit: the request goes through a node. If NakoCorp runs that node too, it can link your identity to your IP address.")
        XCTAssertEqual(plain(map().card(.admission, locale: fr).limit ?? ""),
                       "Limite : la demande passe par un nœud. Si NakoCorp gère aussi ce nœud, elle peut relier ton identité à ton adresse IP.")
        XCTAssertEqual(map().title(.admission, locale: en), "Admission desk, NakoCorp")
        XCTAssertEqual(map().title(.admission, locale: fr), "Guichet d’admission, NakoCorp")
    }

    // MARK: The settings

    func testTheBackupAddsItsLinesToTheRelays() {
        let off = map()
        for (backup, sees, keeps) in [
            (.held, ["Contacts backup: an encrypted block of rounded size, the time of each write, the IP address of whoever writes, and that the writes come from one person.",
                    "Sauvegarde des contacts : un bloc chiffré de taille arrondie, l’heure de chaque écriture, l’adresse IP de qui écrit, et que les écritures viennent d’une même personne."],
             ["The contacts backup: 90 days after the last write.", "La sauvegarde des contacts : 90 jours après la dernière écriture."]),
            (.erasing, ["Contacts backup: being erased. A node that has not confirmed may still hold it. They see an encrypted block of rounded size, the time of each write, the IP address of whoever writes, and that the writes come from one person.",
                        "Sauvegarde des contacts : en cours d’effacement. Un nœud qui n’a pas confirmé peut encore la garder. Ils voient un bloc chiffré de taille arrondie, l’heure de chaque écriture, l’adresse IP de qui écrit, et que les écritures viennent d’une même personne."],
             ["The contacts backup being erased: 90 days at most after the last write.",
              "La sauvegarde des contacts en cours d’effacement : 90 jours au plus après la dernière écriture."]),
            (nil, ["Contacts backup: its state is unavailable. If there is one, they see an encrypted block of rounded size, the time of each write, the IP address of whoever writes, and that the writes come from one person.",
                   "Sauvegarde des contacts : son état est indisponible. S’il y en a une, ils voient un bloc chiffré de taille arrondie, l’heure de chaque écriture, l’adresse IP de qui écrit, et que les écritures viennent d’une même personne."],
             ["A contacts backup, if there is one: 90 days after the last write.",
              "Une sauvegarde des contacts, s’il y en a une : 90 jours après la dernière écriture."]),
            (.managedElsewhere, ["Contacts backup: managed from the device that holds your phrase. If a node keeps a copy, they see an encrypted block of rounded size, the time of each write, the IP address of whoever writes, and that the writes come from one person.",
                                 "Sauvegarde des contacts : gérée depuis l’appareil qui détient ta phrase. Si un nœud en garde une copie, ils voient un bloc chiffré de taille arrondie, l’heure de chaque écriture, l’adresse IP de qui écrit, et que les écritures viennent d’une même personne."],
             ["A contacts backup, if there is one: 90 days after the last write.",
              "Une sauvegarde des contacts, s’il y en a une : 90 jours après la dernière écriture."]),
        ] as [(DataMap.Backup?, [String], [String])] {
            let map = map(backup: backup)
            for (i, locale) in [en, fr].enumerated() {
                let (before, after) = (off.card(.relays, locale: locale), map.card(.relays, locale: locale))
                XCTAssertEqual(after.sees.map(plain), (before.sees + [sees[i]]).map(plain))
                XCTAssertEqual(after.keeps.map(plain), (before.keeps + [keeps[i]]).map(plain))
            }
            for point in DataPoint.allCases where point != .relays {
                XCTAssertEqual(map.card(point, locale: en), off.card(point, locale: en), "\(point)")
            }
        }
    }

    /// The relays may hold a token as long as one of them keeps the
    /// subscription, whatever the setting says now; not known, the card says
    /// "if".
    func testTheTokenOfTheRelaysFollowsTheSubscriptions() {
        let sure = ["For instant notifications: a sealed token they cannot open, and the wake-up relay’s address.",
                    "The sealed token: 9 days at most after your iPhone last left it.",
                    "Pour les notifications instantanées : un jeton scellé qu’ils ne peuvent pas ouvrir, et l’adresse du relais de réveil.",
                    "Le jeton scellé : 9 jours au plus après le dernier dépôt par ton iPhone."]
        let maybe = ["For instant notifications, if a node keeps your subscription: a sealed token they cannot open, and the wake-up relay’s address.",
                     "A sealed token, if there is one: 9 days at most after your iPhone last left it.",
                     "Pour les notifications instantanées, si un nœud garde ton abonnement : un jeton scellé qu’ils ne peuvent pas ouvrir, et l’adresse du relais de réveil.",
                     "Un jeton scellé, s’il y en a un : 9 jours au plus après le dernier dépôt par ton iPhone."]
        var cases: [(NotificationsState?, Bool?, [String]?)] = [
            (.on, true, sure), (.on, false, sure), (.on, nil, sure), (nil, true, sure), (nil, false, maybe), (nil, nil, maybe),
        ]
        for wake in [NotificationsState.off, .denied, .notAsked, .noRelay] {
            cases += [(wake, true, sure), (wake, false, nil), (wake, nil, maybe)]
        }
        for (wake, subscribed, expected) in cases {
            let name = "\(String(describing: wake)) \(String(describing: subscribed))"
            let (a, b) = (map(wake: wake, subscribed: subscribed).card(.relays, locale: en),
                          map(wake: wake, subscribed: subscribed).card(.relays, locale: fr))
            let found = (a.sees + a.keeps + b.sees + b.keeps).map(plain).filter { $0.contains("sealed token") || $0.contains("jeton scellé") }
            XCTAssertEqual(found, expected ?? [], name)
        }
    }

    func testEverySettingOn() {
        for point in DataPoint.allCases {
            XCTAssertEqual(map().state(point), .on, "\(point)")
            XCTAssertNil(map().stateWord(point, locale: en))
            XCTAssertNotEqual(map().rows(point, locale: en).first?.mark, .off)
        }
        XCTAssertEqual(map().spokenState(.apple, locale: en), "on")
        XCTAssertEqual(map().spokenState(.relays, locale: en), "", "no setting turns the relays off")
    }

    /// An off point says why, then what it would see.
    func testWhatIsOffSaysWhy() {
        let held = ["As long as a node keeps your subscription, it can still ask for a wake-up.",
                    "Tant qu’un nœud garde ton abonnement, il peut encore demander un réveil."]
        let wakes: [(NotificationsState, [String])] = [
            (.off, ["Instant notifications are turned off.", "Les notifications instantanées sont désactivées."]),
            (.denied, ["Notifications are not allowed on this iPhone.", "Les notifications ne sont pas autorisées sur cet iPhone."]),
            (.notAsked, ["Barking has not asked to send notifications yet.", "Barking n’a pas encore demandé à envoyer des notifications."]),
            (.noRelay, ["This build of the app has no wake-up relay.", "Cette version de l’app n’a pas de relais de réveil."]),
        ]
        var cases: [(DataPoint, DataMap, [[String]])] = []
        for (wake, why) in wakes {
            for point in [DataPoint.wakeRelay, .apple] {
                cases.append((point, map(wake: wake, subscribed: false), why.map { [$0] }))
                // A node left, or the nodes not read.
                for subscribed in [true, nil] as [Bool?] {
                    cases.append((point, map(wake: wake, subscribed: subscribed), [[why[0], held[0]], [why[1], held[1]]]))
                }
            }
        }
        cases.append((.media, map(media: false), [["GIFs, stickers, clips and memes from this service are turned off."],
                                                  ["Les GIF, stickers, clips et mèmes de ce service sont désactivés."]]))
        for (point, map, why) in cases {
            guard case .off = map.state(point) else { XCTFail("\(point) is \(map.state(point))"); continue }
            for (i, locale) in [en, fr].enumerated() {
                let rows = map.rows(point, locale: locale)
                XCTAssertEqual(rows.first?.mark, .off)
                XCTAssertEqual(rows.first?.lines, why[i])
                XCTAssertEqual(rows.dropFirst().first?.heading, ["Would see", "Verrait"][i])
                XCTAssertEqual(rows.dropFirst().first?.lines, map.card(point, locale: locale).sees)
                XCTAssertEqual(map.stateWord(point, locale: locale), ["off", "éteint"][i])
            }
            let others = DataPoint.allCases.filter { $0 != point && !(map.state(point) == map.state($0)) }
            for other in others { XCTAssertEqual(map.state(other), .on, "\(other) with \(point) off") }
        }
    }

    /// Not read is "unavailable", never "off" nor on.
    func testWhatIsNotReadIsUnavailable() {
        for (map, points) in [(map(wake: nil), [DataPoint.wakeRelay, .apple]), (map(media: nil), [.media]),
                              (map(media: nil, provider: nil), [.media])] {
            for point in DataPoint.allCases {
                XCTAssertEqual(map.state(point), points.contains(point) ? .unavailable : .on, "\(point)")
            }
            for point in points {
                for (i, locale) in [en, fr].enumerated() {
                    let rows = map.rows(point, locale: locale)
                    XCTAssertEqual(rows.first, .init(mark: .unavailable, heading: ["Unavailable", "Indisponible"][i],
                                                     lines: [["This setting could not be read. If it is on, here is what applies.",
                                                              "Ce réglage n’a pas pu être lu. S’il est activé, voici ce qui s’applique."][i]]))
                    XCTAssertEqual(rows.dropFirst().first?.heading, ["Sees", "Voit"][i])
                    XCTAssertEqual(map.spokenState(point, locale: locale), ["unavailable", "indisponible"][i])
                }
            }
        }
    }

    /// Every word is translated, and says "tu", in every state.
    func testEveryTextIsInBothLanguages() {
        let same: Set<String> = ["Apple", "contact", "Contact"]
        for map in [map(), map(wake: .off, media: false, backup: .held), map(wake: nil, subscribed: nil, media: nil, provider: nil, backup: nil),
                    map(wake: .denied, subscribed: nil, backup: .managedElsewhere)] {
            for point in DataPoint.allCases {
                let texts = [en, fr].map { locale -> [String] in
                    let rows = map.rows(point, locale: locale)
                    return [point.word(locale), map.title(point, locale: locale)] + rows.flatMap { [$0.heading] + $0.lines }
                        + [map.card(point, locale: locale).limit].compactMap(\.self)
                }
                XCTAssertEqual(texts[0].count, texts[1].count)
                for (english, french) in zip(texts[0], texts[1]) where !same.contains(english) {
                    XCTAssertNotEqual(english, french)
                    XCTAssertFalse((english + french).contains("map."), "\(english) \(french)")
                    XCTAssertFalse((english + french).contains("—"), "\(english) \(french)")
                    XCTAssertNil(french.range(of: #"\b(vous|votre|vos)\b"#, options: [.regularExpression, .caseInsensitive]), french)
                }
            }
        }
    }

    // MARK: The drawing

    func testThePictogramsAreTheIcons() throws {
        for (point, rows) in DataMapShape.pictograms {
            let image = try XCTUnwrap(UIImage(named: "icon-\(point.icon)")?.cgImage, "\(point)")
            let side = image.width / 12
            var pixels = [UInt8](repeating: 0, count: image.width * image.height * 4)
            let context = try XCTUnwrap(CGContext(data: &pixels, width: image.width, height: image.height, bitsPerComponent: 8,
                                                  bytesPerRow: image.width * 4, space: CGColorSpaceCreateDeviceRGB(),
                                                  bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
            context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
            let drawn = (0..<12).map { y in
                String((0..<12).map { x in pixels[((y * side + side / 2) * image.width + x * side + side / 2) * 4 + 3] > 127 ? "#" : "." })
            }
            XCTAssertEqual(rows, drawn, "\(point)")
        }
    }

    private func kinds(_ drawing: SkyDrawing, at time: TimeInterval = .infinity) -> [SkyDrawing.Place: SkyKind] {
        Dictionary(uniqueKeysWithValues: drawing.dots(at: time).map { (.init(x: $0.x, y: $0.y), $0.kind) })
    }

    /// The point lights at once, its links one step later, and no other.
    func testTheSelectionLightsAPointAndItsLinks() {
        for point in DataPoint.allCases {
            let drawing = SkyDrawing.dataMap(map(), selected: point)
            let (before, after) = (kinds(drawing, at: 0), kinds(drawing))
            for other in DataPoint.allCases {
                for cell in DataMapShape.cells(other) {
                    XCTAssertEqual(before[cell] == .received, other == point, "\(other) with \(point)")
                    XCTAssertEqual(after[cell], before[cell])
                }
            }
            for link in DataMapShape.links {
                let mine = link.from == point || link.to == point
                for cell in link.cells {
                    XCTAssertEqual(before[cell], .ahead)
                    XCTAssertEqual(after[cell], mine ? .route : .ahead, "\(link.from) \(link.to) with \(point)")
                }
            }
        }
    }

    /// Off or unavailable: dim, and no link, even when it is selected.
    func testWhatIsNotOnIsDimAndHasNoLink() {
        for map in [map(wake: .off, media: false), map(wake: nil, media: nil)] {
            for selected in DataPoint.allCases {
                let dots = kinds(.dataMap(map, selected: selected))
                for point in DataPoint.allCases {
                    let dim = map.hasSetting(point)
                    for cell in DataMapShape.cells(point) { XCTAssertEqual(dots[cell] == .pictoDim, dim, "\(point)") }
                }
                for link in DataMapShape.links {
                    let drawn = !map.hasSetting(link.from) && !map.hasSetting(link.to)
                    for cell in link.cells { XCTAssertEqual(dots[cell] != nil, drawn, "\(link.from) \(link.to)") }
                }
            }
        }
    }

    // MARK: Its buttons

    /// Seven targets of 44 pt that never meet, and no word cut, on the
    /// smallest iPhone: at the default size in every state, beside the word
    /// or under it.
    func testTheTargetsAndTheWords() throws {
        let maps = [map(), map(wake: .off, media: false), map(wake: nil, media: nil), map(wake: .off, media: nil)]
        for map in maps {
            for locale in [en, fr] {
                for size in DynamicTypeSize.allCases where size <= .large {
                    let layouts = [false, true].compactMap { DataMapLayout(map, stacked: $0, locale: locale, typeSize: size) }
                    let layout = try XCTUnwrap(layouts.first { $0.width <= 335 }, "\(locale.identifier) \(size)")
                    XCTAssertEqual(layout.places.count, 7)
                    let places = Array(layout.places.values)
                    for (i, place) in places.enumerated() {
                        XCTAssertGreaterThanOrEqual(place.target.width, 44)
                        XCTAssertGreaterThanOrEqual(place.target.height, 44)
                        XCTAssertTrue(place.target.contains(place.plate))
                        for other in places.dropFirst(i + 1) { XCTAssertFalse(place.target.intersects(other.target)) }
                    }
                }
            }
        }
        // At the default size the state stands beside its word, on one line:
        // the words only go under each other where that does not fit.
        let off = map(wake: .off, media: false)
        for locale in [en, fr] {
            XCTAssertLessThanOrEqual(try XCTUnwrap(DataMapLayout(off, stacked: false, locale: locale, typeSize: .large)).width, 335)
        }
    }

    private struct Host: View {
        let map: DataMap?
        @State var selected = DataPoint.relays
        var body: some View { ScrollView { DataMapView(map: map, selected: $selected).padding(.horizontal, 20) }.frame(width: 375) }
    }

    /// The buttons have a name, a state and a selection; the card follows.
    func testWhatVoiceOverReads() throws {
        let host = AccessibilityProbe.host(Host(map: map(wake: .off)).environment(\.locale, en))
        func button(_ label: String) throws -> NSObject { try XCTUnwrap(AccessibilityProbe.find(label, in: host), label) }
        XCTAssertTrue(try button("Your contact").accessibilityTraits.contains(.button))
        XCTAssertFalse(try button("Your contact").accessibilityTraits.contains(.selected))
        XCTAssertEqual(try button("Apple").accessibilityValue, "off")
        XCTAssertEqual(try button("Media service: Klipy").accessibilityValue, "on")
        XCTAssertNotNil(AccessibilityProbe.find("Keep, A message: 7 days at most., The sealed token: 9 days at most after your iPhone last left it.", in: host), "the relays come first")
        XCTAssertTrue(try button("Your contact").accessibilityActivate())
        RunLoop.main.run(until: Date().addingTimeInterval(0.4))
        XCTAssertTrue(try button("Your contact").accessibilityTraits.contains(.selected))
        XCTAssertNotNil(AccessibilityProbe.find("Keeps, A proof that you wrote each message, which can be shown to anyone., What their app keeps: Barking does not control it.", in: host))
        XCTAssertEqual(DataMapView.announcement(map(wake: .off), .contact, locale: en),
                       "Your contact. Sees. What you send them, and your card: your name and the names of your devices.")
    }

    /// Before the settings are read, only that they are being read: nothing
    /// is said of the points, nor can be touched.
    func testOnlyTheReadingIsSaidBeforeTheSettingsAreRead() {
        for (locale, reading) in [(en, "Reading your settings…"), (fr, "Lecture de tes réglages…")] {
            let host = AccessibilityProbe.host(Host(map: nil).environment(\.locale, locale))
            RunLoop.main.run(until: Date().addingTimeInterval(0.4))
            XCTAssertNil(AccessibilityProbe.find(map().title(.relays, locale: locale), in: host))
            XCTAssertNotNil(AccessibilityProbe.find(reading, in: host))
        }
        let read = AccessibilityProbe.host(Host(map: map()).environment(\.locale, en))
        XCTAssertNil(AccessibilityProbe.find("Reading your settings…", in: read))
    }

    /// At the accessibility sizes, seven cards and no map.
    func testTheCardsAloneAtTheLargestSizes() {
        let host = AccessibilityProbe.host(Host(map: map()).environment(\.locale, en).dynamicTypeSize(.accessibility3))
        for point in DataPoint.allCases {
            let title = AccessibilityProbe.find(map().title(point, locale: en), in: host)
            XCTAssertNotNil(title, "\(point)")
            XCTAssertEqual(title?.accessibilityTraits.contains(.button), false, "\(point)")
        }
    }

    private final class Phase: ObservableObject { @Published var now = ScenePhase.active }

    private struct Page: View {
        @ObservedObject var phase: Phase
        let core: CoreService
        var body: some View { TransparencyView(core: core, opening: .media).environment(\.scenePhase, phase.now) }
    }

    /// A read that failed is made again when the app comes back.
    func testTheSettingsAreReadAgainWhenTheAppComesBack() throws {
        let device = FakeDevice(), phase = Phase()
        device.gifSettingsError = BarkingError.Storage(detail: "locked")
        let host = AccessibilityProbe.host(Page(phase: phase, core: CoreService(device: device, runner: DirectRunner()))
            .environment(\.locale, en))
        func media() -> String? {
            RunLoop.main.run(until: Date().addingTimeInterval(0.5))
            return AccessibilityProbe.find("Media service: Klipy", in: host)?.accessibilityValue
        }
        XCTAssertEqual(media(), "unavailable")
        device.gifSettingsError = nil
        phase.now = .background
        XCTAssertEqual(media(), "unavailable")
        phase.now = .active
        XCTAssertEqual(media(), "off")
    }

    private final class Opening: ObservableObject {
        @Published var map: DataMap?
        @Published var size = DynamicTypeSize.large
        @Published var toReveal: DataPoint? = .apple
        var revealed: [DataPoint] = []
    }

    private struct Opened: View {
        @ObservedObject var state: Opening
        @State private var selected = DataPoint.apple
        var body: some View {
            ScrollView {
                DataMapView(map: state.map, selected: $selected, toReveal: $state.toReveal) { state.revealed.append($0) }
                    .padding(.horizontal, 20)
            }
            .frame(width: 375)
            .dynamicTypeSize(state.size)
        }
    }

    /// A link brings its card into view as the page opens, and never again:
    /// not when the cards replace the map later, nor when they come back.
    func testTheCardIsRevealedOnlyAsThePageOpens() {
        func wait() { RunLoop.main.run(until: Date().addingTimeInterval(0.4)) }
        for (size, expected) in [(DynamicTypeSize.large, []), (.accessibility3, [.apple])] as [(DynamicTypeSize, [DataPoint])] {
            let state = Opening()
            state.size = size
            let host = AccessibilityProbe.host(Opened(state: state).environment(\.locale, en))
            XCTAssertEqual(state.toReveal, .apple, "\(size): kept until the settings are read")
            XCTAssertEqual(state.revealed, [])
            state.map = map()
            wait()
            XCTAssertEqual(state.revealed, expected, "\(size)")
            XCTAssertNil(state.toReveal, "\(size)")
            for next in [DynamicTypeSize.accessibility3, .large, .accessibility3] {
                state.size = next
                wait()
                let isMap = AccessibilityProbe.find("Apple", in: host)?.accessibilityTraits.contains(.button)
                XCTAssertEqual(isMap, next == .large)
                XCTAssertEqual(state.revealed, expected, "opened at \(size), then \(next)")
            }
        }
    }
}
