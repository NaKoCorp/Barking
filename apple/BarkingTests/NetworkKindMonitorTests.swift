import Network
import XCTest
@testable import BarkingKit

final class NetworkKindMonitorTests: XCTestCase {
    struct Path: NetworkPathTraits {
        var isConstrained = false
        var interfaces: [NWInterface.InterfaceType]
        func usesInterfaceType(_ type: NWInterface.InterfaceType) -> Bool { interfaces.contains(type) }
    }

    /// Low Data Mode wins over the interface; Wi-Fi and wired count as
    /// Wi-Fi; anything else is cellular.
    func testPathMapping() {
        XCTAssertEqual(NetworkKindMonitor.kind(of: Path(isConstrained: true, interfaces: [.wifi])), .constrained)
        XCTAssertEqual(NetworkKindMonitor.kind(of: Path(isConstrained: true, interfaces: [.cellular])), .constrained)
        XCTAssertEqual(NetworkKindMonitor.kind(of: Path(interfaces: [.cellular])), .cellular)
        XCTAssertEqual(NetworkKindMonitor.kind(of: Path(interfaces: [.wifi])), .wifi)
        XCTAssertEqual(NetworkKindMonitor.kind(of: Path(interfaces: [.wiredEthernet])), .wifi)
        XCTAssertEqual(NetworkKindMonitor.kind(of: Path(interfaces: [.other])), .cellular)
    }

    /// The device gets the first kind and each change; only a change runs
    /// `changed` (the first precedes the first sync, which runs transfers).
    func testGivesTheDeviceEachChange() {
        let d = FakeDevice()
        let monitor = NetworkKindMonitor()
        let changes = Counter()
        monitor.attach(device: d, changed: { changes.add() })
        monitor.receive(.wifi)
        monitor.receive(.wifi)
        monitor.receive(.cellular)
        monitor.receive(.constrained)
        XCTAssertEqual(d.networkCalls, [.wifi, .cellular, .constrained])
        XCTAssertEqual(changes.value, 2)
    }

    /// `start` returns once the device has the network (the live monitor
    /// delivers its first path at once).
    func testStartGivesTheNetworkBeforeReturning() async {
        let d = FakeDevice()
        let monitor = NetworkKindMonitor()
        await monitor.start(device: d, changed: {})
        monitor.cancel()
        XCTAssertEqual(d.networkCalls.count, 1)
    }
}

final class Counter: @unchecked Sendable {
    private let lock = NSLock()
    private var n = 0
    var value: Int { lock.withLock { n } }
    func add() { lock.withLock { n += 1 } }
}
