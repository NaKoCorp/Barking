import UserNotifications
import XCTest
@testable import Barking
@testable import BarkingKit

/// "Getting Barking ready" says notifications are ready only when a node
/// holds a subscription this iPhone still counts on.
@MainActor
final class WakeWatchTests: XCTestCase {
    private func wakeNode(_ name: String, held: UInt32, leaving: UInt32) -> WakeNode {
        WakeNode(node: name, mailboxes: held, messages: true, acks: false, expiresDay: 20_405, leaving: leaving)
    }

    private func state(_ nodes: [WakeNode]) async -> WakeWatch.State {
        let device = FakeDevice()
        device.wakeStatusValue = WakeStatus(configSet: true, nodes: nodes)
        let push = PushToken()
        push.info = ["BarkingRelayHost": "relay.local"]
        push.authorization = { .authorized }
        let watch = WakeWatch(core: CoreService(device: device, runner: DirectRunner()), push: push)
        await watch.read()
        return watch.state
    }

    func testReadyCountsTheNodesHoldingACurrentSubscription() async {
        let none = await state([])
        XCTAssertEqual(none, .pending)
        let some = await state([wakeNode("aaaaaaaa", held: 3, leaving: 0), wakeNode("bbbbbbbb", held: 2, leaving: 1)])
        XCTAssertEqual(some, .ready(nodes: 2))
    }

    /// Turned off and on again, or a new token: the old subscriptions their
    /// nodes have not dropped yet wake nothing to count on.
    func testSubscriptionsBeingWithdrawnAreNotReady() async {
        let old = await state([wakeNode("aaaaaaaa", held: 3, leaving: 3)])
        XCTAssertEqual(old, .pending)
        let mixed = await state([wakeNode("aaaaaaaa", held: 3, leaving: 3), wakeNode("bbbbbbbb", held: 1, leaving: 0)])
        XCTAssertEqual(mixed, .ready(nodes: 1))
    }
}
