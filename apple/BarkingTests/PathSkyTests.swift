import XCTest
@testable import Barking
@testable import BarkingKit

/// What the sky of a message's path may say: only what this phone recorded.
/// Unknown is never drawn nor said.
@MainActor
final class PathSkyTests: XCTestCase {
    /// On a ten minute mark, as the core rounds a packet's expiry.
    private let t0: UInt64 = 1_800_000_000
    private let week: TimeInterval = 604_800
    private let en = Locale(identifier: "en")
    private let fr = Locale(identifier: "fr")

    /// What the record holds, and not that no relay ever took the message: a
    /// resend erases the relays of the sending before it.
    private let noRelay = (en: "No relay is recorded for the message for Alice.",
                           fr: "Aucun relais n’est enregistré pour le message destiné à Alice.")

    // MARK: Fixtures

    private func date(_ after: TimeInterval) -> Date {
        Date(timeIntervalSince1970: TimeInterval(t0) + after)
    }

    private func delivery(_ state: DeliveryState, sealed: UInt64? = nil, deposited: UInt64? = nil,
                          received: UInt64? = nil, expired: UInt64? = nil, devices: UInt32 = 1,
                          devicesReceived: UInt32 = 0, left: UInt32 = 0, tried: UInt32 = 0,
                          pending: UInt32 = 0) -> Delivery {
        Delivery(state: state, sealedAt: sealed ?? t0, depositedAt: deposited, receivedAt: received,
                 expiredAt: expired, devices: devices, devicesReceived: devicesReceived, devicesLeft: left,
                 devicesTried: tried, devicesPending: pending)
    }

    private func sheet(_ d: Delivery, _ nodes: [String] = [], devices: [DeviceDelivery] = [], hops: [RelayHop]? = nil,
                       rescueSentAt: UInt64? = nil, rescueState: DeliveryState? = nil) -> MessageDelivery {
        let relays = nodes.enumerated().map { RelayHop(node: $1, at: t0 + 10 + UInt64($0), size: 1024) }
        return MessageDelivery(messageId: 7, delivery: d, devices: devices, relays: hops ?? relays,
                               ownCopies: OwnCopies(total: 0, left: 0, waiting: 0),
                               rescueSentAt: rescueSentAt, rescueState: rescueState)
    }

    private func step(_ name: String, _ node: String? = nil, own: Bool = false) -> RouteStepInfo {
        RouteStepInfo(at: t0, step: name, node: node, size: nil, deviceName: nil, own: own)
    }

    private func sent(_ md: MessageDelivery, after: TimeInterval = 60) throws -> PathSky {
        try XCTUnwrap(PathSky.sent(md, now: date(after), lifetime: week))
    }

    private func onNetwork(_ nodes: [String], sealed: UInt64? = nil) -> MessageDelivery {
        let first = (sealed ?? t0) + 10
        let hops = nodes.enumerated().map { RelayHop(node: $1, at: first + UInt64($0), size: 1024) }
        return sheet(delivery(.onNetwork, sealed: sealed, deposited: first, left: 1), hops: hops)
    }

    private func relays(_ nodes: [String], keep: Bool) -> [PathSky.Relay] {
        nodes.map { PathSky.Relay(node: $0, keeps: keep) }
    }

    private func check(_ sky: PathSky, _ english: String, _ french: String, line: UInt = #line) {
        XCTAssertEqual(sky.description(contact: "Alice", locale: en), english, line: line)
        XCTAssertEqual(sky.description(contact: "Alice", locale: fr), french, line: line)
    }

    private func notes(_ sky: PathSky, _ locale: Locale) -> [String] {
        sky.notes.map { $0.text(contact: "Alice", locale: locale) }
    }

    // MARK: Sent, one test per line of the table

    func testSealedNotDeposited() throws {
        let sky = try sent(sheet(delivery(.pending, pending: 1)))
        XCTAssertEqual(sky, PathSky(direction: .sent, relays: [], others: 0, arrived: false, notes: []))
        check(sky, noRelay.en,
              noRelay.fr)
        // A deposit whose answer was lost: a relay may have it, which is not known.
        XCTAssertEqual(try sent(sheet(delivery(.pending, tried: 1, pending: 1))), sky)
    }

    func testOnTheNetworkEachRelayKeepsIt() throws {
        let sky = try sent(onNetwork(["AAAA1111", "BBBB2222", "CCCC3333"]))
        XCTAssertEqual(sky, PathSky(direction: .sent, relays: relays(["AAAA1111", "BBBB2222", "CCCC3333"], keep: true),
                                    others: 0, arrived: false, notes: []))
        check(sky, "Your iPhone left the message for Alice at relays AAAA1111, BBBB2222, and CCCC3333. It can wait there until it is picked up or expires.",
              "Ton iPhone a laissé le message pour Alice aux relais AAAA1111, BBBB2222 et CCCC3333. Il peut y attendre jusqu’à ce qu’il soit récupéré ou expire.")
        check(try sent(onNetwork(["AAAA1111"])),
              "Your iPhone left the message for Alice at relay AAAA1111. It can wait there until it is picked up or expires.",
              "Ton iPhone a laissé le message pour Alice au relais AAAA1111. Il peut y attendre jusqu’à ce qu’il soit récupéré ou expire.")
    }

    func testPastItsLifetimeNoRelayKeepsIt() throws {
        let md = onNetwork(["AAAA1111", "BBBB2222", "CCCC3333"])
        XCTAssertEqual(try sent(md, after: week - 1).relays.map(\.keeps), [true, true, true])
        XCTAssertEqual(try sent(md, after: week).relays.map(\.keeps), [false, false, false])
        let sky = try sent(md, after: week + 1)
        XCTAssertEqual(sky, PathSky(direction: .sent, relays: relays(["AAAA1111", "BBBB2222", "CCCC3333"], keep: false),
                                    others: 0, arrived: false, notes: []))
        check(sky, "Your iPhone left the message for Alice at relays AAAA1111, BBBB2222, and CCCC3333. No receipt from Alice is recorded.",
              "Ton iPhone a laissé le message pour Alice aux relais AAAA1111, BBBB2222 et CCCC3333. Aucun accusé de réception de Alice n’est enregistré.")
    }

    /// The core rounds a packet's expiry down to ten minutes: sealed at
    /// 9 min 59, it is erased up to that much before a whole lifetime.
    func testTheLifetimeEndsOnTheRoundedExpiry() throws {
        let md = onNetwork(["AAAA1111"], sealed: t0 + 599)
        XCTAssertEqual(try sent(md, after: week - 1).relays.map(\.keeps), [true])
        XCTAssertEqual(try sent(md, after: week).relays.map(\.keeps), [false])
    }

    /// The clock went back: how old the message is cannot be told. The start
    /// of the current minute, which a minute clock gives, is not that.
    func testAClockThatWentBackKeepsNothing() throws {
        XCTAssertEqual(try sent(onNetwork(["AAAA1111"]), after: -30).relays.map(\.keeps), [true])
        XCTAssertEqual(try sent(onNetwork(["AAAA1111"]), after: -3_600).relays.map(\.keeps), [false])
        // The deposit is later than now, though the sealing is not.
        let late = MessageDelivery(messageId: 7, delivery: delivery(.onNetwork, deposited: t0 + 9_000, left: 1),
                                   devices: [], relays: [RelayHop(node: "AAAA1111", at: t0 + 9_000, size: 0)],
                                   ownCopies: OwnCopies(total: 0, left: 0, waiting: 0))
        XCTAssertEqual(try sent(late, after: 60).relays.map(\.keeps), [false])
    }

    func testDepositedOnARelayNotRecorded() throws {
        let sky = try sent(onNetwork([]))
        XCTAssertEqual(sky, PathSky(direction: .sent, relays: [], others: 0, arrived: false, notes: [.relayNotRecorded]))
        XCTAssertEqual(notes(sky, en), ["Relay not recorded"])
        XCTAssertEqual(notes(sky, fr), ["Relais non enregistré"])
        check(sky, "The message for Alice left your iPhone.", "Le message pour Alice a quitté ton iPhone.")
        // An empty identifier names no relay.
        XCTAssertEqual(try sent(onNetwork(["", " "])), sky)
    }

    func testReceivedOnOneOfTwoDevices() throws {
        let d = delivery(.received, deposited: t0 + 10, received: t0 + 50, devices: 2, devicesReceived: 1, left: 2)
        let sky = try sent(sheet(d, ["AAAA1111", "BBBB2222"]))
        XCTAssertEqual(sky, PathSky(direction: .sent, relays: relays(["AAAA1111", "BBBB2222"], keep: false),
                                    others: 0, arrived: true, notes: [.pickupUnknown]))
        XCTAssertEqual(notes(sky, en), ["Your iPhone does not know which relay it was picked up from."])
        XCTAssertEqual(notes(sky, fr), ["Ton iPhone ne sait pas auprès de quel relais il a été récupéré."])
        check(sky, "Your iPhone left the message for Alice at relays AAAA1111 and BBBB2222. It reached a device of Alice.",
              "Ton iPhone a laissé le message pour Alice aux relais AAAA1111 et BBBB2222. Il est arrivé sur un appareil de Alice.")
    }

    /// A receipt can come before the deposit was traced.
    func testReceivedWithNoRelayRecorded() throws {
        let sky = try sent(sheet(delivery(.received, received: t0 + 50, devicesReceived: 1, left: 1)))
        XCTAssertEqual(sky, PathSky(direction: .sent, relays: [], others: 0, arrived: true,
                                    notes: [.relayNotRecorded, .pickupUnknown]))
        check(sky, "The message reached a device of Alice.", "Le message est arrivé sur un appareil de Alice.")
    }

    func testRescuedWithoutAReceipt() throws {
        let d = delivery(.rescued, deposited: t0 + 10, left: 1)
        let sky = try sent(sheet(d, ["AAAA1111"], rescueSentAt: t0 + 40, rescueState: .onNetwork))
        XCTAssertEqual(sky, PathSky(direction: .sent, relays: relays(["AAAA1111"], keep: false), others: 0,
                                    arrived: false, notes: []))
        check(sky, "Your iPhone left the message for Alice at relay AAAA1111. No receipt from Alice is recorded.",
              "Ton iPhone a laissé le message pour Alice au relais AAAA1111. Aucun accusé de réception de Alice n’est enregistré.")
    }

    /// Only the rescue copy left: its relay is not recorded. While it waits
    /// here, nothing left.
    func testRescuedWithoutAnyRelay() throws {
        let d = delivery(.rescued, expired: nil)
        let gone = try sent(sheet(d, rescueSentAt: t0 + 40, rescueState: .onNetwork))
        XCTAssertEqual(gone.notes, [.relayNotRecorded])
        check(gone, "The message for Alice left your iPhone.", "Le message pour Alice a quitté ton iPhone.")
        let waiting = try sent(sheet(d, rescueSentAt: t0 + 40, rescueState: .pending))
        XCTAssertEqual(waiting.notes, [])
        check(waiting, noRelay.en, noRelay.fr)
    }

    /// A rescue copy fails when no answer came to one a relay took, and when
    /// it expired before any relay took it: the state does not say which, so
    /// neither does the sky.
    func testAFailedRescueCopyProvesNothing() throws {
        let d = delivery(.notDelivered, expired: t0 + 604_800)
        let sky = try sent(sheet(d, rescueSentAt: t0 + 40, rescueState: .notDelivered), after: 2 * week)
        XCTAssertEqual(sky, PathSky(direction: .sent, relays: [], others: 0, arrived: false, notes: []))
        check(sky, noRelay.en, noRelay.fr)
    }

    // MARK: Sent again

    /// The relay named before Retry goes with the delivery that failed.
    func testARetriedMessage() throws {
        let failed = delivery(.notDelivered, deposited: t0 + 10, expired: t0 + 604_800, left: 1)
        XCTAssertEqual(try sent(sheet(failed, ["AAAA1111"]), after: week + 60).relays, relays(["AAAA1111"], keep: false))
        let again = try sent(sheet(delivery(.pending, sealed: t0 + 700_000, pending: 1)), after: 700_010)
        XCTAssertEqual(again, PathSky(direction: .sent, relays: [], others: 0, arrived: false, notes: []))
        check(again, noRelay.en, noRelay.fr)
    }

    private func device(_ name: String, _ state: DeliveryState, sealed: UInt64, node: String) -> DeviceDelivery {
        DeviceDelivery(device: name, name: name, state: state, sealedAt: sealed, depositedAt: sealed + 10, node: node,
                       receivedAt: nil, expiredAt: state == .notDelivered ? sealed + 604_800 : nil)
    }

    /// A device that left the contact's card keeps its failed delivery when
    /// the message goes again: the age of what was sent since is not its age,
    /// and its relay has nothing any more.
    func testAFailedDeviceDoesNotAgeTheNextSending() throws {
        let again = t0 + 700_000
        let d = delivery(.onNetwork, sealed: t0, deposited: t0 + 10, devices: 2, left: 2)
        let devices = [device("Old", .notDelivered, sealed: t0, node: "AAAA1111"),
                       device("New", .onNetwork, sealed: again, node: "BBBB2222")]
        let hops = [RelayHop(node: "AAAA1111", at: t0 + 10, size: 0), RelayHop(node: "BBBB2222", at: again + 10, size: 0),
                    RelayHop(node: "CCCC3333", at: again + 11, size: 0)]
        let md = sheet(d, devices: devices, hops: hops)
        let sky = try sent(md, after: 700_060)
        XCTAssertEqual(sky.relays.map(\.keeps), [true, true, false])
        check(sky, "Your iPhone left the message for Alice at relays BBBB2222, CCCC3333, and AAAA1111. It can wait at relays BBBB2222 and CCCC3333 until it is picked up or expires.",
              "Ton iPhone a laissé le message pour Alice aux relais BBBB2222, CCCC3333 et AAAA1111. Il peut attendre aux relais BBBB2222 et CCCC3333 jusqu’à ce qu’il soit récupéré ou expire.")
        check(try sent(sheet(d, devices: devices, hops: Array(hops.prefix(2))), after: 700_060),
              "Your iPhone left the message for Alice at relays BBBB2222 and AAAA1111. It can wait at relay BBBB2222 until it is picked up or expires.",
              "Ton iPhone a laissé le message pour Alice aux relais BBBB2222 et AAAA1111. Il peut attendre au relais BBBB2222 jusqu’à ce qu’il soit récupéré ou expire.")
        XCTAssertEqual(try sent(md, after: 700_000 + week).relays.map(\.keeps), [false, false, false])
        // The same relay took both: only its first deposit is dated.
        let same = [device("Old", .notDelivered, sealed: t0, node: "AAAA1111"),
                    device("New", .onNetwork, sealed: again, node: "AAAA1111")]
        XCTAssertEqual(try sent(sheet(d, devices: same, hops: [hops[0]]), after: 700_060).relays.map(\.keeps), [true])
        // Two on the network: each until its own expiry.
        let both = [device("A", .onNetwork, sealed: t0, node: "AAAA1111"), device("B", .onNetwork, sealed: t0 + 1200, node: "BBBB2222")]
        let two = sheet(d, ["AAAA1111", "BBBB2222"], devices: both)
        XCTAssertEqual(try sent(two, after: week - 1).relays.map(\.keeps), [true, true])
        XCTAssertEqual(try sent(two, after: week).relays, [.init(node: "BBBB2222", keeps: true), .init(node: "AAAA1111", keeps: false)])
        XCTAssertEqual(try sent(two, after: week + 1200).relays.map(\.keeps), [false, false])
    }

    /// Two devices whose packets were lost: no verdict ever comes, and both
    /// stay on the network. Only the one still in the contact's card is sent
    /// to again: the other, long expired, does not age it.
    func testALostDeviceDoesNotAgeTheNextSending() throws {
        let again = t0 + 1_400_000
        let d = delivery(.onNetwork, sealed: t0, deposited: t0 + 10, devices: 2, left: 2)
        let devices = [device("Old", .onNetwork, sealed: t0, node: "AAAA1111"),
                       device("New", .onNetwork, sealed: again, node: "BBBB2222")]
        let hops = [RelayHop(node: "AAAA1111", at: t0 + 10, size: 0), RelayHop(node: "BBBB2222", at: again + 10, size: 0)]
        let md = sheet(d, devices: devices, hops: hops)
        XCTAssertEqual(try sent(md, after: 1_400_060).relays,
                       [.init(node: "BBBB2222", keeps: true), .init(node: "AAAA1111", keeps: false)])
        XCTAssertEqual(try sent(md, after: 1_400_000 + week).relays, relays(["AAAA1111", "BBBB2222"], keep: false))
    }

    /// Two sendings whose lives overlap: A is sealed first, B after it, and
    /// only then does a relay take A. A's packet expires: that relay has
    /// nothing any more, though its deposit is later than B's sealing. Only
    /// the relay that B's own delivery names keeps it.
    func testALateDepositOfAnExpiredSendingIsNotTheNextOnes() throws {
        let (sealedB, depositedA) = (t0 + 86_400, t0 + 172_800)
        let d = delivery(.onNetwork, sealed: t0, deposited: sealedB + 10, devices: 2, left: 2)
        let hops = [RelayHop(node: "BBBB2222", at: sealedB + 10, size: 0), RelayHop(node: "XXXX9999", at: depositedA, size: 0)]
        for state in [DeliveryState.onNetwork, .notDelivered] {
            var a = device("A", state, sealed: t0, node: "XXXX9999")
            a.depositedAt = depositedA
            let md = sheet(d, devices: [a, device("B", .onNetwork, sealed: sealedB, node: "BBBB2222")], hops: hops)
            XCTAssertEqual(try sent(md, after: week + 60).relays,
                           [.init(node: "BBBB2222", keeps: true), .init(node: "XXXX9999", keeps: false)], "\(state)")
        }
    }

    /// Three relays of a failed sending do not take the places of those that
    /// still have the message; in each group, the order of the steps.
    func testTheRelaysThatKeepItAreDrawnFirst() throws {
        let again = t0 + 1_400_000
        let d = delivery(.onNetwork, sealed: t0, deposited: t0 + 10, devices: 2, left: 2)
        let devices = [device("Old", .notDelivered, sealed: t0, node: "DDDD4444"),
                       device("New", .onNetwork, sealed: again, node: "CCCC3333")]
        let old = ["DDDD4444", "EEEE5555", "FFFF6666"].enumerated().map { RelayHop(node: $1, at: t0 + 10 + UInt64($0), size: 0) }
        let new = ["CCCC3333", "BBBB2222", "AAAA1111"].enumerated().map { RelayHop(node: $1, at: again + 10 + UInt64($0), size: 0) }
        let two = try sent(sheet(d, devices: devices, hops: old + new.prefix(2)), after: 1_400_060)
        XCTAssertEqual(two.relays, relays(["CCCC3333", "BBBB2222"], keep: true) + relays(["DDDD4444"], keep: false))
        XCTAssertEqual(two.notes, [.others(2)])
        // All those drawn keep it, those only counted do not: "there" would be false.
        let three = try sent(sheet(d, devices: devices, hops: old + new), after: 1_400_060)
        XCTAssertEqual(three.relays, relays(["CCCC3333", "BBBB2222", "AAAA1111"], keep: true))
        check(three, "Your iPhone left the message for Alice at relays CCCC3333, BBBB2222, AAAA1111, and 3 others. It can wait at relays CCCC3333, BBBB2222, and AAAA1111 until it is picked up or expires.",
              "Ton iPhone a laissé le message pour Alice aux relais CCCC3333, BBBB2222, AAAA1111 et 3 autres. Il peut attendre aux relais CCCC3333, BBBB2222 et AAAA1111 jusqu’à ce qu’il soit récupéré ou expire.")
    }

    /// The receipt of a rescue copy counts no device: the state alone says it.
    func testRescuedWithAReceipt() throws {
        let d = delivery(.received, deposited: t0 + 10, left: 1)
        let sky = try sent(sheet(d, ["AAAA1111"], rescueSentAt: t0 + 40, rescueState: .received))
        XCTAssertEqual(sky, PathSky(direction: .sent, relays: relays(["AAAA1111"], keep: false), others: 0,
                                    arrived: true, notes: [.pickupUnknown]))
        check(sky, "Your iPhone left the message for Alice at relay AAAA1111. It reached a device of Alice.",
              "Ton iPhone a laissé le message pour Alice au relais AAAA1111. Il est arrivé sur un appareil de Alice.")
    }

    func testNotDeliveredAfterADeposit() throws {
        let d = delivery(.notDelivered, deposited: t0 + 10, expired: t0 + 604_800)
        // Even within the lifetime, as when the clock was set back.
        let sky = try sent(sheet(d, ["AAAA1111"]))
        XCTAssertEqual(sky, PathSky(direction: .sent, relays: relays(["AAAA1111"], keep: false), others: 0,
                                    arrived: false, notes: []))
        check(sky, "Your iPhone left the message for Alice at relay AAAA1111. No receipt from Alice is recorded.",
              "Ton iPhone a laissé le message pour Alice au relais AAAA1111. Aucun accusé de réception de Alice n’est enregistré.")
    }

    func testNotDeliveredNeverDeposited() throws {
        let sky = try sent(sheet(delivery(.notDelivered, expired: t0 + 604_800)), after: week + 60)
        XCTAssertEqual(sky, PathSky(direction: .sent, relays: [], others: 0, arrived: false, notes: []))
        check(sky, noRelay.en,
              noRelay.fr)
    }

    // MARK: Relays

    func testFiveDepositsOnFourNodes() throws {
        let sky = try sent(onNetwork(["DDDD4444", "AAAA1111", "DDDD4444", "CCCC3333", "BBBB2222"]))
        XCTAssertEqual(sky.relays, relays(["DDDD4444", "AAAA1111", "CCCC3333"], keep: true))
        XCTAssertEqual(sky.others, 1)
        XCTAssertEqual(sky.notes, [.others(1)])
        XCTAssertEqual(notes(sky, en), ["1 other relay is in the list below."])
        XCTAssertEqual(notes(sky, fr), ["1 autre relais est dans la liste ci-dessous."])
        check(sky, "Your iPhone left the message for Alice at relays DDDD4444, AAAA1111, CCCC3333, and 1 other. It can wait at relays DDDD4444, AAAA1111, and CCCC3333 until it is picked up or expires.",
              "Ton iPhone a laissé le message pour Alice aux relais DDDD4444, AAAA1111, CCCC3333 et 1 autre. Il peut attendre aux relais DDDD4444, AAAA1111 et CCCC3333 jusqu’à ce qu’il soit récupéré ou expire.")
        let two = PathSky.Note.others(2)
        XCTAssertEqual(two.text(contact: "Alice", locale: en), "2 other relays are in the list below.")
        XCTAssertEqual(two.text(contact: "Alice", locale: fr), "2 autres relais sont dans la liste ci-dessous.")
    }

    /// Two long identifiers that start alike stay two relays, whole.
    func testLongIdentifiersAreNotMerged() throws {
        let long = String(repeating: "A", count: 200)
        XCTAssertEqual(try sent(onNetwork([long + "1", long + "2"])).relays.map(\.node), [long + "1", long + "2"])
    }

    // MARK: Received

    func testReceivedByMeFromTwoRelays() throws {
        let steps = [step("fetched", "AAAA1111"), step("fetched", "BBBB2222"), step("fetched", "AAAA1111"), step("opened")]
        let sky = try XCTUnwrap(PathSky.received(steps))
        XCTAssertEqual(sky, PathSky(direction: .received, relays: relays(["AAAA1111", "BBBB2222"], keep: false),
                                    others: 0, arrived: true, notes: [.senderRelaysUnknown]))
        XCTAssertEqual(notes(sky, en), ["Your iPhone does not know which relays Alice used."])
        XCTAssertEqual(notes(sky, fr), ["Ton iPhone ne sait pas quels relais Alice a utilisés."])
        check(sky, "Your iPhone picked up the message from Alice at relays AAAA1111 and BBBB2222.",
              "Ton iPhone a récupéré le message de Alice auprès des relais AAAA1111 et BBBB2222.")
        check(try XCTUnwrap(PathSky.received([step("fetched", "AAAA1111")])),
              "Your iPhone picked up the message from Alice at relay AAAA1111.",
              "Ton iPhone a récupéré le message de Alice auprès du relais AAAA1111.")
    }

    /// Opened, but the fetch was not written: no relay is made up.
    func testReceivedWithNoRelayRecordedByMe() throws {
        let sky = try XCTUnwrap(PathSky.received([step("opened")]))
        XCTAssertEqual(sky, PathSky(direction: .received, relays: [], others: 0, arrived: true,
                                    notes: [.relayNotRecorded, .senderRelaysUnknown]))
        XCTAssertEqual(PathSky.received([step("fetched"), step("opened")]), sky)
        check(sky, "Your iPhone received the message from Alice.", "Ton iPhone a reçu le message de Alice.")
    }

    func testAnEmptyRouteHasNoSky() {
        XCTAssertNil(PathSky.received([]))
        // Steps this version does not know, or of another way, prove nothing.
        XCTAssertNil(PathSky.received([step("carried", "AAAA1111"), step("sealed"), step("fetched", "BBBB2222", own: true)]))
        XCTAssertNil(PathSky.sent(sheet(delivery(.pending, devices: 0)), now: date(60), lifetime: week))
    }

    func testAnUnknownStepAddsNoRelay() throws {
        let sky = try XCTUnwrap(PathSky.received([step("carried", "CCCC3333"), step("fetched", "AAAA1111"), step("opened")]))
        XCTAssertEqual(sky.relays.map(\.node), ["AAAA1111"])
    }

    // MARK: Names

    func testAContactWithoutAName() throws {
        let sky = try XCTUnwrap(PathSky.received([step("fetched", "AAAA1111")]))
        XCTAssertEqual(sky.description(contact: " ", locale: en),
                       "Your iPhone picked up the message from your contact at relay AAAA1111.")
        XCTAssertEqual(sky.description(contact: "", locale: fr),
                       "Ton iPhone a récupéré le message de ton contact auprès du relais AAAA1111.")
        XCTAssertEqual(PathSky.Note.senderRelaysUnknown.text(contact: "", locale: en),
                       "Your iPhone does not know which relays your contact used.")
        XCTAssertEqual(PathSky.Note.senderRelaysUnknown.text(contact: "", locale: fr),
                       "Ton iPhone ne sait pas quels relais ton contact a utilisés.")
        // A name is never read as a format.
        XCTAssertEqual(PathSky.Note.senderRelaysUnknown.text(contact: "%@ 100%", locale: en),
                       "Your iPhone does not know which relays %@ 100% used.")
    }

    // MARK: The sheet

    private func model(_ d: FakeDevice, outgoing: Bool = true, attachments: [AttachmentInfo] = []) -> MessageSheetModel {
        d.messageList = ["a": [Message(id: 7, outgoing: outgoing, body: "Hi", at: t0,
                                       delivery: outgoing ? .state(.pending) : nil, attachments: attachments)]]
        return MessageSheetModel(core: CoreService(device: d, runner: DirectRunner()), messageId: 7,
                                 contact: "a", contactName: "Alice")
    }

    func testTheSheetFollowsItsMessage() async {
        let d = FakeDevice()
        let m = model(d)
        XCTAssertNil(m.pathSky(now: date(60)), "loading")
        d.messageDeliveries[7] = onNetwork(["AAAA1111"])
        await m.load()
        XCTAssertEqual(m.pathSky(now: date(60))?.relays, relays(["AAAA1111"], keep: true))
        // Left open past the core's own lifetime, with no other read.
        XCTAssertEqual(m.pathSky(now: date(MessageSheetModel.lifetime + 1))?.relays, relays(["AAAA1111"], keep: false))
        d.messageDeliveries[7] = sheet(delivery(.received, deposited: t0 + 10, received: t0 + 50, devicesReceived: 1, left: 1),
                                       ["AAAA1111"])
        d.deliveryUpdates[7] = DeliveryUpdate(messageId: 7, delivery: .state(.received), removed: false)
        await m.handle(.delivery(contact: "a", ids: [7]))
        XCTAssertEqual(m.pathSky(now: date(60))?.arrived, true)
    }

    func testAReceivedMessageKeepsItsRawSteps() async {
        let d = FakeDevice()
        let m = model(d, outgoing: false)
        await m.load()
        XCTAssertEqual(m.content, .received)
        XCTAssertNil(m.pathSky(now: date(60)), "not recorded")
        d.routes[7] = [step("fetched", "AAAA1111"), step("opened")]
        await m.load()
        XCTAssertEqual(m.pathSky(now: date(60))?.relays, relays(["AAAA1111"], keep: false))
        XCTAssertEqual(m.pathSky(now: date(60))?.direction, .received)
    }

    /// A read of the steps that fails says nothing of them: those read before stay.
    func testAFailedReadKeepsTheSteps() async {
        let d = FakeDevice()
        let m = model(d, outgoing: false)
        d.routes[7] = [step("fetched", "AAAA1111"), step("opened")]
        await m.load()
        let before = (m.pathSky(now: date(60)), m.path?.rows)
        XCTAssertNotNil(before.0)
        d.routeError = BarkingError.Storage(detail: "x")
        await m.load()
        XCTAssertEqual(m.content, .received)
        XCTAssertEqual(m.pathSky(now: date(60)), before.0)
        XCTAssertEqual(m.path?.rows, before.1)
        XCTAssertEqual(m.path?.notRecorded, false)
        // A read that succeeds and finds none is believed.
        d.routeError = nil
        d.routes[7] = []
        await m.load()
        XCTAssertNil(m.pathSky(now: date(60)))
    }

    func testNoSkyWhileAnAlbumUploads() async {
        let album = [AttachmentInfo(index: 0, kind: .photo, rawKind: 1, phase: .uploading, size: 2_411_725,
                                    doneBytes: 1_000, mime: "image/jpeg", width: 400, height: 300, durationMs: nil,
                                    waveform: nil, fileName: nil, blurhash: nil, path: "/p/a.jpg", holders: 0,
                                    expiresAt: 0, erasedAt: nil, originalBytes: nil, stripped: 0, auto: false,
                                    asksLeft: 3)]
        let m = model(FakeDevice(), attachments: album)
        await m.load()
        XCTAssertEqual(m.content, .sending)
        XCTAssertNil(m.pathSky(now: date(60)))
    }

    /// A read that fails hides the sky, even one shown before.
    func testNoSkyWhenTheDetailsCannotBeRead() async {
        let d = FakeDevice()
        let m = model(d)
        d.messageDeliveries[7] = onNetwork(["AAAA1111"])
        await m.load()
        XCTAssertNotNil(m.pathSky(now: date(60)))
        d.deliveryError = BarkingError.Storage(detail: "x")
        await m.load()
        XCTAssertEqual(m.content, .unavailable)
        XCTAssertNil(m.pathSky(now: date(60)))
    }

    func testNoSkyWithoutADeliveryHere() async {
        let elsewhere = model(FakeDevice())
        await elsewhere.load()
        XCTAssertEqual(elsewhere.content, .sentElsewhere)
        XCTAssertNil(elsewhere.pathSky(now: date(60)))
    }
}
