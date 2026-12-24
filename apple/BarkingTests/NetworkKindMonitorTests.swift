import Network
import XCTest
@testable import BarkingKit

final class NetworkKindMonitorTests: XCTestCase {
    struct Path: NetworkPathTraits {
        var status: NWPath.Status = .satisfied
        var isConstrained = false
        var isExpensive = false
        var interfaces: [NWInterface.InterfaceType]
        func usesInterfaceType(_ type: NWInterface.InterfaceType) -> Bool { interfaces.contains(type) }
    }
    let wifi = Path(interfaces: [.wifi])
    let cellular = Path(interfaces: [.cellular])
    let offline = Path(status: .unsatisfied, interfaces: [])

    /// Low Data Mode wins over the interface; Wi-Fi and wired count as
    /// Wi-Fi; anything else is cellular.
    func testPathMapping() {
        XCTAssertEqual(NetworkKindMonitor.kind(of: Path(isConstrained: true, interfaces: [.wifi])), .constrained)
        XCTAssertEqual(NetworkKindMonitor.kind(of: Path(isConstrained: true, interfaces: [.cellular])), .constrained)
        XCTAssertEqual(NetworkKindMonitor.kind(of: cellular), .cellular)
        XCTAssertEqual(NetworkKindMonitor.kind(of: wifi), .wifi)
        XCTAssertEqual(NetworkKindMonitor.kind(of: Path(interfaces: [.wiredEthernet])), .wifi)
        XCTAssertEqual(NetworkKindMonitor.kind(of: Path(interfaces: [.other])), .cellular)
    }

    /// Wi-Fi to a Personal Hotspot is expensive: it spends a data plan, so
    /// it is cellular; Low Data Mode still wins.
    func testExpensiveWifiIsCellular() {
        XCTAssertEqual(NetworkKindMonitor.kind(of: Path(isExpensive: true, interfaces: [.wifi])), .cellular)
        XCTAssertEqual(NetworkKindMonitor.kind(of: Path(isExpensive: true, interfaces: [.wiredEthernet])), .cellular)
        XCTAssertEqual(
            NetworkKindMonitor.kind(of: Path(isConstrained: true, isExpensive: true, interfaces: [.wifi])),
            .constrained)
    }

    /// A monitor fed by hand, started on `d`; `changes` counts `changed`.
    /// `returns` those that say the phone is back online.
    private func started(_ d: FakeDevice, _ changes: Counter, first: Path?, returns: Counter? = nil,
                         timeout: DispatchTimeInterval = .seconds(5)) async -> NetworkKindMonitor {
        let monitor = NetworkKindMonitor(live: false, firstPathTimeout: timeout)
        let start = Task { await monitor.start(device: d, changed: { changes.add(); if $0 { returns?.add() } }) }
        if let first {
            for _ in 0..<500 where !monitor.awaitingFirstPath { try? await Task.sleep(for: .milliseconds(2)) }
            monitor.receive(first)
        }
        await start.value
        return monitor
    }

    /// `start` returns once the device has the first network; that first
    /// one runs no `changed` (the first sync follows, then its transfers).
    func testStartGivesTheNetworkBeforeReturning() async {
        let d = FakeDevice()
        let changes = Counter()
        _ = await started(d, changes, first: wifi)
        XCTAssertEqual(d.networkCalls, [.wifi])
        XCTAssertEqual(changes.value, 0)
    }

    /// After the first, the device gets each new kind, and each runs `changed`.
    func testGivesTheDeviceEachChange() async {
        let d = FakeDevice()
        let changes = Counter()
        let monitor = await started(d, changes, first: wifi)
        monitor.receive(wifi)
        monitor.receive(cellular)
        monitor.receive(Path(isConstrained: true, interfaces: [.cellular]))
        XCTAssertEqual(d.networkCalls, [.wifi, .cellular, .constrained])
        XCTAssertEqual(changes.value, 2)
    }

    /// Offline, the device keeps its last kind; back online on the same
    /// kind, exactly one restart.
    func testReconnectOnSameKindRestartsOnce() async {
        let d = FakeDevice()
        let changes = Counter()
        let monitor = await started(d, changes, first: cellular)
        monitor.receive(offline)
        monitor.receive(offline)
        monitor.receive(cellular)
        monitor.receive(cellular)
        XCTAssertEqual(d.networkCalls, [.cellular])
        XCTAssertEqual(changes.value, 1)
    }

    /// Back online is said as such, on the same kind or another; a new kind
    /// without a cut is not.
    func testSaysWhenThePhoneIsBackOnline() async {
        let changes = Counter(), returns = Counter()
        let monitor = await started(FakeDevice(), changes, first: offline, returns: returns)
        monitor.receive(wifi)
        XCTAssertEqual(returns.value, 1, "offline since the start")
        monitor.receive(cellular)
        XCTAssertEqual(changes.value, 2)
        XCTAssertEqual(returns.value, 1, "a new kind only")
        monitor.receive(offline)
        XCTAssertEqual(returns.value, 1)
        monitor.receive(cellular)
        monitor.receive(cellular)
        XCTAssertEqual(returns.value, 2)
        monitor.receive(offline)
        monitor.receive(wifi)
        XCTAssertEqual(returns.value, 3)
    }

    /// Offline only when the phone says so: not before the first path, nor
    /// while a connection waits to be opened.
    func testSaysWhenThePhoneIsOffline() async {
        let monitor = await started(FakeDevice(), Counter(), first: nil, timeout: .milliseconds(10))
        XCTAssertFalse(monitor.isOffline, "nothing known yet")
        monitor.receive(offline)
        XCTAssertTrue(monitor.isOffline)
        monitor.receive(Path(status: .requiresConnection, interfaces: [.cellular]))
        XCTAssertFalse(monitor.isOffline)
        monitor.receive(offline)
        monitor.receive(wifi)
        XCTAssertFalse(monitor.isOffline)
    }

    /// Offline at start: `start` returns, the device stays on its default;
    /// the first online path gives the kind and a run.
    func testOfflineAtStart() async {
        let d = FakeDevice()
        let changes = Counter()
        let monitor = await started(d, changes, first: offline)
        XCTAssertEqual(d.networkCalls, [])
        monitor.receive(wifi)
        XCTAssertEqual(d.networkCalls, [.wifi])
        XCTAssertEqual(changes.value, 1)
    }

    /// A first path later than the timeout: `start` already returned, so
    /// the path runs `changed` too.
    func testFirstPathAfterTimeout() async {
        let d = FakeDevice()
        let changes = Counter()
        let monitor = await started(d, changes, first: nil, timeout: .milliseconds(10))
        monitor.receive(wifi)
        XCTAssertEqual(d.networkCalls, [.wifi])
        XCTAssertEqual(changes.value, 1)
    }

    /// Cancelled before it starts: `start` returns at once and nothing
    /// reaches the device.
    func testCancelBeforeStart() async {
        let d = FakeDevice()
        let monitor = NetworkKindMonitor(live: false, firstPathTimeout: .seconds(5))
        monitor.cancel()
        await monitor.start(device: d, changed: { _ in })
        monitor.receive(wifi)
        XCTAssertEqual(d.networkCalls, [])
    }
}

final class Counter: @unchecked Sendable {
    private let lock = NSLock()
    private var n = 0
    var value: Int { lock.withLock { n } }
    func add() { lock.withLock { n += 1 } }
}
