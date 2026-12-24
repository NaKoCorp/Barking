import SwiftUI
import XCTest
@testable import Barking
@testable import BarkingKit

/// The sky of the network and the words under it: what is drawn, what is
/// said, and what is left out because this iPhone does not know it.
@MainActor
final class NetworkSkyTests: XCTestCase {
    private let t0: UInt64 = 1_800_000_000
    private var now: Date { Date(timeIntervalSince1970: TimeInterval(t0)) }
    private let en = Locale(identifier: "en"), fr = Locale(identifier: "fr")
    private let day: UInt64 = 86_400
    private static let secret = "Bring the blue bag"

    // MARK: Fixtures

    private func node(_ i: Int, _ reliability: Reliability = .good, inUse: Bool = true) -> NodeInfo {
        NodeInfo(id: "N\(i)" + String(repeating: "A", count: 50), addr: "", reliability: reliability, score: 0, manual: false,
                 fromCard: false, lastSeen: 0, latencyMs: nil, inUse: inUse, origin: nil, mySubscriptions: 0, kind: .discovered)
    }

    private func nodes(_ count: Int) -> [NodeInfo] {
        let kinds: [Reliability] = [.good, .fair, .new, .weak, .avoided(until: t0, reason: .unreachable)]
        return (0..<count).map { node($0, kinds[$0 % kinds.count]) }
    }

    private func msg(_ id: Int64, left: UInt64 = 2 * 86_400, sealed: UInt64 = 12 * 60, packets: UInt32 = 1) -> PendingMessage {
        PendingMessage(messageId: id, contact: "c", name: "Sam", body: Self.secret, sealedAt: t0 - sealed,
                       expiresAt: t0 + left, packets: packets, devices: 1, devicesLeft: 0)
    }

    private func pending(_ messages: [PendingMessage], sync: UInt32 = 0) -> PendingPackets {
        PendingPackets(messages: messages, sync: sync > 0 ? [PendingSync(kind: .ownCopy, packets: sync, names: [])] : [],
                       packets: messages.reduce(0) { $0 + $1.packets } + sync)
    }

    private func sky(_ relays: Int = 4, own: UInt32 = 0, sync: UInt32 = 0, up: Bool? = true, syncing: Bool = false) -> NetworkSky {
        .make(nodes: nodes(relays), pending: pending(own > 0 ? [msg(1, packets: own)] : [], sync: sync), up: up, syncing: syncing)
    }

    private func kinds(_ sky: NetworkSky) -> [SkyKind: Int] {
        Dictionary(grouping: SkyDrawing.network(sky).still(), by: \.kind).mapValues(\.count)
    }

    // MARK: What is drawn

    func testFourRelaysAtMostAndTheOthersCounted() {
        for (count, drawn, others) in [(0, 0, 0), (1, 1, 0), (4, 4, 0), (12, 4, 8)] {
            let sky = sky(count)
            XCTAssertEqual(sky.stars.count, drawn, "\(count)")
            XCTAssertEqual(sky.otherRelays, others, "\(count)")
            XCTAssertTrue(sky.relaysRead)
        }
        XCTAssertEqual(sky(12).stars.map(\.name), nodes(4).map(NodeLabels.name), "in the order of the list")
    }

    func testFifteenBlocksAtMostMineFirst() {
        for (own, sync, expected) in [(0, 0, [0, 0, 0]), (1, 0, [1, 0, 0]), (1, 3, [1, 3, 0]), (0, 30, [0, 15, 15]),
                                      (30, 0, [15, 0, 15]), (10, 10, [10, 5, 5])] as [(UInt32, UInt32, [Int])] {
            let sky = sky(own: own, sync: sync)
            XCTAssertEqual([sky.ownBlocks, sky.syncBlocks, sky.otherPackets], expected, "\(own), \(sync)")
            XCTAssertEqual(kinds(sky)[.message] ?? 0, 4 * expected[0], "\(own), \(sync)")
        }
    }

    /// Lit only when the network answered: nothing known is not an answer.
    func testThePathsAreLitOnlyAfterAnAnswer() {
        for up in [nil, false, true] as [Bool?] {
            let kinds = kinds(sky(1, up: up))
            XCTAssertEqual(kinds[.route] != nil, up == true, "\(String(describing: up))")
            XCTAssertEqual(kinds[.relay] != nil, up == true, "\(String(describing: up))")
            XCTAssertEqual(kinds[.ahead] != nil, up != true, "\(String(describing: up))")
        }
        XCTAssertTrue(sky(up: true, syncing: true).lit, "a sync that begins puts nothing out")
        XCTAssertFalse(sky(up: nil, syncing: true).lit, "nor lights anything")
        let alone = NetworkSky.make(nodes: nodes(1), pending: nil, up: true, syncing: false, lights: false)
        XCTAssertNil(kinds(alone)[.relay], "a relay that did not answer just now")
    }

    func testAnAvoidedRelayHasNoPath() {
        let avoided = NetworkSky.make(nodes: [node(0, .avoided(until: t0, reason: .messageLost))], pending: nil, up: true, syncing: false)
        XCTAssertNil(kinds(avoided)[.route])
        XCTAssertNil(kinds(avoided)[.ahead])
        XCTAssertEqual(kinds(avoided)[.relayDown], 5)
    }

    /// The page of one relay. A lit path says that this relay answers: none
    /// to a relay the phone does not use, which it may never have asked.
    func testTheSkyOfARelay() async {
        let d = FakeDevice()
        d.nodeList = nodes(1)
        let m = model(d)
        await m.syncNow()
        XCTAssertEqual(m.state, .answered)

        let used = m.sky(of: node(0, .new), unreachable: false)
        XCTAssertEqual([kinds(used)[.relay], kinds(used)[.relayDown], kinds(used)[.ahead]], [4, nil, nil])
        XCTAssertNotNil(kinds(used)[.route])
        XCTAssertEqual(used.description(locale: en), "Your iPhone and 1 relay. The network answered at the last sync.")

        let heardOf = m.sky(of: node(0, .new, inUse: false), unreachable: false)
        XCTAssertEqual([kinds(heardOf)[.relay], kinds(heardOf)[.relayDown], kinds(heardOf)[.route], kinds(heardOf)[.ahead]],
                       [nil, 4, nil, nil], "dim, and no path at all")
        XCTAssertEqual(heardOf.description(locale: en),
                       "Your iPhone and a relay it does not use. The network answered at the last sync.")
        XCTAssertEqual(heardOf.description(locale: fr),
                       "Ton iPhone et un relais qu’il n’utilise pas. Le réseau a répondu à la dernière synchro.")

        let silent = m.sky(of: node(0, .new), unreachable: true)
        XCTAssertEqual([kinds(silent)[.relay], kinds(silent)[.relayDown], kinds(silent)[.route]], [nil, 4, nil])
        XCTAssertNotNil(kinds(silent)[.ahead])
        XCTAssertEqual(silent.description(locale: en), "Your iPhone and 1 relay. This relay did not answer just now.")
        XCTAssertEqual(silent.description(locale: fr), "Ton iPhone et 1 relais. Ce relais n’a pas répondu à l’instant.")
    }

    /// The form alone tells how reliable a relay has been.
    func testEachReliabilityHasItsOwnStar() {
        let forms = nodes(5).map { Set(RelayStar.cells($0.reliability).map { SkyDrawing.Place(x: $0.x, y: $0.y) }) }
        XCTAssertEqual(Set(forms).count, 5)
        XCTAssertEqual(forms.map(\.count), [13, 5, 4, 3, 5])
    }

    func testShapesNeverMeet() {
        for relays in 0...5 {
            for own in [0, 1, 2, 7, 30] as [UInt32] {
                let dots = SkyDrawing.network(sky(relays, own: own, sync: 3)).still()
                XCTAssertEqual(Set(dots.map { SkyDrawing.Place(x: $0.x, y: $0.y) }).count, dots.count, "\(relays), \(own)")
                XCTAssertTrue(dots.allSatisfy { (0..<72).contains($0.x) && (0..<33).contains($0.y) }, "\(relays), \(own)")
            }
        }
    }

    // MARK: Plates

    /// At every size at which the sky is drawn, on the narrowest screen: no
    /// word meets another, hides a dot or leaves the sky.
    func testPlatesNeverMeet() {
        let long = NodeInfo(id: "L", addr: "", reliability: .good, score: 0, manual: false, fromCard: false, lastSeen: 0,
                            latencyMs: nil, inUse: true,
                            origin: OriginView(asn: 1, asName: "Infomaniak Network SA, Genève", country: "CH", verdict: .matches),
                            mySubscriptions: 0, kind: .discovered)
        for relays in [0, 1, 2, 3, 4, 12] {
            for own in [0, 1, 2, 5, 30, 40_000] as [UInt32] {
                for sync in [0, 3] as [UInt32] {
                    let sky = NetworkSky.make(nodes: Array((0..<relays).map { _ in long }),
                                              pending: pending(own > 0 ? [msg(1, packets: own)] : [], sync: sync), up: true, syncing: false)
                    for locale in [en, fr] {
                        for size in DynamicTypeSize.allCases where !size.isAccessibilitySize {
                            let plates = NetworkSkyView.plates(sky, locale: locale, typeSize: size)
                            let width = SkyPlate.width(for: plates.map(\.frame), over: .network(sky))
                            XCTAssertLessThanOrEqual(width ?? .infinity, 335, "\(relays), \(own), \(sync), \(locale.identifier), \(size)")
                        }
                    }
                }
            }
        }
    }

    // MARK: In words

    func testTheDescription() {
        XCTAssertEqual(sky(4, own: 1, sync: 3).description(locale: en),
                       "Your iPhone and 4 relays. The network answered at the last sync. 1 packet of your messages and 3 of the sync wait.")
        XCTAssertEqual(sky(4, own: 1, sync: 3).description(locale: fr),
                       "Ton iPhone et 4 relais. Le réseau a répondu à la dernière synchro. 1 paquet de tes messages et 3 de la synchro attendent.")
        XCTAssertEqual(sky(12, own: 2, up: false).description(locale: en),
                       "Your iPhone and 12 relays. The network did not answer at the last sync. 2 packets of your messages wait.")
        XCTAssertEqual(sky(1, sync: 1, up: nil).description(locale: en),
                       "Your iPhone and 1 relay. Not synced yet. 1 packet of the sync waits.")
        XCTAssertEqual(sky(0, syncing: true).description(locale: fr), "Ton iPhone, sans relais. Une synchro est en cours. Rien n’attend.")
    }

    /// Not read is not none: neither "without a relay" nor "nothing waits".
    func testWhatWasNotReadIsNotSaidToBeNone() {
        let unread = NetworkSky.make(nodes: nil, pending: nil, up: nil, syncing: false)
        XCTAssertEqual(unread.description(locale: en), "Your iPhone. Its relays could not be read yet. Not synced yet.")
        XCTAssertEqual(unread.description(locale: fr), "Ton iPhone. Ses relais n’ont pas encore pu être lus. Pas encore synchronisé.")
        XCTAssertFalse(unread.relaysRead)
    }

    // MARK: The light

    func testTheLightRunsOnlyDuringASync() {
        XCTAssertNil(NetworkSkyView.light(sky()))
        XCTAssertNil(NetworkSkyView.light(sky(0, syncing: true)), "no path")
        XCTAssertEqual(NetworkSkyView.light(sky(4, syncing: true))?.paths.count, 4)
        let five = NetworkSky.make(nodes: [node(0, .avoided(until: t0, reason: .unreachable)), node(1)], pending: nil, up: true, syncing: true)
        XCTAssertEqual(NetworkSkyView.light(five)?.paths.count, 1, "not to an avoided relay")
        XCTAssertNil(NetworkSkyView.light(.make(nodes: [node(0, inUse: false)], pending: nil, up: true, syncing: true)),
                     "nor to one not in use")
    }

    func testTheLightMovesOneCellAStepOnThePath() throws {
        let light = SkyLight(paths: [(0..<30).map { SkyDrawing.Place(x: $0, y: 0) }])
        let first = Set(light.dots(step: 100).map(\.x)), next = Set(light.dots(step: 101).map(\.x))
        XCTAssertEqual(Set(first.map { $0 + 1 }).intersection(next).count, first.filter { $0 < 29 }.count)
        XCTAssertTrue(first.isSubset(of: 0..<30))
    }

    @Observable @MainActor final class Shown {
        var sky: NetworkSky
        var phase = ScenePhase.active
        init(_ sky: NetworkSky) { self.sky = sky }
    }

    private struct Live: View {
        let shown: Shown
        var body: some View { NetworkSkyView(sky: shown.sky).environment(\.scenePhase, shown.phase) }
    }

    /// Whether two pictures taken a moment apart differ, over a second.
    private func moves(_ window: UIWindow) async throws -> Bool {
        let first = try XCTUnwrap(ScreenPixels(window))
        for _ in 0..<10 {
            try await Task.sleep(for: .milliseconds(90))
            if try XCTUnwrap(ScreenPixels(window)).peak(to: first) > 40 { return true }
        }
        return false
    }

    /// It stops with the sync, and in the background.
    func testTheLightStopsWithTheSyncAndOutOfSight() async throws {
        try XCTSkipIf(UIAccessibility.isReduceMotionEnabled || ProcessInfo.processInfo.isLowPowerModeEnabled)
        let shown = Shown(sky(4, own: 1, syncing: true))
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let window = UIWindow(windowScene: try XCTUnwrap(scenes.first))
        window.frame = CGRect(x: 0, y: 0, width: 335, height: 33 * DotSky.pitch)
        window.rootViewController = UIHostingController(rootView: Color.surface.overlay(alignment: .top) { Live(shown: shown) }
            .ignoresSafeArea().environment(\.locale, en))
        window.makeKeyAndVisible()
        defer { window.isHidden = true }
        try await Task.sleep(for: .milliseconds(500))
        var moving = try await moves(window)
        XCTAssertTrue(moving, "nothing runs during a sync")
        shown.phase = .background
        try await Task.sleep(for: .milliseconds(500))
        moving = try await moves(window)
        XCTAssertFalse(moving, "it runs with nobody to see it")
        shown.phase = .active
        try await Task.sleep(for: .milliseconds(500))
        moving = try await moves(window)
        XCTAssertTrue(moving, "it does not come back")
        shown.sky = sky(4, own: 1)
        try await Task.sleep(for: .milliseconds(500))
        moving = try await moves(window)
        XCTAssertFalse(moving, "it runs after the sync")
    }

    // MARK: The time left

    func testTheDotsGoOutOneByOne() {
        let life = 14 * day
        func dots(_ left: UInt64) -> Int { PendingModel.Row(msg(1, left: left, sealed: life - left)).dotsLeft(now: now) }
        XCTAssertEqual(dots(life), 14)
        XCTAssertEqual(dots(life - 60), 14)
        XCTAssertEqual(dots(13 * day), 13)
        XCTAssertEqual(dots(day + 1), 2)
        XCTAssertEqual(dots(day), 1)
        XCTAssertEqual(dots(60), 1, "one until the end")
        let row = PendingModel.Row(msg(1, left: 60))
        XCTAssertEqual(row.dotsLeft(now: now.addingTimeInterval(60)), 0)
        XCTAssertEqual(row.dotsLeft(now: now.addingTimeInterval(-90 * 86_400)), 14, "a clock set back")
    }

    // MARK: What waits

    func testTheQueueHasThreeLinesTheFirstToExpireFirst() {
        let queue = NetworkQueue(pending([msg(1, left: 9 * day), msg(2, left: 3_600), msg(3, left: 3 * day), msg(4, left: 5 * day)], sync: 3),
                                 now: now, locale: en)
        XCTAssertEqual(queue.lines.map(\.id), [2, 3, 4])
        XCTAssertEqual(queue.messages, 4)
        XCTAssertEqual(queue.title(locale: en), "4 messages waiting")
        XCTAssertEqual(queue.syncPackets, 3)
        XCTAssertEqual(queue.lines[0].spoken, "Sam, waiting for 12 min, expires in 1 h")
        XCTAssertEqual(queue.lines.map(\.warn), [true, false, false])
    }

    /// The page is opened in front of others: no text of a message in what
    /// it is given to show.
    func testTheQueueHoldsNoText() {
        var text = ""
        dump(NetworkQueue(pending([msg(1), msg(2)]), now: now, locale: en), to: &text)
        XCTAssertTrue(text.contains("Sam"))
        XCTAssertFalse(text.contains(Self.secret), text)
    }

    func testTheTitleOfTheQueue() {
        func title(_ p: PendingPackets, _ l: Locale) -> String { NetworkQueue(p, now: now, locale: l).title(locale: l) }
        XCTAssertEqual(title(pending([msg(1)]), en), "1 message waiting")
        XCTAssertEqual(title(pending([msg(1), msg(2)]), fr), "2 messages en attente")
        XCTAssertEqual(title(pending([]), en), "Nothing waits on this iPhone")
        XCTAssertEqual(title(pending([], sync: 2), en), "None of your messages are waiting.", "the sync's packets still wait")
    }

    /// A message whose lifetime is over leaves the page on the minute,
    /// though nothing was read since.
    func testAnExpiredMessageNoLongerWaits() {
        let list = pending([msg(1, left: 60), msg(2, left: 120, packets: 2)], sync: 1)
        XCTAssertEqual(list.alive(at: now.addingTimeInterval(59)).messages.count, 2, "never early")
        let later = list.alive(at: now.addingTimeInterval(60))
        XCTAssertEqual(later.messages.map(\.messageId), [2])
        XCTAssertEqual(later.packets, 3)
        XCTAssertEqual(NetworkQueue(list, now: now.addingTimeInterval(120), locale: en).messages, 0)
    }

    /// The last one expired and never left: the page says that nothing
    /// waits, not that it went out.
    func testTheCardAfterAnExpiryClaimsNoDeparture() {
        for (locale, title) in [(en, "Nothing waits on this iPhone"), (fr, "Rien n’attend sur cet iPhone")] {
            let queue = NetworkQueue(pending([msg(1, left: 60)]), now: now.addingTimeInterval(60), locale: locale)
            XCTAssertTrue(queue.isEmpty)
            XCTAssertEqual(queue.title(locale: locale), title)
            XCTAssertTrue(queue.lines.isEmpty)
        }
        for language in ["en", "fr"] {
            for gone in ["Everything has gone out.", "Nothing pending. Everything has gone out."] {
                XCTAssertEqual(Bundle.strings(for: Locale(identifier: language)).localizedString(forKey: gone, value: "none", table: nil), "none")
            }
        }
    }

    /// Offline, Chats says that a message waits, and that it expires: never
    /// that it will leave. The days are the core's.
    func testTheOfflineBannerPromisesNoDeparture() {
        let key = "Messages wait here until one answers. They expire after about 7 days."
        XCTAssertEqual(messageLifetimeSecs(), 7 * 86_400, "the sentence says 7 days")
        XCTAssertEqual(text(key, en), key)
        XCTAssertEqual(text(key, fr), "Les messages attendent ici qu’un relais réponde. Ils expirent au bout de 7 jours environ.")
        XCTAssertEqual(text("Messages wait and leave as soon as one is.", fr), "none")
    }

    /// Beside "Up to date", a failed read must not say the opposite.
    func testAFailedReadSaysWhatMayHaveChanged() {
        let key = "This may have changed: the last read failed."
        XCTAssertEqual(text(key, en), key)
        XCTAssertEqual(text(key, fr), "Cela a pu changer : la dernière lecture a échoué.")
        XCTAssertEqual(text("Not up to date: the last read failed.", fr), "none")
    }

    private func text(_ key: String, _ locale: Locale) -> String {
        Bundle.strings(for: locale).localizedString(forKey: key, value: "none", table: nil)
            .replacingOccurrences(of: "\u{00A0}", with: " ")
    }

    func testDurationsInDaysFromTwo() {
        func expires(_ left: UInt64, _ l: Locale) -> String {
            PendingModel.meta(for: PendingModel.Row(msg(1, left: left)), now: now, bundle: .strings(for: l), locale: l).expires
                .replacingOccurrences(of: "\u{00A0}", with: " ").replacingOccurrences(of: "\u{202F}", with: " ")
        }
        XCTAssertEqual(expires(47 * 3_600, en), "expires in 47 h")
        XCTAssertEqual(expires(2 * day, en), "expires in 2 d")
        XCTAssertEqual(expires(2 * day, fr), "expire dans 2 j")
        let over = PendingModel.meta(for: PendingModel.Row(msg(1, left: 0)), now: now, bundle: .strings(for: fr), locale: fr)
        XCTAssertEqual(over.expires, "expiré")
    }

    // MARK: The state

    private func model(_ d: FakeDevice, _ runner: any CallRunner = DirectRunner()) -> NetworkModel {
        NetworkModel(core: CoreService(device: d, runner: runner))
    }

    func testTheStateFollowsTheRelaysAndTheSync() async {
        let d = FakeDevice()
        d.nodesError = BarkingError.Storage(detail: "locked")
        let m = model(d)
        XCTAssertEqual(m.state, .loading)
        await m.load()
        XCTAssertEqual(m.state, .unreadable, "never \"No relay\"")
        XCTAssertTrue(m.state.canSync)
        d.nodesError = nil
        await m.load()
        XCTAssertEqual(m.state, .noRelay)
        XCTAssertFalse(m.state.canSync)
        d.nodeList = [node(0, inUse: false)]
        await m.load()
        XCTAssertEqual(m.state, .noneInUse)
        XCTAssertTrue(m.state.canSync, "a sync may find one")
        d.nodeList = nodes(2)
        await m.load()
        XCTAssertEqual(m.state, .notSynced)
        XCTAssertNil(m.lastSyncLine(locale: en))
        await m.syncNow()
        XCTAssertEqual(m.state, .answered)
        d.nodesError = BarkingError.Storage(detail: "locked")
        await m.load()
        XCTAssertEqual(m.state, .answered, "what was read stays")
        XCTAssertTrue(m.loadFailed)
    }

    /// A sync that reached nobody is a try, not a sync.
    func testTheLineOfTheLastSync() async throws {
        let d = FakeDevice()
        d.nodeList = nodes(1)
        d.summary = SyncSummary(itemsReceived: 0, sent: 3, newMessages: [], networkUp: true, error: nil)
        let m = model(d)
        await m.syncNow()
        var line = try XCTUnwrap(m.lastSyncLine(bundle: .strings(for: en), locale: en))
        XCTAssertTrue(line.hasPrefix("last sync ") && line.hasSuffix(" · Sent 3 packets"), line)
        d.summary = SyncSummary(itemsReceived: 0, sent: 0, newMessages: [], networkUp: false, error: nil)
        await m.syncNow()
        line = try XCTUnwrap(m.lastSyncLine(bundle: .strings(for: fr), locale: fr))
        XCTAssertTrue(line.hasPrefix("dernier essai "), line)
        XCTAssertFalse(line.contains("·"), line)
    }

    /// A sync stopped on this iPhone: the page, its line, the button and the
    /// sky say so, and none of them speaks for the relays.
    func testASyncStoppedHereIsNotTheRelays() async throws {
        let d = FakeDevice()
        d.nodeList = nodes(2)
        d.syncError = BarkingError.Storage(detail: "locked")
        let m = model(d)
        var said: [String] = []
        m.announce = { said.append($0) }
        for (l, state, sky) in [(en, "Could not sync just now", "The last sync was stopped on this iPhone."),
                                (fr, "Synchro impossible pour l’instant", "La dernière synchro a été arrêtée sur cet iPhone.")] {
            await m.syncAndSay(locale: l)
            XCTAssertEqual(m.state, .failedHere)
            XCTAssertEqual(said.last, state)
            XCTAssertEqual(m.result?.text(bundle: .strings(for: l), locale: l), state)
            XCTAssertTrue(m.sky(waiting: nil, at: now).description(locale: l).contains(sky))
            let line = try XCTUnwrap(m.lastSyncLine(bundle: .strings(for: l), locale: l))
            XCTAssertTrue(line.hasPrefix(l == en ? "last try " : "dernier essai "), line)
        }
        XCTAssertNil(m.internetReachable, "nothing is known of the network")
        XCTAssertFalse(m.sky(waiting: nil, at: now).lit)
        XCTAssertTrue(m.state.canSync)
        XCTAssertNotNil(m.state.note)
        // A relay answered, then the core could not read its own state.
        d.syncError = nil
        d.summary = SyncSummary(itemsReceived: 0, sent: 0, newMessages: [], networkUp: true, error: "storage: locked")
        await m.syncNow()
        XCTAssertEqual(m.state, .failedHere)
        XCTAssertEqual(m.internetReachable, true)
        d.summary = SyncSummary(itemsReceived: 0, sent: 0, newMessages: [], networkUp: false, error: nil)
        await m.syncNow()
        XCTAssertEqual(m.state, .silent)
    }

    /// How many packets wait comes from what the page read, without those
    /// whose time is over; not read, no number is given.
    func testStillUnreachableCountsWhatWasRead() async {
        let d = FakeDevice()
        d.nodeList = nodes(1)
        d.summary = SyncSummary(itemsReceived: 0, sent: 0, newMessages: [], networkUp: false, error: nil)
        d.deliveryError = BarkingError.Storage(detail: "locked")
        let m = model(d)
        await m.syncNow()
        XCTAssertEqual(m.result, .unreachable(waiting: nil))
        XCTAssertEqual(m.result?.text(bundle: .strings(for: en), locale: en), "No relay answers")
        d.deliveryError = nil
        let soon = UInt64(Date().timeIntervalSince1970) + 3_600
        func message(_ id: Int64, _ expiry: UInt64) -> PendingMessage {
            PendingMessage(messageId: id, contact: "a", name: "Sam", body: "x", sealedAt: soon - 7_200, expiresAt: expiry,
                           packets: 2, devices: 1, devicesLeft: 0)
        }
        d.pendingInfo = pending([message(1, soon), message(2, soon - 7_000)])
        await m.syncNow()
        XCTAssertEqual(m.result, .unreachable(waiting: 2))
    }

    /// A packet whose time is over is drawn neither here nor on Pending.
    func testTheSkyDropsWhatIsOver() {
        let m = model(FakeDevice()), list = pending([msg(1, left: 60), msg(2, left: 9_000)])
        XCTAssertEqual(m.sky(waiting: list, at: now).packets?.own, 2)
        XCTAssertEqual(m.sky(waiting: list, at: now.addingTimeInterval(60)).packets?.own, 1)
    }

    func testTheButtonSaysWhatTheSyncDid() async {
        let d = FakeDevice()
        d.nodeList = nodes(1)
        let m = model(d)
        var said: [String] = []
        m.announce = { said.append($0) }
        await m.appear()
        XCTAssertEqual(said, [], "nobody pressed anything")
        await m.syncAndSay(locale: fr)
        XCTAssertEqual(said, ["À jour"])
    }

    func testAnUnreadQueueIsNotEmpty() async {
        let d = FakeDevice()
        d.nodeList = nodes(1)
        d.deliveryError = BarkingError.Storage(detail: "locked")
        let m = model(d)
        await m.load()
        XCTAssertNil(m.queue)
        XCTAssertTrue(m.queueFailed)
        XCTAssertNil(m.sky(waiting: m.queue, at: now).packets)
        d.deliveryError = nil
        d.pendingInfo = pending([msg(1)])
        await m.load()
        XCTAssertFalse(m.queueFailed)
        XCTAssertEqual(m.queue?.messages.count, 1)
    }

    /// What is still shown keeps its title when a later read fails.
    func testAFailedReadKeepsTheCount() async {
        let d = FakeDevice()
        d.nodeList = nodes(1)
        let m = model(d)
        func title() -> String { m.title(of: m.queue.map { NetworkQueue($0, now: now, locale: en) }, locale: en) }
        XCTAssertEqual(title(), "Reading what waits…")
        d.deliveryError = BarkingError.Storage(detail: "locked")
        await m.load()
        XCTAssertEqual(title(), "What waits could not be read")
        d.deliveryError = nil
        d.pendingInfo = pending([msg(1), msg(2)])
        await m.load()
        XCTAssertEqual(title(), "2 messages waiting")
        d.deliveryError = BarkingError.Storage(detail: "locked")
        await m.load()
        XCTAssertTrue(m.queueFailed)
        XCTAssertEqual(title(), "2 messages waiting")
    }

    /// A delivery that moved reads what waits, and only that.
    func testADeliveryReadsTheQueueAlone() async {
        let d = FakeDevice()
        d.nodeList = nodes(1)
        let m = model(d)
        await m.load()
        d.nodeList = nodes(3)
        d.pendingInfo = pending([msg(1)])
        await m.loadQueue()
        XCTAssertEqual(m.queue?.messages.count, 1)
        XCTAssertEqual(m.inUse.count, 1)
    }

    /// The first read of a load ends after the whole of the next one.
    private final class LateRunner: CallRunner, @unchecked Sendable {
        let late: String
        private let lock = NSLock()
        private var held = false, released = false
        init(late: String) { self.late = late }

        var isHeld: Bool { lock.withLock { held } }
        func release() { lock.withLock { released = true } }

        func run<T: Sendable>(_ name: String, _ body: @escaping @Sendable () throws -> T) async throws -> T {
            let first = lock.withLock { () -> Bool in
                guard name == late, !held else { return false }
                held = true
                return true
            }
            let value = try body()
            while first, !lock.withLock({ released }) { try await Task.sleep(for: .milliseconds(5)) }
            return value
        }
    }

    func testALateReadNeverReplacesANewerOne() async throws {
        for name in ["nodes", "pending-packets"] {
            let d = FakeDevice()
            d.nodeList = nodes(1)
            d.pendingInfo = pending([msg(1)])
            let runner = LateRunner(late: name)
            let m = model(d, runner)
            let old = Task { await m.load() }
            while !runner.isHeld { try await Task.sleep(for: .milliseconds(5)) }
            d.nodeList = nodes(3)
            d.pendingInfo = pending([])
            await m.load()
            XCTAssertEqual(m.inUse.count, 3, name)
            runner.release()
            await old.value
            XCTAssertEqual(m.inUse.count, 3, name)
            XCTAssertEqual(m.queue?.messages.count, 0, name)
        }
    }

    // MARK: The relay's page

    func testTheTitleOfARelayIsHowReliableItIs() throws {
        let l = NodeLabels.Lang(bundle: .strings(for: fr), locale: fr, timeZone: try XCTUnwrap(TimeZone(identifier: "UTC")))
        let titles = nodes(4).map { NodeLabels.reliabilityTitle($0.reliability, now: now, lang: l) }
        XCTAssertEqual(titles, ["Bonne fiabilité", "Fiabilité moyenne", "Nouveau relais", "Fiabilité fragile"])
        let avoided = NodeLabels.reliabilityTitle(.avoided(until: t0 + 9 * day, reason: .unreachable), now: now, lang: l)
        XCTAssertTrue(avoided.hasPrefix("Évité jusqu"), avoided)
    }

    // MARK: What VoiceOver reads

    func testTheSkyIsOneImageAndNoneAtTheLargestSizes() throws {
        let sky = sky(4, own: 1)
        func view(_ size: DynamicTypeSize) -> some View {
            NetworkSkyView(sky: sky).environment(\.locale, en).environment(\.scenePhase, .active).dynamicTypeSize(size)
        }
        let host = AccessibilityProbe.host(view(.large))
        let image = try XCTUnwrap(AccessibilityProbe.find("Network", in: host))
        XCTAssertTrue(image.accessibilityTraits.contains(.image))
        XCTAssertFalse(image.accessibilityTraits.contains(.button))
        XCTAssertEqual(image.accessibilityValue, sky.description(locale: en))
        for word in ["you", "waiting"] { XCTAssertNil(AccessibilityProbe.find(word, in: host), word) }
        XCTAssertNil(AccessibilityProbe.find("Network", in: AccessibilityProbe.host(view(.accessibility1))))
    }
}
