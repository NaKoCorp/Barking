#if BARKING_DEV
import BarkingKit
import Foundation

/// The core seen by the UI tests (spec Lot M §6.8): every call goes to the
/// real device, except what a second party would have changed, which UI
/// tests have no network or second device to produce.
///
/// - `-BarkingUITestSeed deliveries`: the four messages the seed sent to Sam
///   read as Pending, On the network, Received on 1 of 2 devices and Not
///   delivered, in every read (`messagesWith`, `deliveriesOf`,
///   `messageDelivery`, `deliveryCounts`, `deliveryPage`, `pendingPackets`,
///   `pendingCount`). Deletions and retries go to the real core; a retried
///   message drops its forced state and shows the real one, and "Cancel
///   all" deletes the messages "Pending" shows (the forced ones really wait
///   on this iPhone too). Syncs report the network unreachable at once.
/// - `-BarkingUITestRescued` (with the seed): the On the network message
///   reads as Rescued instead, its rescue copy left on the network five
///   minutes after it was sent (`messageDelivery` carries its time and state).
/// - `-BarkingUITestFakeReceived`: one received message from Sam (its route
///   is given by `-BarkingUITestFakeRoute`).
///
/// - `-BarkingUITestReactionState pending|onNetwork|received|notDelivered`:
///   forces the send state of my reactions on every message that has one of
///   mine (`messagesWith`, `deliveriesOf`); a manual resend drops it. It
///   works with or without the seed.
///
/// - `-BarkingUITestEphemeral`: one received ephemeral of 60 s from Sam.
///   When the app reports it seen (`markSeen`), it counts as seen 55 s
///   earlier: `nextExpiry` and `expireEphemeral` answer for it, so the
///   app's timer erases it five seconds later. It stays in every read until
///   `expireEphemeral` hands it back.
///
/// - `-BarkingUITestNodes`: a fixed list of Internet relays (spec node
///   transparency §7.1): four in use (verified with wake-ups, avoided with
///   an origin that doesn't match, an unverifiable one, a new one without
///   origin), three others, one blocked, one default node removed. "Restore
///   the default nodes" brings it back (the count drops to zero). Their
///   details (§7.2): the verified one reports everything, the one that
///   doesn't match never answers a refresh (unreachable), the unverifiable
///   one is an old node (protocol 4), the new one reports nothing. Blocking,
///   unblocking and removing change the lists; the guard-rail always says
///   2 usable nodes would be left.
///
/// - `-BarkingUITestSlowSync [secs]`: every sync takes six seconds (or the
///   given number), holding the core's lock, then reports the network
///   unreachable (the launch sync is still running when a test opens the
///   Network tab).
///
/// - `-BarkingUITestRescue relaysSilent|siteUnreachable|offline`: every
///   sync reaches nobody at once, and the rescue entry that follows observes
///   this, without contacting anything. One asked for by hand ("Try again")
///   takes two seconds, so that the search shows. No relay answers a refresh.
///
/// - `-BarkingUITestNetwork relays=4,messages=1,sync=3,up`: the Network page
///   in a state asked for: so many relays in use, so many messages (the
///   first expires in five hours) and packets of the sync that wait, and
///   syncs that reach the network (`up`) or not, at once or with
///   `-BarkingUITestSlowSync`. `unreadable`: neither the relays nor what
///   waits can be read. `stale`: the moderation bulletin is out of date.
///   `known=1`: so many relays only heard of, not in use. `fails=8`: what
///   waits can no longer be read eight seconds after the launch. `broken`:
///   every sync is stopped by an error of this iPhone.
///
/// - `-BarkingUITestRequests`: three contact requests, kept in memory:
///   “Alice” in the list (invited 2 h ago, 2 messages waiting), “Bob”,
///   hidden and not seen yet (3 invitations), whose name is said to clash
///   with a contact's, and one with a 64-character name in the list
///   (invited yesterday). Hiding, showing and marking seen change
///   them; the safety code is a fixed one. Refusing and blocking remove the
///   request; a blocked one is then listed by `blockedFingerprints` until
///   unblocked. Accepting removes it too and adds an unverified contact of
///   that name to `contacts()`, so its conversation opens with the "not
///   verified" banner.
///
/// - `-BarkingUITestDeviceChanged`: every contact changed device two days
///   ago (`deviceChanges`), so a conversation shows its changed-device line.
///
/// - `-BarkingUITestInvite tooLarge|tooSoon|failed`: every invitation fails
///   as the core says it for a card too large, for one sent less than 24 h
///   ago (retry in 5 h), or for a storage error, so the add's notices can
///   be seen.
///
/// - `-BarkingUITestInviteStatus unanswered|accepted`: every contact's
///   invitation reads as unanswered (sent 8 days ago, so a resend is open)
///   or accepted an hour ago (`inviteStatus`).
///
/// - `-BarkingUITestInviteLine unanswered`: every contact's line in
///   `contacts()` reads as unanswered, sent 8 days ago, so the
///   conversation's Resend is open at once.
///
/// - `-BarkingUITestLinkedDevices n`: n other linked devices after the real
///   ones in `myDevices` (the provider's warning counts them).
///
/// - `-BarkingUITestBackupErasing admin|linked`: the backup was turned off and
///   three nodes still have to take the deletion (`backupStatus`), as the
///   device that holds the phrase says it, or a linked one.
///
/// - `-BarkingUITestRemoved`: this device reads as removed from the account
///   (`removed`).
///
/// - `-BarkingUITestLeaving handover|request`: a departure found at launch:
///   the root key on its way to "iPad", or a request to be removed that no
///   sync manages to send.
///
/// - `-BarkingUITestGifResults`: search and trending answer a fixed page of
///   four results of the tab's kind, without contacting any provider, and
///   only while Klipy is on in the real core (otherwise `notEnabled`, as the
///   core answers). Their preview URLs are outside Klipy's hosts: the core
///   refuses to fetch them.
///
/// - `-BarkingUITestFakeGifs`: three received GIFs from Sam. Their media
///   comes from here, never from a provider, and only while GIFs are on in
///   the real core (otherwise `notEnabled`). Each media request is counted
///   and reported as today's "items shown" in `mediaUsage`, so Transparency
///   shows whether the app asked for any.
///
/// - `-BarkingUITestGifUsage`: `mediaUsage` reports today 2 searches, 0
///   previews and 1 item shown (3 calls to the provider).
///
/// - `-BarkingUITestAlbumSent`: my albums still uploading read as sent, on
///   two nodes (`messagesWith`, `attachments`), so the `album` seed opens in
///   the viewer without a network.
///
/// Never compiled into Release.
final class UITestDeliveries: DeviceHandle, @unchecked Sendable {
    /// What the seed recorded: the contact, the four messages (Not
    /// delivered, Received, On the network, Pending, oldest first) and when.
    struct Seed: Codable, Equatable {
        let contact: String
        let ids: [Int64]
        let base: UInt64

        static let key = "barking.uitest.deliveries"

        func save(_ defaults: UserDefaults = .standard) {
            defaults.set(try? JSONEncoder().encode(self), forKey: Self.key)
        }

        static func load(_ defaults: UserDefaults = .standard) -> Seed? {
            defaults.data(forKey: key).flatMap { try? JSONDecoder().decode(Seed.self, from: $0) }
        }
    }

    /// The four states, in the order the seed sends them.
    static let states: [DeliveryState] = [.notDelivered, .received, .onNetwork, .pending]

    /// The four messages, in the phone's language (French screenshots read French).
    static func bodies(french: Bool = Locale.preferredLanguages.first?.hasPrefix("fr") == true) -> [String] {
        french
            ? ["Tu as récupéré les clés\u{202F}?", "J’arrive, dix minutes.",
               "On se voit au marché à 18\u{00A0}h.", "Prends le sac bleu, s’il te plaît."]
            : ["Did you get the keys?", "On my way, ten minutes.",
               "Meet at the market at six.", "Bring the blue bag, please."]
    }

    /// How long before the seed each message shows as sent: the Not
    /// delivered one sealed 2 h more than the lifetime ago (it expired 2 h
    /// ago), the others today.
    private static let ages: [UInt64] = [lifetime + 2 * 3600, 40 * 60, 12 * 60, 2 * 60]
    /// The real message lifetime, never a number written here.
    private static let lifetime = UInt64(messageLifetimeSecs())
    static let relay = "K7QX2M4A"
    /// The two devices on Sam's card, in this world.
    private static let devices = [("5a3f9c21d4e8b706", "iPhone"), ("c90e14b7a2f65d38", "iPad")]

    private let device: any DeviceHandle
    /// `-BarkingUITestLinkedDevices n`: other devices added to `myDevices`.
    private let linkedDevices: Int
    /// `-BarkingUITestBackupErasing`: whether this device is the admin, nil for
    /// the core's backup.
    private let backupErasing: Bool?
    /// `-BarkingUITestRemoved`.
    private let readsAsRemoved: Bool
    /// `-BarkingUITestLeaving`.
    private let leaving: String?
    /// `-BarkingUITestGifResults`.
    private let gifResults: Bool
    /// `-BarkingUITestFakeGifs`.
    private let fakeGifs: Bool
    /// `-BarkingUITestGifUsage`.
    private let fixedGifUsage: Bool
    /// `-BarkingUITestAlbumSent`.
    private let albumSent: Bool
    /// Media requests the app made for the faked GIFs.
    private var gifDataCalls: UInt32 = 0
    static let fakeGifIds = ["hello-hi-662", "thumbs-up-17", "dog-wave-3"]
    private let seed: Seed?
    private let fakeReceived: Bool
    /// `-BarkingUITestEphemeral`: the faked ephemeral, until it expires.
    private let ephemeral: Bool
    /// When the conversation first read it (its date).
    private var ephemeralRead: UInt64?
    /// When the app reported it seen.
    private var ephemeralSeen: UInt64?
    private var ephemeralGone = false
    static let ephemeralId: Int64 = 900_002
    static let ephemeralText = "This one disappears"
    /// `-BarkingUITestReactionState`: the state shown on my reactions.
    private let reactionState: DeliveryState?
    private let lock = NSLock()
    /// Forced state by message; a retry removes its entry.
    private var forced: [Int64: DeliveryState]
    /// Messages seen with a reaction of mine, whose forced reaction state a
    /// manual resend has not dropped.
    private var reacted: Set<Int64> = []
    private var reactionResent: Set<Int64> = []
    /// Shown time by message (kept after a retry: the message keeps its date).
    private let shownAt: [Int64: UInt64]
    /// `-BarkingUITestNodes`: the fixed relays, and the removed default
    /// nodes until "Restore the default nodes".
    private let fakeNodes: Bool
    private var fakeDismissed: UInt32 = 1
    /// The fixed relays blocked or removed so far (one blocked at launch).
    private var fakeBlocked: [String: BlockedNode] = [
        UITestDeliveries.nodeIds[7]: BlockedNode(id: UITestDeliveries.nodeIds[7], at: UITestDeliveries.hourNow - 86_400,
                                origin: OriginView(asn: 64500, asName: "Example Hosting", country: "US",
                                                   verdict: .noRecord)),
    ]
    private var fakeRemoved: Set<String> = []
    /// `-BarkingUITestSlowSync`: how long each sync takes, nil for the core's.
    private let slowSync: TimeInterval?
    /// `-BarkingUITestRescue`: what every rescue observes, nil for the core's.
    private let rescueResult: RescueResult?
    /// `-BarkingUITestNetwork`.
    private let network: Network?
    /// The core's lock under the slow sync: held for its whole run.
    private let coreGate = NSLock()
    /// `-BarkingUITestRequests`: the faked requests, nil without the flag.
    private var fakeRequests: [ContactRequestInfo]?
    /// The requests accepted so far, as contacts.
    private var fakeAccepted: [Contact] = []
    /// The faked requesters blocked so far (`blockedFingerprints`).
    private var fakeBlockedRequesters: [String] = []
    static let aliceRequest = "a11ce0000000000000000000000000000000000000000000000000000000a11c"
    static let bobRequest = "b0b0000000000000000000000000000000000000000000000000000000000b0b"
    static let longRequest = "c0ffee0000000000000000000000000000000000000000000000000000c0ffee"
    /// The longest declared name a card carries: 64 characters.
    static let longName = "Maximilienne-Alexandrine de La Tour d’Auvergne-Castelnau-Montmir"

    static func requestFixture(now: UInt64 = UInt64(Date().timeIntervalSince1970)) -> [ContactRequestInfo] {
        [ContactRequestInfo(fingerprint: aliceRequest, displayName: "Alice", firstSeen: now - 2 * 3_600,
                            lastSeen: now - 2 * 3_600, inviteCount: 1, pendingMessages: 2, hidden: false,
                            unseen: true, nameClash: false),
         ContactRequestInfo(fingerprint: bobRequest, displayName: "Bob", firstSeen: now - 3 * 86_400,
                            lastSeen: now - 5 * 3_600, inviteCount: 3, pendingMessages: 0, hidden: true,
                            unseen: true, nameClash: true),
         ContactRequestInfo(fingerprint: longRequest, displayName: longName, firstSeen: now - 26 * 3_600,
                            lastSeen: now - 26 * 3_600, inviteCount: 1, pendingMessages: 0, hidden: false,
                            unseen: false, nameClash: false)]
    }
    static let slowSyncSecs: TimeInterval = 6
    /// `-BarkingUITestDeviceChanged`.
    private let deviceChanged: Bool
    /// `-BarkingUITestInvite`: what every `invite` throws, nil to send.
    private let inviteFailure: BarkingError?
    /// `-BarkingUITestInviteStatus`: every contact's invitation state, nil for the core's.
    private let inviteStatusOverride: InviteStatus?
    /// `-BarkingUITestInviteLine`: every contact's line in `contacts()`, nil for the core's.
    private let inviteLineOverride: InviteLine?

    init(device: any DeviceHandle, seed: Seed?, rescued: Bool = false, fakeReceived: Bool,
         reactionState: DeliveryState? = nil,
         ephemeral: Bool = false, nodes: Bool = false, slowSync: TimeInterval? = nil,
         rescueResult: RescueResult? = nil, requests: Bool = false,
         deviceChanged: Bool = false, inviteFailure: BarkingError? = nil, inviteStatus: InviteStatus? = nil,
         inviteLine: InviteLine? = nil, linkedDevices: Int = 0, gifResults: Bool = false, fakeGifs: Bool = false, gifUsage: Bool = false,
         albumSent: Bool = false, removed: Bool = false, leaving: String? = nil, network: Network? = nil,
         backupErasing: Bool? = nil) {
        self.backupErasing = backupErasing
        self.network = network
        self.leaving = leaving
        self.device = device
        self.readsAsRemoved = removed
        self.albumSent = albumSent
        self.linkedDevices = linkedDevices
        self.gifResults = gifResults
        self.fakeGifs = fakeGifs
        self.fixedGifUsage = gifUsage
        self.deviceChanged = deviceChanged
        self.inviteFailure = inviteFailure
        self.inviteStatusOverride = inviteStatus
        self.inviteLineOverride = inviteLine
        self.fakeRequests = requests ? Self.requestFixture() : nil
        self.slowSync = slowSync
        self.rescueResult = rescueResult
        self.fakeNodes = nodes
        self.ephemeral = ephemeral
        self.reactionState = reactionState
        self.seed = seed
        self.fakeReceived = fakeReceived
        var forced: [Int64: DeliveryState] = [:]
        var shownAt: [Int64: UInt64] = [:]
        if let seed {
            for (i, id) in seed.ids.prefix(Self.states.count).enumerated() {
                forced[id] = rescued && Self.states[i] == .onNetwork ? .rescued : Self.states[i]
                shownAt[id] = seed.base - Self.ages[i]
            }
        }
        self.forced = forced
        self.shownAt = shownAt
    }

    /// The device the app should use: decorated when a UI test asks for it.
    static func wrap(_ device: any DeviceHandle,
                     arguments: [String] = ProcessInfo.processInfo.arguments) -> any DeviceHandle {
        let seeded = arguments.firstIndex(of: "-BarkingUITestSeed").map {
            $0 + 1 < arguments.count && arguments[$0 + 1] == "deliveries"
        } ?? false
        let rescued = arguments.contains("-BarkingUITestRescued")
        let fakeReceived = arguments.contains("-BarkingUITestFakeReceived")
        let reactionState = arguments.firstIndex(of: "-BarkingUITestReactionState").flatMap { i -> DeliveryState? in
            guard i + 1 < arguments.count else { return nil }
            return switch arguments[i + 1] {
            case "pending": .pending
            case "onNetwork": .onNetwork
            case "received": .received
            case "notDelivered": .notDelivered
            default: nil
            }
        }
        let ephemeral = arguments.contains("-BarkingUITestEphemeral")
        let nodes = arguments.contains("-BarkingUITestNodes")
        let slowSync = arguments.firstIndex(of: "-BarkingUITestSlowSync").map { i -> TimeInterval in
            i + 1 < arguments.count ? TimeInterval(arguments[i + 1]) ?? slowSyncSecs : slowSyncSecs
        }
        let rescueResult = arguments.firstIndex(of: "-BarkingUITestRescue").flatMap { i -> RescueResult? in
            guard i + 1 < arguments.count else { return nil }
            return switch arguments[i + 1] {
            case "relaysSilent": .relaysSilent
            case "siteUnreachable": .siteUnreachable
            case "offline": .offline
            default: nil
            }
        }
        let requests = arguments.contains("-BarkingUITestRequests")
        let deviceChanged = arguments.contains("-BarkingUITestDeviceChanged")
        let inviteFailure = arguments.firstIndex(of: "-BarkingUITestInvite").flatMap { i -> BarkingError? in
            guard i + 1 < arguments.count else { return nil }
            return switch arguments[i + 1] {
            case "tooLarge": .InvalidInput(detail: "data too large")
            case "tooSoon": .TooSoon(retryAt: UInt64(Date().timeIntervalSince1970) + 5 * 3_600 - 60)
            case "failed": .Storage(detail: "disk")
            default: nil
            }
        }
        let inviteStatus = arguments.firstIndex(of: "-BarkingUITestInviteStatus").flatMap { i -> InviteStatus? in
            guard i + 1 < arguments.count else { return nil }
            let now = UInt64(Date().timeIntervalSince1970)
            return switch arguments[i + 1] {
            case "unanswered": .unanswered(at: now - 8 * 86_400)
            case "accepted": .accepted(at: now - 3_600)
            default: nil
            }
        }
        let inviteLine = arguments.firstIndex(of: "-BarkingUITestInviteLine").flatMap { i -> InviteLine? in
            guard i + 1 < arguments.count, arguments[i + 1] == "unanswered" else { return nil }
            return .unanswered(at: UInt64(Date().timeIntervalSince1970) - 8 * 86_400)
        }
        let linkedDevices = arguments.firstIndex(of: "-BarkingUITestLinkedDevices").flatMap { i -> Int? in
            i + 1 < arguments.count ? Int(arguments[i + 1]) : nil
        } ?? 0
        let gifResults = arguments.contains("-BarkingUITestGifResults")
        let fakeGifs = arguments.contains("-BarkingUITestFakeGifs")
        let gifUsage = arguments.contains("-BarkingUITestGifUsage")
        let albumSent = arguments.contains("-BarkingUITestAlbumSent")
        let removed = arguments.contains("-BarkingUITestRemoved")
        let backupErasing = arguments.firstIndex(of: "-BarkingUITestBackupErasing").map { i in
            i + 1 < arguments.count && arguments[i + 1] == "admin"
        }
        let leaving = arguments.firstIndex(of: "-BarkingUITestLeaving").flatMap { i -> String? in
            i + 1 < arguments.count ? arguments[i + 1] : nil
        }
        let network = arguments.firstIndex(of: "-BarkingUITestNetwork").map { i in
            Network(i + 1 < arguments.count ? arguments[i + 1] : "")
        }
        // What the app kept when the handover began.
        if leaving == "handover", let me = try? device.myDevices().first(where: \.thisDevice) {
            DevicesModel.keepHandover(by: me.id, to: "iPad", in: .standard)
        }
        guard seeded || removed || leaving != nil || fakeReceived || reactionState != nil || ephemeral || nodes || slowSync != nil || rescueResult != nil || requests
            || deviceChanged || inviteFailure != nil || inviteStatus != nil || inviteLine != nil || linkedDevices > 0
            || gifResults || fakeGifs || gifUsage || albumSent || network != nil || backupErasing != nil || moderationFlags else {
            return device
        }
        return UITestDeliveries(device: device, seed: seeded ? Seed.load() : nil, rescued: rescued,
                                fakeReceived: fakeReceived,
                                reactionState: reactionState, ephemeral: ephemeral, nodes: nodes, slowSync: slowSync,
                                rescueResult: rescueResult,
                                requests: requests, deviceChanged: deviceChanged, inviteFailure: inviteFailure,
                                inviteStatus: inviteStatus, inviteLine: inviteLine, linkedDevices: linkedDevices,
                                gifResults: gifResults, fakeGifs: fakeGifs, gifUsage: gifUsage,
                                albumSent: albumSent, removed: removed, leaving: leaving, network: network,
                                backupErasing: backupErasing)
    }

    // MARK: The network (`-BarkingUITestNetwork`)

    struct Network {
        var relays = 4, known = 0, messages = 0, sync = 0
        /// Seconds after the launch from which what waits cannot be read.
        var fails: UInt64?
        var up = false, unreadable = false, stale = false, broken = false
        let start = UInt64(Date().timeIntervalSince1970)
        static let body = "Bring the blue bag, please."

        init(_ words: String) {
            for word in words.split(separator: ",") {
                let parts = word.split(separator: "="), n = parts.count == 2 ? Int(parts[1]) ?? 0 : 0
                switch parts.first {
                case "relays": relays = n
                case "known": known = n
                case "fails": fails = UInt64(n)
                case "messages": messages = n
                case "sync": sync = n
                case "up": up = true
                case "unreadable": unreadable = true
                case "stale": stale = true
                case "broken": broken = true
                default: break
                }
            }
        }

        func synced() throws -> SyncSummary {
            if broken { throw BarkingError.Storage(detail: "locked") }
            return summary
        }

        var nodes: [NodeInfo] {
            // Invented hosts: these relays are in the documentation's pictures.
            let hosts = [("Example Hosting", "FR"), ("Sample Networks GmbH", "DE"), ("Demo Cloud", "DE"), ("", ""),
                         ("Test Servers", "FR"), ("Specimen Telecom SA", "CH")]
            let kinds: [Reliability] = [.good, .fair, .new, .weak, .good, .avoided(until: start + 7 * 86_400, reason: .unreachable)]
            return (0..<relays + known).map { i in
                let (host, country) = hosts[i % hosts.count]
                // One only heard of was never asked anything.
                let inUse = i < relays, kind = inUse ? kinds[i % kinds.count] : .new
                let letter = Character(UnicodeScalar(UInt8(65 + i % 26)))
                return NodeInfo(id: String(repeating: letter, count: 6) + String(repeating: "A", count: 43) + "X4Q",
                                addr: "203.0.113.\(i + 1):7700", reliability: kind, score: 0, manual: false, fromCard: false,
                                lastSeen: inUse ? start - 3_600 : 0, latencyMs: kind == .new ? nil : UInt32(38 + 40 * i), inUse: inUse,
                                origin: host.isEmpty ? nil : OriginView(asn: 64500, asName: host, country: country, verdict: .matches),
                                mySubscriptions: 0, kind: .discovered)
            }
        }

        var pending: PendingPackets {
            let names = ["Sam", "Maximilienne-Alexandrine de La Tour d’Auvergne", "Alice"]
            let waiting: [PendingMessage] = (0..<messages).map { i in
                let expires = i == 0 ? start + 5 * 3_600 + 60 : start + UInt64(min(i, 6)) * 86_400 + 60
                return PendingMessage(messageId: Int64(i + 1), contact: "sam", name: names[i % names.count], body: Self.body,
                                      sealedAt: expires - messageLifetimeSecs(), expiresAt: expires, packets: 1, devices: 1, devicesLeft: 0)
            }
            return PendingPackets(messages: waiting, sync: sync > 0 ? [PendingSync(kind: .ownCopy, packets: UInt32(sync), names: [])] : [],
                                  packets: UInt32(messages + sync))
        }

        var summary: SyncSummary { SyncSummary(itemsReceived: 0, sent: 0, newMessages: [], networkUp: up, error: nil) }

        func read<T>(_ value: T) throws -> T {
            if unreadable { throw BarkingError.Storage(detail: "locked") }
            return value
        }
    }

    // MARK: The relays (`-BarkingUITestNodes`)

    /// Eight 52-character identifiers: four in use, three others, one blocked.
    static let nodeIds = ["A7KQ2M", "C2LPT9", "H4WZ7R", "M3XB5D", "Q6RN2V", "T5JC8K", "W2EF4P", "Z7GH3S"]
        .enumerated().map { i, head in head + String(repeating: Array("ABCDEFGHJKMNPQRSTVWXYZ234567")[i], count: 43) + "X4Q" }

    private static var hourNow: UInt64 { UInt64(Date().timeIntervalSince1970) / 3_600 * 3_600 }

    static func nodeFixture() -> [NodeInfo] {
        let now = hourNow
        func node(_ i: Int, _ addr: String, _ r: Reliability, _ ms: UInt32?, inUse: Bool = true,
                  origin: OriginView? = nil, subs: UInt32 = 0, kind: NodeOriginKind = .discovered) -> NodeInfo {
            NodeInfo(id: nodeIds[i], addr: addr, reliability: r, score: 0.5, manual: kind == .manual || kind == .bootstrap,
                     fromCard: kind == .fromCard, lastSeen: now - 3_600, latencyMs: ms, inUse: inUse, origin: origin,
                     mySubscriptions: subs, kind: kind)
        }
        return [
            node(0, "51.38.12.4:7700", .good, 38, origin: OriginView(asn: 16276, asName: "OVH SAS", country: "FR",
                                                                        verdict: .matches), subs: 3, kind: .bootstrap),
            node(1, "95.217.3.1:7700", .avoided(until: now + 7 * 86_400, reason: .unreachable), 140,
                 origin: OriginView(asn: 24940, asName: "Hetzner Online GmbH", country: "NL",
                                    verdict: .mismatch(declaredCountry: "NL", observedCountry: "DE", declaredAsn: 24940,
                                                       observedAsn: 24940))),
            node(2, "185.170.112.9:7700", .fair, 210, origin: OriginView(asn: 197540, asName: "netcup GmbH",
                                                                            country: "DE", verdict: .notInBase)),
            node(3, "192.168.1.20:7700", .new, nil, kind: .manual),
            node(4, "203.0.113.7:7700", .good, 64, inUse: false),
            node(5, "198.51.100.12:7700", .weak, 420, inUse: false),
            node(6, "", .new, nil, inUse: false),
        ]
    }

    /// The detail of a fixed relay (§7.2).
    static func nodeDetailFixture(_ node: NodeInfo) -> NodeDetail {
        let hour = hourNow
        let i = nodeIds.firstIndex(of: node.id) ?? -1
        let v4 = node.addr.isEmpty ? nil : node.addr
        switch i {
        case 0:
            return NodeDetail(node: node, v4: v4, v6: "[2001:41d0:304:200::9a1]:7700",
                              report: NodeReportView(software: "0.5.0", protocol: 5, uptimeSecs: 3 * 86_400 + 7_200,
                                                     storage: .medium, wake: .low, pushLink: .ok),
                              fetchedAt: hour, peerVersion: 5)
        case 1:
            return NodeDetail(node: node, v4: v4, v6: nil,
                              report: NodeReportView(software: "0.5.0", protocol: 5, uptimeSecs: 40 * 86_400,
                                                     storage: .high, wake: .medium, pushLink: .unknown),
                              fetchedAt: hour - 2 * 86_400, peerVersion: 5)
        case 2:
            return NodeDetail(node: node, v4: v4, v6: nil, report: nil, fetchedAt: nil, peerVersion: 4)
        default:
            return NodeDetail(node: node, v4: v4, v6: nil, report: nil, fetchedAt: nil, peerVersion: 5)
        }
    }

    private func fakeNodeList() -> [NodeInfo] {
        if let network { return network.nodes }
        let gone = lock.withLock { Set(fakeBlocked.keys).union(fakeRemoved) }
        return Self.nodeFixture().filter { !gone.contains($0.id) }
    }

    private func fakeDetail(_ id: String) throws -> NodeDetail {
        guard let node = fakeNodeList().first(where: { $0.id == id }) else { throw BarkingError.NotFound }
        return Self.nodeDetailFixture(node)
    }

    // MARK: The forced states

    private func state(of id: Int64) -> DeliveryState? {
        lock.withLock { forced[id] }
    }

    /// The forced reaction state, unless a manual resend dropped it for `id`.
    private func reactionShown(_ id: Int64) -> DeliveryState? {
        lock.withLock { reactionResent.contains(id) ? nil : reactionState }
    }

    private func at(_ id: Int64) -> UInt64? { shownAt[id] }

    /// The aggregate delivery shown for a forced message (§5.10 fields).
    private func delivery(_ state: DeliveryState, at t: UInt64) -> Delivery {
        switch state {
        case .pending:
            Delivery(state: .pending, sealedAt: t, depositedAt: nil, receivedAt: nil, expiredAt: nil,
                     devices: 2, devicesReceived: 0, devicesLeft: 0, devicesPending: 2)
        case .onNetwork, .rescued:
            Delivery(state: state, sealedAt: t, depositedAt: t + 41, receivedAt: nil, expiredAt: nil,
                     devices: 2, devicesReceived: 0, devicesLeft: 2, devicesPending: 0)
        case .received:
            Delivery(state: .received, sealedAt: t, depositedAt: t + 34, receivedAt: t + 185, expiredAt: nil,
                     devices: 2, devicesReceived: 1, devicesLeft: 2, devicesPending: 0)
        case .notDelivered:
            Delivery(state: .notDelivered, sealedAt: t, depositedAt: nil, receivedAt: nil,
                     expiredAt: t + Self.lifetime, devices: 2, devicesReceived: 0, devicesLeft: 0, devicesPending: 0)
        }
    }

    /// Per device: Received has one device received and one on the network.
    private func deviceDeliveries(_ state: DeliveryState, at t: UInt64) -> [DeviceDelivery] {
        Self.devices.enumerated().map { i, d in
            switch state {
            case .pending:
                DeviceDelivery(device: d.0, name: d.1, state: .pending, sealedAt: t, depositedAt: nil, node: nil,
                               receivedAt: nil, expiredAt: nil)
            // The rescue copy is not a device: they stay on the network.
            case .onNetwork, .rescued:
                DeviceDelivery(device: d.0, name: d.1, state: .onNetwork, sealedAt: t, depositedAt: t + 41,
                               node: Self.relay, receivedAt: nil, expiredAt: nil)
            case .received:
                DeviceDelivery(device: d.0, name: d.1, state: i == 0 ? .received : .onNetwork, sealedAt: t,
                               depositedAt: t + 34, node: Self.relay, receivedAt: i == 0 ? t + 185 : nil, expiredAt: nil)
            case .notDelivered:
                DeviceDelivery(device: d.0, name: d.1, state: .notDelivered, sealedAt: t, depositedAt: nil, node: nil,
                               receivedAt: nil, expiredAt: t + Self.lifetime)
            }
        }
    }

    private func relays(_ state: DeliveryState, at t: UInt64) -> [RelayHop] {
        switch state {
        case .onNetwork, .rescued: [RelayHop(node: Self.relay, at: t + 41, size: 1024)]
        case .received: [RelayHop(node: Self.relay, at: t + 34, size: 1024)]
        case .pending, .notDelivered: []
        }
    }

    private func decorate(_ d: Delivery?, id: Int64) -> Delivery? {
        guard let d, let state = state(of: id), let t = at(id) else { return d }
        return delivery(state, at: t)
    }

    /// Every sent message to `contact` as "Deliveries" shows it, newest first.
    private func rows(contact: String) throws -> [DeliveryRowInfo] {
        var all: [DeliveryRowInfo] = []
        for s in [DeliveryState.notDelivered, .pending, .onNetwork, .rescued, .received] {
            all += try device.deliveryPage(contact: contact, state: s, limit: 10_000, offset: 0)
        }
        return all.map { row in
            var row = row
            if let t = at(row.messageId) { row.at = t }
            row.delivery = decorate(row.delivery, id: row.messageId) ?? row.delivery
            return row
        }
        .sorted { ($0.at, $0.messageId) > ($1.at, $1.messageId) }
    }

    // MARK: Decorated reads

    func messagesWith(contact: String) throws -> [Message] {
        var messages = try device.messagesWith(contact: contact).map { m in
            var m = m
            if let t = at(m.id) { m.at = t }
            m.delivery = decorate(m.delivery, id: m.id)
            m.attachments = sent(m.attachments)
            if m.reactions.contains(where: \.mine) {
                lock.withLock { _ = reacted.insert(m.id) }
                m.myReactionState = reactionShown(m.id) ?? m.myReactionState
            }
            return m
        }
        if fakeReceived {
            // UI tests have no second device to write to this one: one
            // received message, its route given by `-BarkingUITestFakeRoute`.
            let at = UInt64(Date().timeIntervalSince1970)
            messages.append(Message(id: 900_001, outgoing: false, body: "hi from Sam", at: at,
                                    delivery: nil, route: "internet:1"))
        }
        if let m = fakeEphemeral(now: UInt64(Date().timeIntervalSince1970)) { messages.append(m) }
        if fakeGifs, seed == nil || seed?.contact == contact {
            let at = UInt64(Date().timeIntervalSince1970)
            for (i, id) in Self.fakeGifIds.enumerated() {
                messages.append(Message(id: 900_101 + Int64(i), outgoing: false, body: "GIF", at: at - 60 + UInt64(i),
                                        delivery: nil, media: MediaInfo(kind: 1, provider: 1, id: id, width: 240, height: 135)))
            }
        }
        return messages
    }

    // MARK: The faked ephemeral

    /// 60 s, not seen until the app reports it; then seen 55 s before that
    /// report, so five seconds are left.
    private func fakeEphemeral(now: UInt64) -> Message? {
        guard ephemeral else { return nil }
        let state: (read: UInt64, seen: UInt64?)? = lock.withLock {
            guard !ephemeralGone else { return nil }
            if ephemeralRead == nil { ephemeralRead = now }
            return ephemeralRead.map { ($0, ephemeralSeen) }
        }
        guard let state else { return nil }
        let seenAt = state.seen.map { $0 - 55 }
        return Message(id: Self.ephemeralId, outgoing: false, body: Self.ephemeralText, at: state.read,
                       delivery: nil, ttlSecs: 60, seenAt: seenAt,
                       expireAt: state.seen.map { $0 + 5 } ?? state.read + 604_800)
    }

    /// When the faked ephemeral is due, once seen and while shown.
    private func fakeExpiry() -> UInt64? {
        lock.withLock { ephemeralGone ? nil : ephemeralSeen.map { $0 + 5 } }
    }

    func nextExpiry() throws -> UInt64? {
        let real = try device.nextExpiry()
        guard let fake = fakeExpiry() else { return real }
        return min(real ?? fake, fake)
    }

    func expireEphemeral() throws -> [Int64] {
        var ids = try device.expireEphemeral()
        let now = UInt64(Date().timeIntervalSince1970)
        let due = lock.withLock { () -> Bool in
            guard let seen = ephemeralSeen, !ephemeralGone, now >= seen + 5 else { return false }
            ephemeralGone = true
            return true
        }
        if due { ids.append(Self.ephemeralId) }
        return ids
    }

    /// The app saw the faked one: its countdown starts, five seconds left.
    func markSeen(ids: [Int64]) throws {
        if ids.contains(Self.ephemeralId) {
            let now = UInt64(Date().timeIntervalSince1970)
            lock.withLock { if ephemeralSeen == nil { ephemeralSeen = now } }
        }
        let real = ids.filter { $0 != Self.ephemeralId }
        if !real.isEmpty { try device.markSeen(ids: real) }
    }

    func deliveriesOf(ids: [Int64]) throws -> [DeliveryUpdate] {
        try device.deliveriesOf(ids: ids).map { u in
            var u = u
            if !u.removed {
                u.delivery = decorate(u.delivery, id: u.messageId)
                if u.myReactionState != nil || lock.withLock({ reacted.contains(u.messageId) }) {
                    u.myReactionState = reactionShown(u.messageId) ?? u.myReactionState
                }
            }
            return u
        }
    }

    func messageDelivery(messageId: Int64) throws -> MessageDelivery? {
        guard let real = try device.messageDelivery(messageId: messageId) else { return nil }
        guard let state = state(of: messageId), let t = at(messageId) else { return real }
        let rescue: (at: UInt64?, state: DeliveryState?) = state == .rescued ? (UInt64(t + 300), .onNetwork) : (nil, nil)
        return MessageDelivery(messageId: messageId, delivery: delivery(state, at: t),
                               devices: deviceDeliveries(state, at: t), relays: relays(state, at: t),
                               ownCopies: real.ownCopies, rescueSentAt: rescue.at,
                               autoResends: real.autoResends, autoResentAt: real.autoResentAt,
                               rescueState: rescue.state)
    }

    func deliveryCounts(contact: String) throws -> DeliveryCounts {
        guard seed?.contact == contact else { return try device.deliveryCounts(contact: contact) }
        let rows = try rows(contact: contact)
        func n(_ s: DeliveryState) -> UInt32 { UInt32(rows.filter { $0.delivery.state == s }.count) }
        return DeliveryCounts(pending: n(.pending), onNetwork: n(.onNetwork), received: n(.received),
                              notDelivered: n(.notDelivered), rescued: n(.rescued))
    }

    func deliveryPage(contact: String, state: DeliveryState, limit: UInt32, offset: UInt32) throws -> [DeliveryRowInfo] {
        guard seed?.contact == contact else {
            return try device.deliveryPage(contact: contact, state: state, limit: limit, offset: offset)
        }
        return Array(try rows(contact: contact).filter { $0.delivery.state == state }
            .dropFirst(Int(offset)).prefix(Int(limit)))
    }

    /// Only the forced Pending message stays among "Your messages" (with
    /// its two devices), and the sync section has one card update for Sam,
    /// so that "Pending" has both sections. The total follows.
    func pendingPackets() throws -> PendingPackets {
        if let network {
            if let fails = network.fails, UInt64(Date().timeIntervalSince1970) >= network.start + fails {
                throw BarkingError.Storage(detail: "locked")
            }
            return try network.read(network.pending)
        }
        var p = try device.pendingPackets()
        guard seed != nil else { return p }
        var packets = Int(p.packets)
        p.messages = p.messages.compactMap { m in
            guard let state = state(of: m.messageId), let t = at(m.messageId) else { return m }
            packets -= Int(m.packets)
            guard state == .pending else { return nil }
            var m = m
            m.sealedAt = t
            m.expiresAt = t + Self.lifetime
            m.packets = 2
            m.devices = 2
            m.devicesLeft = 0
            m.devicesTried = 0
            packets += 2
            return m
        }
        .sorted { ($0.expiresAt, $0.messageId) < ($1.expiresAt, $1.messageId) }
        if !p.sync.contains(where: { $0.kind == .cardUpdate }) {
            p.sync.append(PendingSync(kind: .cardUpdate, packets: 1, names: ["Sam"]))
            packets += 1
        }
        p.packets = UInt32(max(packets, 0))
        return p
    }

    func pendingCount() throws -> UInt32 {
        seed == nil && network == nil ? try device.pendingCount() : try pendingPackets().packets
    }

    // MARK: Sync: offline

    /// The `deliveries` world has no network: a real sync would hold the
    /// core for its whole deadline (every read waits behind it) and could
    /// deposit the seeded messages under their forced states.
    private static let offline = SyncSummary(itemsReceived: 0, sent: 0, newMessages: [], networkUp: false, error: nil)

    // MARK: Retries: the real core, the forced state dropped

    func retryMessage(messageId: Int64) throws {
        let wasForced = lock.withLock { () -> Bool in
            guard forced[messageId] == .notDelivered else { return false }
            forced[messageId] = nil
            return true
        }
        do {
            try device.retryMessage(messageId: messageId)
        } catch BarkingError.NothingToRetry where wasForced {
            // Really still pending on this iPhone: the retry is what it shows now.
        }
    }

    func retryAll(contact: String) throws -> UInt32 {
        let dropped = lock.withLock { () -> UInt32 in
            guard seed?.contact == contact else { return 0 }
            let ids = forced.filter { $0.value == .notDelivered }.map(\.key)
            for id in ids { forced[id] = nil }
            return UInt32(ids.count)
        }
        do {
            return try device.retryAll(contact: contact) + dropped
        } catch BarkingError.NothingToRetry where dropped > 0 {
            return dropped
        }
    }

    // MARK: Everything else: the real device

    func fingerprint() throws -> String { try device.fingerprint() }
    func displayName() throws -> String { try device.displayName() }
    func setDisplayName(name: String) throws { try device.setDisplayName(name: name) }
    func contacts() throws -> [Contact] {
        let all = try device.contacts() + lock.withLock { fakeAccepted }
        guard let inviteLineOverride else { return all }
        return all.map { var c = $0; c.inviteLine = inviteLineOverride; return c }
    }
    func messageRoute(messageId: Int64) throws -> [RouteStepInfo] { try device.messageRoute(messageId: messageId) }
    func sendText(contact: String, text: String, replyTo: Int64?, ttlSecs: UInt32?) throws {
        try device.sendText(contact: contact, text: text, replyTo: replyTo, ttlSecs: ttlSecs)
    }
    func setReactions(message: Int64, emojis: [String]) throws {
        // A new set is a new send: it shows the forced state again.
        lock.withLock { _ = reactionResent.remove(message) }
        try device.setReactions(message: message, emojis: emojis)
    }
    /// The real detail, its state replaced by the forced one while forcing applies.
    func reactionDelivery(message: Int64) throws -> ReactionDelivery? {
        guard var real = try device.reactionDelivery(message: message) else { return nil }
        if let forced = reactionShown(message) { real.delivery.state = forced }
        return real
    }
    /// The forced state goes only once the real resend has succeeded.
    func retryReactions(message: Int64) throws {
        try device.retryReactions(message: message)
        lock.withLock { _ = reactionResent.insert(message) }
    }
    func addContactBytes(card: Data, alias: String?) throws -> String { try device.addContactBytes(card: card, alias: alias) }
    func addContact(card: String, alias: String?) throws -> String { try device.addContact(card: card, alias: alias) }
    func contactCardBytes() throws -> Data { try device.contactCardBytes() }
    func contactCard(displayName: String) throws -> String { try device.contactCard(displayName: displayName) }
    func setAlias(contact: String, alias: String) throws { try device.setAlias(contact: contact, alias: alias) }
    func setContactAvatar(contact: String, avatar: ContactAvatar?) throws {
        try device.setContactAvatar(contact: contact, avatar: avatar)
    }
    func contactAvatars() throws -> [ContactAvatarEntry] { try device.contactAvatars() }
    func removeContact(contact: String) throws { try device.removeContact(contact: contact) }
    func setDraft(contact: String, text: String) throws { try device.setDraft(contact: contact, text: text) }
    func draft(contact: String) throws -> String? { try device.draft(contact: contact) }
    /// Writes wait for the core's lock while the slow sync holds it, as in
    /// barking-ffi (`with_core`).
    func markVerified(contact: String) throws {
        if slowSync != nil { coreGate.lock(); coreGate.unlock() }
        try device.markVerified(contact: contact)
    }
    func unmarkVerified(contact: String) throws {
        if slowSync != nil { coreGate.lock(); coreGate.unlock() }
        try device.unmarkVerified(contact: contact)
    }
    func blockContact(contact: String) throws { try device.blockContact(contact: contact) }
    func unblockContact(contact: String) throws {
        let faked = lock.withLock { () -> Bool in
            guard let i = fakeBlockedRequesters.firstIndex(of: contact) else { return false }
            fakeBlockedRequesters.remove(at: i)
            return true
        }
        if !faked { try device.unblockContact(contact: contact) }
    }
    func blockedContacts() throws -> [Contact] { try device.blockedContacts() }
    func blockedFingerprints() throws -> [String] {
        try (lock.withLock { fakeBlockedRequesters } + device.blockedFingerprints()).sorted()
    }
    func safetyNumber(contact: String) throws -> [String] { try device.safetyNumber(contact: contact) }
    func unreadCounts() throws -> [UnreadCount] { try device.unreadCounts() }
    /// The real summaries, then the faked accepted requests, as the core
    /// lists a contact without a message.
    func chatSummaries() throws -> [ChatSummary] {
        try device.chatSummaries()
            + lock.withLock { fakeAccepted }.map { ChatSummary(contact: $0, last: nil, unread: 0, route: nil) }
    }
    func markRead(contact: String, upTo: Int64) throws { try device.markRead(contact: contact, upTo: upTo) }
    func keyChanges(since: UInt64) throws -> [KeyChange] { try device.keyChanges(since: since) }
    func transparencyLog(limit: UInt32, before: Int64?, securityOnly: Bool) throws -> [LogEntry] {
        try device.transparencyLog(limit: limit, before: before, securityOnly: securityOnly)
    }
    func contactDevices(contact: String) throws -> [MyDeviceInfo] { try device.contactDevices(contact: contact) }
    func sync(deadlineMs: UInt64) throws -> SyncSummary {
        if let slowSync {
            coreGate.lock()
            defer { coreGate.unlock() }
            Thread.sleep(forTimeInterval: slowSync)
            return network?.summary ?? Self.offline
        }
        if let network { return try network.synced() }
        return seed == nil && rescueResult == nil ? try device.sync(deadlineMs: deadlineMs) : Self.offline
    }
    func abandonRestore() throws { try device.abandonRestore() }
    func backupStatus() throws -> BackupStatus {
        guard let backupErasing else { return try device.backupStatus() }
        return Self.erasingBackup(admin: backupErasing)
    }
    /// Written ten days ago, three nodes left.
    private static func erasingBackup(admin: Bool) -> BackupStatus {
        let written = UInt64(Date().timeIntervalSince1970) - 10 * 86_400
        let left = [relay, "QM4T7ZXC", "W2JHR5NB"]
        return BackupStatus(enabled: false, isAdmin: admin, restorePending: false, lastWritten: written, nodes: left,
                            sizeBucket: 0, lastError: nil,
                            erase: EraseSummary(left: UInt32(left.count), until: written + 90 * 86_400))
    }
    /// Seeded, the network is off as for `sync`: nothing leaves.
    func enableBackup(deadlineMs: UInt64) throws -> BackupStatus {
        guard seed == nil else { throw BarkingError.Network(detail: "offline") }
        return try device.enableBackup(deadlineMs: deadlineMs)
    }
    func eraseBackup(deadlineMs: UInt64) throws -> EraseSummary? {
        guard seed == nil else { throw BarkingError.Network(detail: "offline") }
        return try device.eraseBackup(deadlineMs: deadlineMs)
    }
    func restoreContacts(deadlineMs: UInt64) throws -> RestoreSummary {
        try device.restoreContacts(deadlineMs: deadlineMs)
    }
    /// Nothing leaves in the worlds without a network, nor in any UI test
    /// (`UITestNetwork`): the site of a list is a real one.
    func rescueEntry(manual: Bool, deadlineMs: UInt64) throws -> RescueResult {
        if let rescueResult {
            if manual { Thread.sleep(forTimeInterval: 2) }
            return rescueResult
        }
        guard seed == nil, slowSync == nil, !UITestNetwork.isolated else { return .notTested }
        return try device.rescueEntry(manual: manual, deadlineMs: deadlineMs)
    }
    func stopRescue() { device.stopRescue() }
    func cancelRescue() { device.cancelRescue() }
    func relayListWeb() throws -> Bool { try device.relayListWeb() }
    func setRelayListWeb(on: Bool) throws { try device.setRelayListWeb(on: on) }
    func relayListUsage() throws -> [RelayListUsage] { try device.relayListUsage() }
    func maintainPrekeys() throws { try device.maintainPrekeys() }
    /// `-BarkingUITestStampPending`: the search never ends, a third of the
    /// way through; each slice takes half a second, as a real one would.
    func computeStamp(budgetMs: UInt32) throws -> StampProgress {
        guard Self.flag("-BarkingUITestStampPending") else { return try device.computeStamp(budgetMs: budgetMs) }
        Thread.sleep(forTimeInterval: 0.5)
        return StampProgress(ready: false, found: false, evaluated: 30, expected: 100)
    }
    func quickSync(deadlineMs: UInt64) throws -> SyncSummary {
        if let network { return try network.synced() }
        return seed == nil && rescueResult == nil ? try device.quickSync(deadlineMs: deadlineMs) : Self.offline
    }
    func nodes() throws -> [NodeInfo] {
        if let network { return try network.read(network.nodes) }
        return fakeNodes ? fakeNodeList() : try device.nodes()
    }
    func addNode(id: String, addr: String) throws { try device.addNode(id: id, addr: addr) }
    func nodeDetail(id: String) throws -> NodeDetail {
        fakeNodes || network != nil ? try fakeDetail(id) : try device.nodeDetail(id: id)
    }
    /// The node that doesn't match never answers: the screen keeps its cache.
    func refreshNodeInfo(id: String) throws -> NodeDetail {
        if rescueResult != nil { throw BarkingError.Network(detail: "unreachable") }
        guard fakeNodes || network != nil else { return try device.refreshNodeInfo(id: id) }
        if id == Self.nodeIds[1] { throw BarkingError.Network(detail: "unreachable") }
        return try fakeDetail(id)
    }
    func checkAddedNode(id: String) throws -> NodeDetail {
        guard rescueResult == nil, !fakeNodes, network == nil else { return try refreshNodeInfo(id: id) }
        return try device.checkAddedNode(id: id)
    }
    func removeNode(id: String) throws {
        guard fakeNodes else { return try device.removeNode(id: id) }
        _ = lock.withLock { fakeRemoved.insert(id) }
    }
    func blockNode(id: String) throws {
        guard fakeNodes else { return try device.blockNode(id: id) }
        let origin = Self.nodeFixture().first { $0.id == id }?.origin
        lock.withLock { fakeBlocked[id] = BlockedNode(id: id, at: Self.hourNow, origin: origin) }
    }
    func unblockNode(id: String) throws {
        guard fakeNodes else { return try device.unblockNode(id: id) }
        _ = lock.withLock { fakeBlocked.removeValue(forKey: id) }
    }
    func blockedNodes() throws -> [BlockedNode] {
        fakeNodes ? lock.withLock { Array(fakeBlocked.values) } : try device.blockedNodes()
    }
    func addDefaultNodes(entries: [DefaultNode]) throws { try device.addDefaultNodes(entries: entries) }
    func resetDefaultNodes(entries: [DefaultNode]) throws -> UInt32 {
        guard fakeNodes else { return try device.resetDefaultNodes(entries: entries) }
        return lock.withLock {
            defer { fakeDismissed = 0 }
            return fakeDismissed
        }
    }
    func dismissedDefaultsCount() throws -> UInt32 {
        fakeNodes ? lock.withLock { fakeDismissed } : try device.dismissedDefaultsCount()
    }
    func usableNodesIfBlocked(id: String) throws -> UInt32 { fakeNodes ? 2 : try device.usableNodesIfBlocked(id: id) }
    func setPush(settings: PushSettings?) throws { try device.setPush(settings: settings) }
    func notificationPrefs() throws -> NotificationPrefs { try device.notificationPrefs() }
    func setInstant(on: Bool) throws { try device.setInstant(on: on) }
    func setPreview(preview: PushPreview) throws { try device.setPreview(preview: preview) }
    func setInviteNotifications(on: Bool) throws { try device.setInviteNotifications(on: on) }
    func requests() throws -> [ContactRequestInfo] {
        if let fake = lock.withLock({ fakeRequests }) { return fake }
        return try device.requests()
    }
    func requestSafetyNumber(fingerprint: String) throws -> [String] {
        if lock.withLock({ fakeRequests }) != nil { return ["12345", "67890", "13579", "24680", "11223", "44556",
                                                             "77889", "90817", "26354", "48596", "10293", "84756"] }
        return try device.requestSafetyNumber(fingerprint: fingerprint)
    }
    func acceptRequest(fingerprint: String, alias: String?) throws -> String {
        guard let request = try removeFakeRequest(fingerprint) else {
            return try device.acceptRequest(fingerprint: fingerprint, alias: alias)
        }
        lock.withLock {
            fakeAccepted.append(Contact(fingerprint: fingerprint, alias: alias, displayName: request.displayName,
                                        verified: false, inviteLine: .none))
        }
        return fingerprint
    }
    func refuseRequest(fingerprint: String) throws {
        if try removeFakeRequest(fingerprint) == nil { try device.refuseRequest(fingerprint: fingerprint) }
    }
    func blockRequest(fingerprint: String) throws {
        guard try removeFakeRequest(fingerprint) != nil else {
            return try device.blockRequest(fingerprint: fingerprint)
        }
        lock.withLock { fakeBlockedRequesters.append(fingerprint) }
    }
    /// The faked request taken out of the list; nil without the flag, and
    /// `NotFound`, as the core says it, for one no longer there.
    private func removeFakeRequest(_ fingerprint: String) throws -> ContactRequestInfo? {
        try lock.withLock { () throws -> ContactRequestInfo? in
            guard var fake = fakeRequests else { return nil }
            guard let i = fake.firstIndex(where: { $0.fingerprint == fingerprint }) else { throw BarkingError.NotFound }
            let request = fake.remove(at: i)
            fakeRequests = fake
            return request
        }
    }
    func setRequestHidden(fingerprint: String, hidden: Bool) throws {
        let faked = lock.withLock { () -> Bool in
            guard var fake = fakeRequests else { return false }
            for i in fake.indices where fake[i].fingerprint == fingerprint { fake[i].hidden = hidden }
            fakeRequests = fake
            return true
        }
        if !faked { try device.setRequestHidden(fingerprint: fingerprint, hidden: hidden) }
    }
    func markRequestsSeen() throws {
        let faked = lock.withLock { () -> Bool in
            guard var fake = fakeRequests else { return false }
            for i in fake.indices { fake[i].unseen = false }
            fakeRequests = fake
            return true
        }
        if !faked { try device.markRequestsSeen() }
    }
    func takeRequestOverflow() throws -> RequestOverflow {
        if lock.withLock({ fakeRequests }) != nil { return RequestOverflow(evicted: 0, ignored: 0) }
        return try device.takeRequestOverflow()
    }
    func markRequestOpened(fingerprint: String) throws {
        if lock.withLock({ fakeRequests }) == nil { try device.markRequestOpened(fingerprint: fingerprint) }
    }
    func reportableMessages(contact: String) throws -> [ReportableMessage] {
        guard Self.fakeReports else { return try device.reportableMessages(contact: contact) }
        let at = UInt64(Date().timeIntervalSince1970) - 3_600
        return [ReportableMessage(id: 9_001, at: at, sentAt: at, text: "You will regret this.", emojis: [],
                                  attachments: []),
                ReportableMessage(id: 9_002, at: at + 60, sentAt: at + 60, text: nil, emojis: [],
                                  attachments: [ReportAttachment(kind: 5, mime: "image/jpeg", size: 2_411_725,
                                                                 durationMs: nil, fileName: nil)])]
    }
    /// `-BarkingUITestModerationKey`: the stand-in key cannot seal, so the
    /// file is a stand-in too, and Sam has two received messages to choose.
    static var fakeReports: Bool { flag("-BarkingUITestModerationKey") }
    func buildReport(contact: String, messageIds: [Int64], category: ReportCategory,
                     moderationPublic: Data) throws -> ReportFile {
        if Self.fakeReports { return ReportFile(name: "signalement.barkingreport", bytes: Data([0xBA, 0x4C])) }
        return try device.buildReport(contact: contact, messageIds: messageIds, category: category,
                                      moderationPublic: moderationPublic)
    }
    func buildRequestReport(fingerprint: String, category: ReportCategory,
                            moderationPublic: Data) throws -> ReportFile {
        if Self.fakeReports { return ReportFile(name: "signalement.barkingreport", bytes: Data([0xBA, 0x4C])) }
        return try device.buildRequestReport(fingerprint: fingerprint, category: category,
                                             moderationPublic: moderationPublic)
    }
    // MARK: Moderation (`-BarkingUITestExcluded`, `-BarkingUITestExcludedContact`,
    // `-BarkingUITestBulletin`)

    private static func flag(_ name: String) -> Bool { ProcessInfo.processInfo.arguments.contains(name) }
    /// My identity shows as excluded.
    static var identityExcluded: Bool { flag("-BarkingUITestExcluded") }
    /// Every contact shows as excluded.
    static var contactsExcluded: Bool { flag("-BarkingUITestExcludedContact") }
    /// A bulletin issued two hours ago, with three exclusions, shows as applied.
    static var bulletin: Bool { flag("-BarkingUITestBulletin") }
    static var moderationFlags: Bool {
        identityExcluded || contactsExcluded || bulletin || flag("-BarkingUITestStampPending") || fakeReports
    }

    func moderationStatus() throws -> ModerationStatus {
        var status = try device.moderationStatus()
        if network?.stale == true {
            let issued = UInt64(Date().timeIntervalSince1970) - 9 * 86_400
            return ModerationStatus(issuedAt: issued, expiresAt: issued + 72 * 3_600, exclusions: 3, stale: true,
                                    identityExcluded: false, identityExcludedSince: nil)
        }
        if Self.bulletin || Self.identityExcluded {
            let issued = UInt64(Date().timeIntervalSince1970) - 2 * 3_600
            status = ModerationStatus(issuedAt: issued, expiresAt: issued + 72 * 3_600, exclusions: 3,
                                      stale: false, identityExcluded: Self.identityExcluded,
                                      identityExcludedSince: Self.identityExcluded ? "2026-12-11" : nil)
        }
        return status
    }
    func contactExcludedSince(contact: String) throws -> String? {
        if Self.contactsExcluded { return "2026-12-11" }
        return try device.contactExcludedSince(contact: contact)
    }
    func appeal() throws -> String { try device.appeal() }
    func renewCard() throws { try device.renewCard() }
    func invite(contact: String) throws {
        if let inviteFailure { throw inviteFailure }
        try device.invite(contact: contact)
    }
    func inviteStatus(contact: String) throws -> InviteStatus {
        if let inviteStatusOverride { return inviteStatusOverride }
        return try device.inviteStatus(contact: contact)
    }
    func deviceChanges(since: UInt64) throws -> [DeviceChange] {
        guard deviceChanged else { return try device.deviceChanges(since: since) }
        let at = UInt64(Date().timeIntervalSince1970) - 2 * 86_400
        return try contacts().map { DeviceChange(contact: $0.fingerprint, at: at) }
    }
    func protectRoot(key: Data) throws -> RootState { try device.protectRoot(key: key) }
    func unlockRoot(key: Data) throws { try device.unlockRoot(key: key) }
    func lockRoot() { device.lockRoot() }
    func rootState() throws -> RootState { try device.rootState() }
    func rootProtected() throws -> Bool { try device.rootProtected() }
    func resealRoot(phrase: String, key: Data) throws -> RootState { try device.resealRoot(phrase: phrase, key: key) }
    func noteWake(atSecs: UInt64) throws { try device.noteWake(atSecs: atSecs) }
    func wakeStatus() throws -> WakeStatus { try device.wakeStatus() }
    /// `-BarkingUITestLinkedDevices n`: n other devices follow the real list.
    func myDevices() throws -> [MyDeviceInfo] {
        let real = try device.myDevices()
        guard linkedDevices > 0 else { return real }
        let now = UInt64(Date().timeIntervalSince1970)
        return real + (0..<linkedDevices).map { i in
            MyDeviceInfo(id: String(format: "%032x", 0xd00d_0000 + i), name: i == 0 ? "iPad" : "Mac \(i)",
                         issuedAt: now - 86_400, thisDevice: false, admin: false)
        }
    }
    func linkOffer() throws -> Data { try device.linkOffer() }
    func linkDevice(request: Data, withHistory: Bool) throws -> Data {
        try device.linkDevice(request: request, withHistory: withHistory)
    }
    func isPendingLink() throws -> Bool { try device.isPendingLink() }
    func finishLink(package: Data) throws { try device.finishLink(package: package) }
    func transferAdmin(deviceId: String) throws { try device.transferAdmin(deviceId: deviceId) }
    func adminTransferPending() throws -> String? {
        leaving == "handover" ? "ui-test-ipad" : try device.adminTransferPending()
    }
    /// `-BarkingUITestRemoved`: removed by the device list that follows.
    func removed() throws -> RemovedInfo? {
        guard readsAsRemoved else { return try device.removed() }
        return RemovedInfo(version: 2, at: UInt64(Date().timeIntervalSince1970))
    }
    func removeDevice(deviceId: String) throws { try device.removeDevice(deviceId: deviceId) }
    func leave() throws { try device.leave() }
    func transferAndLeave(deviceId: String) throws { try device.transferAndLeave(deviceId: deviceId) }
    func leaveReady() throws -> Bool { leaving == "request" ? true : try device.leaveReady() }
    func leaveState() throws -> LeaveState { leaving == "request" ? .waiting : try device.leaveState() }
    func deleteMessage(messageId: Int64) throws -> DeleteOutcome { try device.deleteMessage(messageId: messageId) }
    func deleteMessages(ids: [Int64]) throws -> DeleteOutcome { try device.deleteMessages(ids: ids) }
    /// The messages "Pending" shows, not the forced ones that really wait too.
    func cancelAllPending() throws -> DeleteOutcome {
        guard seed != nil else { return try device.cancelAllPending() }
        return try device.deleteMessages(ids: try pendingPackets().messages.map(\.messageId))
    }

    // MARK: Media (the real core)

    func configureMedia(klipyKey: String?) { device.configureMedia(klipyKey: klipyKey) }
    func setNetwork(kind: NetworkKind) { device.setNetwork(kind: kind) }
    func runAttachmentTransfers(deadlineMs: UInt64) throws -> TransferSummary {
        try device.runAttachmentTransfers(deadlineMs: deadlineMs)
    }
    func stopAttachmentTransfers() { device.stopAttachmentTransfers() }
    func sendAttachments(contacts: [String], items: [AttachmentInput], caption: String,
                         replyTo: Int64?, ttlSecs: UInt32?) throws -> [Int64] {
        try device.sendAttachments(contacts: contacts, items: items, caption: caption, replyTo: replyTo, ttlSecs: ttlSecs)
    }
    func attachments(messageId: Int64) throws -> [AttachmentInfo] {
        sent(try device.attachments(messageId: messageId))
    }
    func queueAttachments(contacts: [String], items: [QueuedInput], caption: String) throws -> [Int64] {
        try device.queueAttachments(contacts: contacts, items: items, caption: caption)
    }
    func queuedBatches() throws -> [QueuedBatch] { try device.queuedBatches() }
    func completeQueued(batch: Int64, items: [AttachmentInput?]) throws -> [Int64] {
        try device.completeQueued(batch: batch, items: items)
    }
    func shareTargets() throws -> [ShareTarget] { try device.shareTargets() }

    /// `-BarkingUITestAlbumSent`: an upload reads as done, on two nodes.
    private func sent(_ items: [AttachmentInfo]) -> [AttachmentInfo] {
        guard albumSent else { return items }
        return items.map { item in
            guard item.phase == .uploading else { return item }
            var item = item
            item.phase = .sent
            item.doneBytes = item.size
            item.holders = 2
            return item
        }
    }
    func downloadAttachment(messageId: Int64, index: UInt8) throws {
        try device.downloadAttachment(messageId: messageId, index: index)
    }
    func cancelAttachment(messageId: Int64, index: UInt8) throws {
        try device.cancelAttachment(messageId: messageId, index: index)
    }
    func retryAttachment(messageId: Int64) throws { try device.retryAttachment(messageId: messageId) }
    func askAttachmentAgain(messageId: Int64, index: UInt8) throws -> AskOutcome {
        try device.askAttachmentAgain(messageId: messageId, index: index)
    }
    func markVoicePlayed(messageId: Int64, index: UInt8) throws -> Bool {
        try device.markVoicePlayed(messageId: messageId, index: index)
    }
    func nextUnplayedVoice(contact: String, after: Int64) throws -> Int64? {
        try device.nextUnplayedVoice(contact: contact, after: after)
    }
    func mediaProviderFor(kind: MediaKindInfo) -> MediaProviderInfo { device.mediaProviderFor(kind: kind) }
    func mediaProviders() -> [MediaProviderInfo] { device.mediaProviders() }
    func mediaSettings() throws -> MediaSettingsInfo { try device.mediaSettings() }
    func enableMediaProvider(provider: UInt8, warningVersion: UInt16) throws {
        try device.enableMediaProvider(provider: provider, warningVersion: warningVersion)
    }
    func disableMediaProvider(provider: UInt8) throws { try device.disableMediaProvider(provider: provider) }
    func setMediaAutoLoad(on: Bool) throws { try device.setMediaAutoLoad(on: on) }
    func setMediaClipSound(on: Bool) throws { try device.setMediaClipSound(on: on) }
    func mediaSearch(kind: MediaKindInfo, query: String, page: UInt32, utcOffsetSecs: Int32) throws -> MediaPageInfo {
        guard gifResults else { return try device.mediaSearch(kind: kind, query: query, page: page, utcOffsetSecs: utcOffsetSecs) }
        return try fakeMediaPage(kind)
    }
    func mediaTrending(kind: MediaKindInfo, page: UInt32, utcOffsetSecs: Int32) throws -> MediaPageInfo {
        guard gifResults else { return try device.mediaTrending(kind: kind, page: page, utcOffsetSecs: utcOffsetSecs) }
        return try fakeMediaPage(kind)
    }

    /// The fixed page of `kind` (its results carry that kind), behind the
    /// real core's consent check.
    private func fakeMediaPage(_ kind: MediaKindInfo) throws -> MediaPageInfo {
        guard try device.mediaSettings().enabled else { throw BarkingError.Media(kind: .notEnabled, retryAfterSecs: 0) }
        let number: UInt8 = switch kind {
        case .gif: 1
        case .sticker: 2
        case .clip: 3
        case .meme: 4
        }
        let results = ["hello-hi-662", "thumbs-up-17", "dog-wave-3", "party-time-41"].map { id in
            // The first has tags, as Klipy may give; the others none, as it usually does.
            MediaResultInfo(media: MediaInfo(kind: number, provider: 1, id: id, width: 480, height: 270), title: id,
                          tags: id == "hello-hi-662" ? ["hello", "wave"] : [],
                          format: .mp4, previewUrl: "https://preview.invalid/\(id).mp4", previewFormat: .mp4)
        }
        return MediaPageInfo(slots: results.map(MediaSlotInfo.item), next: nil)
    }
    func mediaData(kind: UInt8, provider: UInt8, id: String, utcOffsetSecs: Int32) throws -> MediaDataInfo {
        guard fakeGifs, Self.fakeGifIds.contains(id) else {
            return try device.mediaData(kind: kind, provider: provider, id: id, utcOffsetSecs: utcOffsetSecs)
        }
        lock.withLock { gifDataCalls += 1 }
        guard try device.mediaSettings().enabled else { throw BarkingError.Media(kind: .notEnabled, retryAfterSecs: 0) }
        return MediaDataInfo(bytes: Data(), format: .mp4, author: nil, title: id, tags: ["hello"])
    }
    func mediaPreview(kind: MediaKindInfo, url: String, utcOffsetSecs: Int32) throws -> Data {
        try device.mediaPreview(kind: kind, url: url, utcOffsetSecs: utcOffsetSecs)
    }
    func sendMedia(contact: String, media gif: MediaInfo, utcOffsetSecs: Int32, replyTo: Int64?, ttlSecs: UInt32?) throws {
        try device.sendMedia(contact: contact, media: gif, utcOffsetSecs: utcOffsetSecs, replyTo: replyTo, ttlSecs: ttlSecs)
    }
    func mediaUsage(days: UInt8) throws -> [MediaUsageDayInfo] {
        // Today as the core numbers it: the phone's own date.
        let today = GifDay.number(of: Date())
        if fixedGifUsage { return [MediaUsageDayInfo(day: today, provider: 1, searches: 2, shown: 1, sent: 0, previews: 0)] }
        let calls = lock.withLock { gifDataCalls }
        guard fakeGifs else { return try device.mediaUsage(days: days) }
        return calls == 0 ? [] : [MediaUsageDayInfo(day: today, provider: 1, searches: 0, shown: calls, sent: 0, previews: 0)]
    }
}
#endif
