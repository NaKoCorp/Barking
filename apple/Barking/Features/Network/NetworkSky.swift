import BarkingKit
import Foundation

/// What the drawing of the network may show: this iPhone, the relays it uses
/// and what waits to leave, from what the page has read. How many messages a
/// relay holds, and which one took which packet, is not known here: neither
/// is drawn nor said.
struct NetworkSky: Equatable {
    /// What the last sync, or the one that runs, says of the network.
    /// `failed`: it was stopped on this iPhone, whatever the network.
    enum Reach: Equatable { case answered, silent, failed, unknown, syncing }

    struct Star: Equatable {
        let name: String
        let reliability: Reliability
        let inUse: Bool

        /// None to a relay the phone does not use, nor to one it keeps away
        /// from for now: a path would say that messages go through it.
        var hasPath: Bool {
            if case .avoided = reliability { false } else { inUse }
        }
    }

    static let maxStars = 4
    static let maxBlocks = 15

    let reach: Reach
    /// The network answered at the last sync, also while the next one runs.
    /// Not that one of these relays did.
    let lit: Bool
    /// At most `maxStars`, in the list's order.
    let stars: [Star]
    /// Relays not drawn.
    let otherRelays: Int
    /// False until the relays are read: then none is drawn, and none is said
    /// to be missing.
    let relaysRead: Bool
    /// The packets of my messages and those of the sync; nil until read.
    let packets: Packets?

    struct Packets: Equatable {
        let own, sync: Int
    }

    /// One block per packet, `maxBlocks` together, mine first.
    var ownBlocks: Int { min(packets?.own ?? 0, Self.maxBlocks) }
    var syncBlocks: Int { min(packets?.sync ?? 0, Self.maxBlocks - ownBlocks) }
    /// Packets not drawn.
    var otherPackets: Int { (packets?.own ?? 0) + (packets?.sync ?? 0) - ownBlocks - syncBlocks }

    /// `nodes`: those to draw, in the list's order; nil when not read, as for
    /// `pending`. `up`: whether the last sync reached the network, nil before
    /// the first. `failed`: that sync was stopped on this iPhone. `lights`: false keeps the paths dim all the same.
    static func make(nodes: [NodeInfo]?, pending: PendingPackets?, up: Bool?, failed: Bool = false, syncing: Bool,
                     lights: Bool = true) -> NetworkSky {
        let nodes = nodes.map { $0.map { Star(name: NodeLabels.name($0), reliability: $0.reliability, inUse: $0.inUse) } }
        let stars = Array((nodes ?? []).prefix(maxStars))
        let packets = pending.map { pending in
            Packets(own: pending.messages.reduce(0) { $0 + Int($1.packets) },
                    sync: pending.sync.reduce(0) { $0 + Int($1.packets) })
        }
        return NetworkSky(reach: syncing ? .syncing : reach(up, failed: failed), lit: up == true && lights, stars: stars,
                          otherRelays: (nodes?.count ?? 0) - stars.count, relaysRead: nodes != nil, packets: packets)
    }

    static func reach(_ up: Bool?, failed: Bool) -> Reach {
        if failed { return .failed }
        return switch up {
        case true?: .answered
        case false?: .silent
        case nil: .unknown
        }
    }

    // MARK: In words

    /// The drawing for VoiceOver: the iPhone and its relays, the last sync,
    /// what waits. What was not read is left out.
    func description(locale: Locale) -> String {
        let bundle = Bundle.strings(for: locale)
        func text(_ key: String.LocalizationValue) -> String { String(localized: key, bundle: bundle, locale: locale) }
        let relays = stars.count + otherRelays
        var sentences: [String] = []
        if !relaysRead {
            sentences.append(text("Your iPhone. Its relays could not be read yet."))
        } else if relays == 0 {
            sentences.append(text("Your iPhone, without a relay."))
        } else if relays == 1, stars.first?.inUse == false {
            sentences.append(text("Your iPhone and a relay it does not use."))
        } else {
            sentences.append(text("Your iPhone and \(relays) relays."))
        }
        switch reach {
        // Alone and dark, though the network answered: this one did not.
        case .answered where !lit: sentences.append(text("This relay did not answer just now."))
        case .answered: sentences.append(text("The network answered at the last sync."))
        case .silent: sentences.append(text("The network did not answer at the last sync."))
        case .failed: sentences.append(text("The last sync was stopped on this iPhone."))
        case .unknown: sentences.append(text("Not synced yet."))
        case .syncing: sentences.append(text("A sync is running."))
        }
        switch packets.map({ ($0.own, $0.sync) }) {
        case nil: break
        case (0, 0)?: sentences.append(text("Nothing waits."))
        case (let own, 0)?: sentences.append(text("\(own) packets of your messages wait."))
        case (0, let sync)?: sentences.append(text("\(sync) packets of the sync wait."))
        case (let own, let sync)?: sentences.append(text("\(own) packets of your messages and \(sync) of the sync wait."))
        }
        return sentences.joined(separator: " ")
    }
}

extension PendingPackets {
    /// Without the messages whose lifetime is over at `now`: they no longer
    /// wait, even if nothing was read since.
    func alive(at now: Date) -> PendingPackets {
        let alive = messages.filter { Date(timeIntervalSince1970: TimeInterval($0.expiresAt)) > now }
        let gone = messages.reduce(0) { $0 + $1.packets } - alive.reduce(0) { $0 + $1.packets }
        return PendingPackets(messages: alive, sync: sync, packets: packets > gone ? packets - gone : 0)
    }
}

/// What waits, as the Network page says it, which is opened in front of
/// others: a message is a recipient and two durations, never its text.
struct NetworkQueue: Equatable {
    struct Line: Identifiable, Equatable {
        let id: Int64
        let name: String
        /// "waiting for 12 min".
        let waited: String
        let expires: String
        /// Under a day left.
        let warn: Bool
        /// "already left for 1 of 2 devices", when a part left.
        let left: String?
        let dots: Int

        var spoken: String { [name, waited, expires, left].compactMap { $0 }.joined(separator: ", ") }
    }

    static let maxLines = 3

    /// The messages that wait, and the first to expire.
    let messages: Int
    let lines: [Line]
    let syncPackets: Int

    var isEmpty: Bool { messages == 0 && syncPackets == 0 }

    init(_ pending: PendingPackets, now: Date, locale: Locale) {
        let bundle = Bundle.strings(for: locale)
        let pending = pending.alive(at: now)
        messages = pending.messages.count
        lines = PendingModel.Row.sorted(pending.messages).prefix(Self.maxLines).map { row in
            let meta = PendingModel.meta(for: row, now: now, bundle: bundle, locale: locale)
            return Line(id: row.id, name: row.name, waited: meta.waited, expires: meta.expires, warn: meta.warn,
                        left: meta.left, dots: row.dotsLeft(now: now))
        }
        syncPackets = pending.sync.reduce(0) { $0 + Int($1.packets) }
    }

    /// The title of the card, which opens "Pending".
    func title(locale: Locale) -> String {
        let bundle = Bundle.strings(for: locale)
        if messages > 0 { return String(localized: "\(messages) messages waiting", bundle: bundle, locale: locale) }
        return isEmpty ? String(localized: "Nothing waits on this iPhone", bundle: bundle, locale: locale)
            : String(localized: "None of your messages are waiting.", bundle: bundle, locale: locale)
    }
}
