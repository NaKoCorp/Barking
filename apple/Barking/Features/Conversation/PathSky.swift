import BarkingKit
import Foundation

/// What the sky of a message's path may show: only what this phone recorded.
/// What it does not know is left out, or said in a note; it is never drawn.
struct PathSky: Equatable, Sendable {
    enum Direction: Sendable { case sent, received }

    /// A relay that took the message, or that it was fetched from.
    struct Relay: Equatable, Sendable {
        let node: String
        /// It accepted the message, whose lifetime is not over, and nothing
        /// this phone knows says it is gone. A pickup since the last sync is
        /// not known here: say that it can wait there, not that it does.
        let keeps: Bool
    }

    /// What the drawing leaves out, in a line under it.
    enum Note: Equatable, Sendable {
        case relayNotRecorded, pickupUnknown, senderRelaysUnknown
        case others(Int)
    }

    static let maxRelays = 3

    let direction: Direction
    /// At most `maxRelays`, distinct, in the order of the steps.
    let relays: [Relay]
    /// Relays recorded but not drawn.
    let others: Int
    /// The receiving phone shines: a receipt was verified, or this phone
    /// opened the message.
    let arrived: Bool
    let notes: [Note]

    // MARK: From what is recorded

    /// A message sent from this phone. nil without a delivery to the contact.
    static func sent(_ delivery: MessageDelivery, now: Date, lifetime: TimeInterval) -> PathSky? {
        let d = delivery.delivery
        let nodes = distinct(delivery.relays.map(\.node))
        // The receipt of a rescue copy counts no device: the state tells it.
        let arrived = d.state == .received || d.devicesReceived > 0
        guard d.devices > 0 || arrived || !nodes.isEmpty else { return nil }

        // The relay of a rescue copy is never recorded.
        let rescueLeft = delivery.rescueState == .onNetwork || delivery.rescueState == .received
        let left = d.depositedAt != nil || d.devicesLeft > 0 || rescueLeft || arrived
        var notes: [Note] = []
        if left && nodes.isEmpty { notes.append(.relayNotRecorded) }
        if arrived { notes.append(.pickupUnknown) }

        let keeps = d.state == .onNetwork && !arrived && isAlive(delivery, now: now, lifetime: lifetime)
        return PathSky(direction: .sent, nodes: nodes, keeps: keeps, arrived: arrived, notes: notes)
    }

    /// A message received on this phone. nil when no step says how.
    static func received(_ steps: [RouteStepInfo]) -> PathSky? {
        let fetched = steps.filter { $0.step == "fetched" && !$0.own }
        let opened = steps.contains { $0.step == "opened" && !$0.own }
        guard opened || !fetched.isEmpty else { return nil }
        let nodes = distinct(fetched.compactMap(\.node))
        var notes: [Note] = nodes.isEmpty ? [.relayNotRecorded] : []
        notes.append(.senderRelaysUnknown)
        return PathSky(direction: .received, nodes: nodes, keeps: false, arrived: true, notes: notes)
    }

    /// The relays past the third are counted, in the first note.
    private init(direction: Direction, nodes: [String], keeps: Bool, arrived: Bool, notes: [Note]) {
        let others = max(0, nodes.count - Self.maxRelays)
        let relays = nodes.prefix(Self.maxRelays).map { Relay(node: $0, keeps: keeps) }
        let counted: [Note] = others > 0 ? [.others(others)] : []
        self.init(direction: direction, relays: relays, others: others, arrived: arrived, notes: counted + notes)
    }

    init(direction: Direction, relays: [Relay], others: Int, arrived: Bool, notes: [Note]) {
        self.direction = direction
        self.relays = relays
        self.others = others
        self.arrived = arrived
        self.notes = notes
    }

    /// Each identifier once, where it first comes; a blank one names nothing.
    private static func distinct(_ nodes: [String]) -> [String] {
        var seen: Set<String> = []
        return nodes.filter { node in
            let blank = node.allSatisfy(\.isWhitespace)
            return !blank && seen.insert(node).inserted
        }
    }

    /// The core rounds a packet's expiry down to this many seconds
    /// (`EXPIRY_GRANULARITY_SECS`), and a relay erases it at that time.
    private static let expiryStep: TimeInterval = 600
    /// A minute clock gives the start of its minute: `now` may be that late.
    private static let clockStep: TimeInterval = 60

    /// Whether the relays may still hold the message at `now`. Its first
    /// sealing decides: with several devices, the later packets may live a
    /// little longer, never the reverse. False if the clock went back behind
    /// a recorded date: the message's age is then unknown.
    private static func isAlive(_ delivery: MessageDelivery, now: Date, lifetime: TimeInterval) -> Bool {
        let time = now.timeIntervalSince1970
        let sealed = delivery.delivery.sealedAt
        let end = TimeInterval(sealed) + lifetime
        let expiry = (end / expiryStep).rounded(.down) * expiryStep
        let lastDeposit = delivery.relays.map(\.at).max() ?? sealed
        let latest = TimeInterval(max(sealed, lastDeposit))
        return time < expiry && time + clockStep >= latest
    }

    // MARK: In words

    /// The sky for VoiceOver, in one or two sentences, from the same facts.
    func description(contact: String, locale: Locale) -> String {
        let bundle = Bundle.strings(for: locale)
        let name = Self.name(contact, bundle: bundle, locale: locale)
        return switch direction {
        case .sent: sentDescription(name, bundle: bundle, locale: locale)
        case .received: receivedDescription(name, bundle: bundle, locale: locale)
        }
    }

    private func sentDescription(_ name: String, bundle: Bundle, locale: Locale) -> String {
        guard !relays.isEmpty else {
            if arrived {
                return String(localized: "The message reached a device of \(name).", bundle: bundle, locale: locale)
            }
            if notes.contains(.relayNotRecorded) {
                return String(localized: "The message for \(name) left your iPhone.", bundle: bundle, locale: locale)
            }
            return String(localized: "No relay has confirmed that it took the message for \(name).",
                          bundle: bundle, locale: locale)
        }
        let list = relayList(bundle: bundle, locale: locale)
        let path = relays.count == 1
            ? String(localized: "Your iPhone left the message for \(name) at relay \(list).", bundle: bundle, locale: locale)
            : String(localized: "Your iPhone left the message for \(name) at relays \(list).", bundle: bundle, locale: locale)
        let end: String
        if arrived {
            end = String(localized: "It reached a device of \(name).", bundle: bundle, locale: locale)
        } else if relays.contains(where: \.keeps) {
            end = String(localized: "It can wait there until it is picked up or expires.", bundle: bundle, locale: locale)
        } else {
            end = String(localized: "No receipt from \(name) is recorded.", bundle: bundle, locale: locale)
        }
        return "\(path) \(end)"
    }

    private func receivedDescription(_ name: String, bundle: Bundle, locale: Locale) -> String {
        guard !relays.isEmpty else {
            return String(localized: "Your iPhone received the message from \(name).", bundle: bundle, locale: locale)
        }
        let list = relayList(bundle: bundle, locale: locale)
        return relays.count == 1
            ? String(localized: "Your iPhone picked up the message from \(name) at relay \(list).", bundle: bundle, locale: locale)
            : String(localized: "Your iPhone picked up the message from \(name) at relays \(list).", bundle: bundle, locale: locale)
    }

    /// "K7QX2M4A, ZZZZ9999, AAAA1111, and 2 others".
    private func relayList(bundle: Bundle, locale: Locale) -> String {
        var items = relays.map(\.node)
        if others > 0 {
            items.append(String(localized: "\(others) others", bundle: bundle, locale: locale))
        }
        return items.formatted(.list(type: .and).locale(locale))
    }

    fileprivate static func name(_ contact: String, bundle: Bundle, locale: Locale) -> String {
        guard contact.allSatisfy(\.isWhitespace) else { return contact }
        return String(localized: "your contact", bundle: bundle, locale: locale)
    }
}

extension PathSky.Note {
    /// The line under the sky.
    func text(contact: String, locale: Locale) -> String {
        let bundle = Bundle.strings(for: locale)
        switch self {
        case .relayNotRecorded:
            return String(localized: "Relay not recorded", bundle: bundle, locale: locale)
        case .pickupUnknown:
            return String(localized: "Your iPhone does not know which relay it was picked up from.",
                          bundle: bundle, locale: locale)
        case .senderRelaysUnknown:
            let name = PathSky.name(contact, bundle: bundle, locale: locale)
            return String(localized: "Your iPhone does not know which relays \(name) used.", bundle: bundle, locale: locale)
        case .others(let count):
            return String(localized: "\(count) other relays are in the list below.", bundle: bundle, locale: locale)
        }
    }
}
