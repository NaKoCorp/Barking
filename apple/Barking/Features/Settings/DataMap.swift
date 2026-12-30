import Foundation

/// A point of the map "Who sees what": who holds or carries something of
/// this person's.
enum DataPoint: String, CaseIterable, Hashable {
    case you, relays, contact, wakeRelay, apple, media, admission

    /// The icon of its card.
    var icon: String {
        switch self {
        case .you: "device"
        case .relays: "network"
        case .contact: "people"
        case .wakeRelay: "bolt"
        case .apple: "bell"
        case .media: "smile"
        case .admission: "shield"
        }
    }

    /// Its word on the map: short, seven share the width of a small iPhone.
    func word(_ locale: Locale) -> String {
        let key: String.LocalizationValue = switch self {
        case .you: "map.you"
        case .relays: "map.relays"
        case .contact: "map.contact"
        case .wakeRelay: "map.wakeRelay"
        case .apple: "map.apple"
        case .media: "map.media"
        case .admission: "map.admission"
        }
        return DataMap.text(key, locale)
    }
}

/// Who sees what of this person, as Settings › Transparency says it: a value
/// made from the settings, without a view. Each sentence is a fact of the
/// documentation's Limits, Notifications, Settings and Admission pages: a
/// card may say less than they do, never more, and never sound safer.
struct DataMap: Equatable {
    enum State: Equatable {
        case on
        /// And why.
        case off(LocalizedStringResource)
        /// The setting could not be read: never taken for "off".
        case unavailable
    }

    struct Card: Equatable {
        let sees, not, canWorkOut, keeps: [String]
        /// What the project cannot promise about this point.
        let limit: String?
    }

    /// The copy of the contacts that nodes may hold.
    enum Backup: Equatable {
        case notHeld, held
        /// Off, and a node may still hold a copy: it has not confirmed the
        /// deletion.
        case erasing
        /// Off, on a device that does not manage it: the one that does may
        /// not say, on an earlier version, that a node still holds a copy.
        case managedElsewhere
    }

    private let wake: NotificationsState?
    private let subscribed: Bool?
    private let media: Bool?
    private let provider: String?
    private let backup: Backup?

    /// Nil: could not be read. `subscribed` is whether a node still holds a
    /// wake-up subscription, which can outlive the setting, and `provider`
    /// the media service's name.
    static func make(wake: NotificationsState?, subscribed: Bool?, media: Bool?, provider: String?, backup: Backup?) -> DataMap {
        DataMap(wake: wake, subscribed: subscribed, media: media, provider: provider, backup: backup)
    }

    fileprivate static func text(_ key: String.LocalizationValue, _ locale: Locale) -> String {
        String(localized: key, bundle: .strings(for: locale), locale: locale)
    }

    // MARK: State

    func state(_ p: DataPoint) -> State {
        switch p {
        case .you, .relays, .contact, .admission: .on
        case .wakeRelay, .apple: wakeState
        case .media:
            switch media {
            case true?: .on
            case false?: .off("GIFs, stickers, clips and memes from this service are turned off.")
            case nil: .unavailable
            }
        }
    }

    private var wakeState: State {
        switch wake {
        case .on: .on
        case .off: .off("Instant notifications are turned off.")
        case .denied: .off("Notifications are not allowed on this iPhone.")
        case .notAsked: .off("Barking has not asked to send notifications yet.")
        case .noRelay: .off("This build of the app has no wake-up relay.")
        case nil: .unavailable
        }
    }

    /// Whether the person can turn this point off: the others have no state
    /// to say.
    func hasSetting(_ p: DataPoint) -> Bool { p == .wakeRelay || p == .apple || p == .media }

    /// "off", "unavailable"; nil when on.
    func stateWord(_ p: DataPoint, locale: Locale) -> String? {
        switch state(p) {
        case .on: nil
        case .off: Self.text("map.off", locale)
        case .unavailable: Self.text("map.unavailable", locale)
        }
    }

    /// What VoiceOver says of its button beside its name.
    func spokenState(_ p: DataPoint, locale: Locale) -> String {
        stateWord(p, locale: locale) ?? (hasSetting(p) ? Self.text("map.on", locale) : "")
    }

    // MARK: Card

    func title(_ p: DataPoint, locale: Locale) -> String {
        switch p {
        case .you: Self.text("You, on this iPhone", locale)
        case .relays: Self.text("Relays", locale)
        case .contact: Self.text("Your contact", locale)
        case .wakeRelay: Self.text("Wake-up relay", locale)
        case .apple: Self.text("map.apple", locale)
        case .media: provider.map { Self.text("Media service: \($0)", locale) } ?? Self.text("Media service", locale)
        case .admission: Self.text("Admission desk, NakoCorp", locale)
        }
    }

    func card(_ p: DataPoint, locale: Locale) -> Card {
        func t(_ key: String.LocalizationValue) -> String { Self.text(key, locale) }
        let cooperation = t("Limit: a node that cooperates with the relay or with Apple can link a mailbox to this iPhone. Turning instant notifications off prevents it once the nodes have dropped your subscription.")
        switch p {
        case .you:
            return Card(sees: [t("Everything: your contacts and your messages, in an encrypted database.")], not: [], canWorkOut: [],
                        keeps: [t("The journal and the paths of messages: 30 days, never sent.")], limit: nil)
        case .relays:
            return relays(t)
        case .contact:
            return Card(sees: [t("What you send them, and your card: your name and the names of your devices.")], not: [], canWorkOut: [],
                        keeps: [t("A proof that you wrote each message, which can be shown to anyone."),
                                t("What their app keeps: Barking does not control it.")], limit: nil)
        case .wakeRelay:
            return Card(sees: [t("That a node asks to wake a token, which node, when, and whether it is for a message or a receipt."),
                               t("Your iPhone’s notification token.")],
                        not: [t("The sender, the content.")], canWorkOut: [],
                        keeps: [t("Nothing but counters in memory, says the project’s software.")], limit: cooperation)
        case .apple:
            return Card(sees: [t("That this iPhone receives a Barking notification, when, and whether it is for a message or a receipt.")],
                        not: [t("The sender, the content.")], canWorkOut: [], keeps: [t("Not known.")], limit: cooperation)
        case .media:
            return Card(sees: [t("Your IP address, your searches, and which GIFs, stickers, clips and memes you send and show, and when.")],
                        not: [t("Your messages, your contact list.")],
                        canWorkOut: [t("Who you exchange these items with, by matching requests."),
                                     t("Roughly where you are, from your IP address.")],
                        keeps: [t("Not known.")], limit: nil)
        case .admission:
            return Card(sees: [t("Which identity and which device ask for sending tokens, the device’s name, the day, and roughly how many.")],
                        not: [t("Your messages, your contacts, your IP address.")], canWorkOut: [],
                        keeps: [t("The day’s count, says the project’s software.")],
                        limit: t("Limit: the request goes through a node. If NakoCorp runs that node too, it can link your identity to your IP address."))
        }
    }

    /// Whether the relays hold a sealed token, nil when nobody can say. Off,
    /// the subscriptions are withdrawn node by node at the next syncs: a node
    /// not reached keeps its own until it expires.
    private var tokenHeld: Bool? {
        if wake == .on || subscribed == true { return true }
        return wake == nil || subscribed == nil ? nil : false
    }

    private func relays(_ t: (String.LocalizationValue) -> String) -> Card {
        var sees = [t("Sealed packets, their size, and mailboxes: a conversation’s changes every day."),
                    t("Whether a packet is a message or a receipt, and which message a receipt answers."),
                    t("Which mailboxes you ask for, and when."),
                    t("The IP address of whoever leaves a packet and of whoever fetches it.")]
        var keeps = [t("A message: 7 days at most.")]
        // 9 days: the app subscribes, for messages, mailboxes up to 7 days
        // ahead (`barking_net::push::HORIZON_DAYS`) until the day after
        // theirs, and for receipts, mailboxes up to today's until 8 days
        // after theirs (`expires_day`). Either ends with today + 8 at the
        // latest. `barking_node::wake::MAX_EXPIRY_DAYS` is only the nodes'
        // own bound, a day further.
        switch tokenHeld {
        case true?:
            sees.append(t("For instant notifications: a sealed token they cannot open, and the wake-up relay’s address."))
            keeps.append(t("The sealed token: 9 days at most after your iPhone last left it."))
        case nil:
            sees.append(t("For instant notifications, if a node keeps your subscription: a sealed token they cannot open, and the wake-up relay’s address."))
            keeps.append(t("A sealed token, if there is one: 9 days at most after your iPhone last left it."))
        case false?: break
        }
        switch backup {
        case .held?:
            sees.append(t("Contacts backup: an encrypted block of rounded size, the time of each write, the IP address of whoever writes, and that the writes come from one person."))
            keeps.append(t("The contacts backup: 90 days after the last write."))
        case .erasing?:
            sees.append(t("Contacts backup: being erased. A node that has not confirmed may still hold it. They see an encrypted block of rounded size, the time of each write, the IP address of whoever writes, and that the writes come from one person."))
            keeps.append(t("The contacts backup being erased: 90 days at most after the last write."))
        case nil:
            sees.append(t("Contacts backup: its state is unavailable. If there is one, they see an encrypted block of rounded size, the time of each write, the IP address of whoever writes, and that the writes come from one person."))
            keeps.append(t("A contacts backup, if there is one: 90 days after the last write."))
        case .managedElsewhere?:
            sees.append(t("Contacts backup: managed from the device that holds your phrase. If a node keeps a copy, they see an encrypted block of rounded size, the time of each write, the IP address of whoever writes, and that the writes come from one person."))
            keeps.append(t("A contacts backup, if there is one: 90 days after the last write."))
        case .notHeld?: break
        }
        return Card(sees: sees, not: [t("The text of your messages, your name.")],
                    canWorkOut: [t("That two IP addresses are in contact."), t("That several mailboxes belong to one person."),
                                 t("That a first message waits for you, if they hold your card.")],
                    keeps: keeps, limit: t("Limit: a relay run by someone else may keep more.") + "\n"
                        + t("If no relay answers, the app may download the backup relay list from www.nakocorp.com, unless you turned it off: GitHub, which hosts the site, then sees your IP address."))
    }

    // MARK: Its lines, as read

    /// A line of the card: a mark, a heading, what it says.
    struct Row: Equatable {
        enum Mark: Equatable { case off, unavailable, sees, not, canWorkOut, keeps }
        let mark: Mark
        let heading: String
        let lines: [String]
    }

    /// Off, the card says why, then what the point would see.
    func rows(_ p: DataPoint, locale: Locale) -> [Row] {
        func t(_ key: String.LocalizationValue) -> String { Self.text(key, locale) }
        let card = card(p, locale: locale)
        var rows: [Row] = []
        var would = false
        switch state(p) {
        case .on: break
        case .off(var why):
            would = true
            why.locale = locale
            rows.append(Row(mark: .off, heading: t("map.card.off"), lines: [String(localized: why)] + (p != .media && tokenHeld != false
                                ? [t("As long as a node keeps your subscription, it can still ask for a wake-up.")] : [])))
        case .unavailable:
            rows.append(Row(mark: .unavailable, heading: t("map.card.unavailable"),
                            lines: [t("This setting could not be read. If it is on, here is what applies.")]))
        }
        let parts: [(Row.Mark, String.LocalizationValue, [String])] = [
            (.sees, p == .you ? "map.card.sees.you" : p == .relays ? "map.card.sees.many" : would ? "map.card.sees.would" : "map.card.sees", card.sees),
            (.not, p == .relays ? "map.card.not.many" : would ? "map.card.not.would" : "map.card.not", card.not),
            (.canWorkOut, p == .relays ? "map.card.canWorkOut.many" : would ? "map.card.canWorkOut.would" : "map.card.canWorkOut", card.canWorkOut),
            (.keeps, p == .relays ? "map.card.keeps.many" : p == .you ? "map.card.keeps.you" : would ? "map.card.keeps.would" : "map.card.keeps", card.keeps),
        ]
        for (mark, heading, lines) in parts where !lines.isEmpty {
            rows.append(Row(mark: mark, heading: t(heading), lines: lines))
        }
        return rows
    }
}
