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
    /// At most `maxRelays`, distinct: those that keep the message, then the
    /// others, each in the order of the steps.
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

        // The relay of a rescue copy is never recorded. A failed copy proves
        // nothing, as it may have expired before any relay took it; nor does
        // one received, which the receipt of the message itself marks so.
        let rescueLeft = delivery.rescueState == .onNetwork
        let left = d.depositedAt != nil || d.devicesLeft > 0 || rescueLeft || arrived
        var notes: [Note] = []
        if left && nodes.isEmpty { notes.append(.relayNotRecorded) }
        if arrived { notes.append(.pickupUnknown) }

        let waits = d.state == .onNetwork && !arrived
        let keeping = waits ? keepers(delivery, now: now, lifetime: lifetime) : []
        return PathSky(direction: .sent, nodes: nodes, keeping: keeping, arrived: arrived, notes: notes)
    }

    /// A message received on this phone. nil when no step says how.
    static func received(_ steps: [RouteStepInfo]) -> PathSky? {
        let fetched = steps.filter { $0.step == "fetched" && !$0.own }
        let opened = steps.contains { $0.step == "opened" && !$0.own }
        guard opened || !fetched.isEmpty else { return nil }
        let nodes = distinct(fetched.compactMap(\.node))
        var notes: [Note] = nodes.isEmpty ? [.relayNotRecorded] : []
        notes.append(.senderRelaysUnknown)
        return PathSky(direction: .received, nodes: nodes, keeping: [], arrived: true, notes: notes)
    }

    /// The relays past the third are counted, in the first note.
    private init(direction: Direction, nodes: [String], keeping: Set<String>, arrived: Bool, notes: [Note]) {
        let others = max(0, nodes.count - Self.maxRelays)
        let kept = nodes.filter(keeping.contains).map { Relay(node: $0, keeps: true) }
        let left = nodes.filter { !keeping.contains($0) }.map { Relay(node: $0, keeps: false) }
        let relays = Array((kept + left).prefix(Self.maxRelays))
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

    /// When the relays erase a packet sealed at `sealed`.
    static func expiry(sealedAt sealed: UInt64, lifetime: TimeInterval) -> Date {
        let end = TimeInterval(sealed) + lifetime
        return Date(timeIntervalSince1970: (end / expiryStep).rounded(.down) * expiryStep)
    }

    /// A minute clock gives the start of its minute: `now` may be that late.
    private static let clockStep: TimeInterval = 60

    /// The relays that may still hold the message at `now`. The first sealing
    /// of what is on the network and has not expired decides for all of it. A
    /// device no longer in the contact's card keeps its old delivery when the
    /// message is sent again, failed, or on the network for good when it was
    /// lost: it has no say, and its relays hold nothing.
    /// None if the clock went back behind a recorded date: the message's age
    /// is then unknown.
    private static func keepers(_ delivery: MessageDelivery, now: Date, lifetime: TimeInterval) -> Set<String> {
        let time = now.timeIntervalSince1970
        func isAlive(_ sealed: UInt64) -> Bool { now < expiry(sealedAt: sealed, lifetime: lifetime) }
        let onNetwork = delivery.devices.filter { $0.state == .onNetwork }
        let waiting = onNetwork.filter { isAlive($0.sealedAt) }
        // Without a list of devices, the summary's sealing.
        let summary = onNetwork.isEmpty && isAlive(delivery.delivery.sealedAt) ? delivery.delivery.sealedAt : nil
        guard let sealed = waiting.map(\.sealedAt).min() ?? summary else { return [] }
        let lastDeposit = delivery.relays.map(\.at).max() ?? sealed
        let latest = TimeInterval(max(sealed, lastDeposit))
        guard time + clockStep >= latest else { return [] }
        // Only a relay's first deposit is dated: one that took both sendings
        // is known by the delivery that names it.
        let named = waiting.compactMap(\.node)
        // No deposit says whose it is: one later than `sealed` may be that of
        // an older sending that still lived then, and holds nothing now.
        let over = delivery.devices.filter { !isAlive($0.sealedAt) || $0.state == .notDelivered }
        guard !over.contains(where: { TimeInterval($0.sealedAt) + lifetime > TimeInterval(sealed) }) else { return Set(named) }
        return Set(named + delivery.relays.filter { $0.at >= sealed }.map(\.node))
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
            // Not that no relay took it: a resend erases the relays of the
            // sending before it, and an answer may be lost.
            return String(localized: "No relay is recorded for the message for \(name).",
                          bundle: bundle, locale: locale)
        }
        let list = relayList(bundle: bundle, locale: locale)
        let keepers = relays.filter(\.keeps).map(\.node)
        let path = relays.count == 1
            ? String(localized: "Your iPhone left the message for \(name) at relay \(list).", bundle: bundle, locale: locale)
            : String(localized: "Your iPhone left the message for \(name) at relays \(list).", bundle: bundle, locale: locale)
        let end: String
        if arrived {
            end = String(localized: "It reached a device of \(name).", bundle: bundle, locale: locale)
        } else if !keepers.isEmpty, keepers.count < relays.count || others > 0 {
            // Those only counted may not keep it: "there" would include them.
            let some = keepers.formatted(.list(type: .and).locale(locale))
            end = keepers.count == 1
                ? String(localized: "It can wait at relay \(some) until it is picked up or expires.", bundle: bundle, locale: locale)
                : String(localized: "It can wait at relays \(some) until it is picked up or expires.", bundle: bundle, locale: locale)
        } else if !keepers.isEmpty {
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
