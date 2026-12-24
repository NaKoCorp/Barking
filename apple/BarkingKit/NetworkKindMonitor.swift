import Foundation
import Network

/// What the network kind is read from: an `NWPath` (tests give their own).
public protocol NetworkPathTraits {
    /// `.satisfied`: the phone is online.
    var status: NWPath.Status { get }
    /// Low Data Mode.
    var isConstrained: Bool { get }
    /// A metered path: cellular, or Wi-Fi to a Personal Hotspot.
    var isExpensive: Bool { get }
    func usesInterfaceType(_ type: NWInterface.InterfaceType) -> Bool
}

extension NWPath: NetworkPathTraits {}

/// Gives a device the network the phone uses (`Device.setNetwork`), and
/// says when it changes (plan, "network kind"). The app's only: the
/// extension runs no transfer.
public protocol NetworkWatching: AnyObject, Sendable {
    /// Gives `device` the network now, and again on each change, after
    /// which `changed` runs, true when the phone is back online. Returns
    /// once the first is given.
    func start(device: any DeviceHandle, changed: @escaping @Sendable (_ backOnline: Bool) -> Void) async
    func cancel()
    /// The phone says it has no network. False until it said anything.
    var isOffline: Bool { get }
}

/// The app's `NetworkWatching`, over `NWPathMonitor`. Until the first
/// online path the device stays on `Constrained` (the core's default):
/// nothing but voice messages download by themselves, nothing uploads again.
public final class NetworkKindMonitor: NetworkWatching, @unchecked Sendable {
    /// Starts an `NWPathMonitor`; tests feed `receive` themselves.
    private let live: Bool
    /// The longest `start` waits for the first path (the monitor gives it
    /// at once): past it the first sync goes on, on `Constrained`.
    private let firstPathTimeout: DispatchTimeInterval

    private let lock = NSLock()
    private var monitor: NWPathMonitor?
    private var device: (any DeviceHandle)?
    private var changed: (@Sendable (Bool) -> Void)?
    /// The kind last given to the device (only an online path gives one).
    private var given: NetworkKind?
    /// Whether the last path was online; nil before the first.
    private var online: Bool?
    /// The last path was `.unsatisfied` (not merely waiting to connect).
    private var unsatisfied = false
    private var firstGiven: CheckedContinuation<Void, Never>?
    /// `start` returned: what follows is a change.
    private var started = false
    /// `cancel` ran: nothing starts nor reaches the device any more.
    private var cancelled = false

    public convenience init() { self.init(live: true, firstPathTimeout: .seconds(1)) }

    init(live: Bool, firstPathTimeout: DispatchTimeInterval) {
        self.live = live
        self.firstPathTimeout = firstPathTimeout
    }

    /// Low Data Mode is `Constrained` whatever the interface; an expensive
    /// path (Wi-Fi to a Personal Hotspot spends a data plan) is `Cellular`;
    /// Wi-Fi and wired Ethernet are `Wifi`; anything else is `Cellular`.
    public static func kind(of path: some NetworkPathTraits) -> NetworkKind {
        if path.isConstrained { return .constrained }
        if path.isExpensive { return .cellular }
        if path.usesInterfaceType(.wifi) || path.usesInterfaceType(.wiredEthernet) { return .wifi }
        return .cellular
    }

    public func start(device: any DeviceHandle, changed: @escaping @Sendable (Bool) -> Void) async {
        let attached = lock.withLock {
            guard !cancelled else { return false }
            self.device = device
            self.changed = changed
            return true
        }
        guard attached else { return }
        let queue = DispatchQueue(label: "barking.network-kind")
        await withCheckedContinuation { (first: CheckedContinuation<Void, Never>) in
            let (go, monitor): (Bool, NWPathMonitor?) = lock.withLock {
                guard !cancelled else { return (false, nil) }
                firstGiven = first
                guard live else { return (true, nil) }
                let monitor = NWPathMonitor()
                monitor.pathUpdateHandler = { [weak self] path in self?.receive(path) }
                self.monitor = monitor
                return (true, monitor)
            }
            // Cancelled before it began: no monitor, `start` returns at once.
            guard go else { first.resume(); return }
            monitor?.start(queue: queue)
            queue.asyncAfter(deadline: .now() + firstPathTimeout) { [weak self] in self?.releaseStart() }
        }
    }

    public func cancel() {
        let monitor = lock.withLock {
            defer { cancelled = true; self.monitor = nil; device = nil; changed = nil }
            return self.monitor
        }
        monitor?.cancel()
        releaseStart()
    }

    /// A path. An online one gives the device its kind when it is new;
    /// while offline the device keeps the last. Once `start` returned, a
    /// new kind, or coming back online (even on the same kind), runs
    /// `changed`: a transfer run on the network now there.
    func receive(_ path: some NetworkPathTraits) {
        let kind = Self.kind(of: path)
        let isOnline = path.status == .satisfied
        let (device, give, change, back): ((any DeviceHandle)?, NetworkKind?, (@Sendable (Bool) -> Void)?, Bool) = lock.withLock {
            guard !cancelled, self.device != nil else { return (nil, nil, nil, false) }
            let cameOnline = isOnline && online == false
            online = isOnline
            unsatisfied = path.status == .unsatisfied
            var give: NetworkKind?
            if isOnline, kind != given {
                given = kind
                give = kind
            }
            let change = started && (give != nil || cameOnline) ? changed : nil
            return (self.device, give, change, cameOnline)
        }
        if let give { device?.setNetwork(kind: give) }
        if let change { change(back) } else { releaseStart() }
    }

    public var isOffline: Bool { lock.withLock { unsatisfied } }

    /// `start` waits for the first path.
    var awaitingFirstPath: Bool { lock.withLock { firstGiven != nil } }

    /// `start` returns, once.
    private func releaseStart() {
        let first = lock.withLock {
            defer { firstGiven = nil }
            if firstGiven != nil, !cancelled { started = true }
            return firstGiven
        }
        first?.resume()
    }
}
