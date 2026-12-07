import Foundation
import Network

/// What the network kind is read from: an `NWPath` (tests give their own).
public protocol NetworkPathTraits {
    /// Low Data Mode.
    var isConstrained: Bool { get }
    func usesInterfaceType(_ type: NWInterface.InterfaceType) -> Bool
}

extension NWPath: NetworkPathTraits {}

/// Gives a device the network the phone uses (`Device.setNetwork`), and
/// says when it changes (plan, "network kind"). The app's only: the
/// extension runs no transfer.
public protocol NetworkWatching: AnyObject, Sendable {
    /// Gives `device` the network now, and again on each change, after
    /// which `changed` runs. Returns once the first is given.
    func start(device: any DeviceHandle, changed: @escaping @Sendable () -> Void) async
    func cancel()
}

/// The app's `NetworkWatching`, over `NWPathMonitor`. Until the first path
/// the device stays on `Constrained` (the core's default): nothing but voice
/// messages download by themselves, nothing uploads again.
public final class NetworkKindMonitor: NetworkWatching, @unchecked Sendable {
    /// The longest `start` waits for the first path (the monitor gives it
    /// at once): past it the first sync goes on, on `Constrained`.
    static let firstPathTimeout: DispatchTimeInterval = .seconds(1)

    private let lock = NSLock()
    private var monitor: NWPathMonitor?
    private var device: (any DeviceHandle)?
    private var changed: (@Sendable () -> Void)?
    private var current: NetworkKind?
    private var firstGiven: CheckedContinuation<Void, Never>?

    public init() {}

    /// Low Data Mode is `Constrained` whatever the interface; Wi-Fi and
    /// wired Ethernet are `Wifi`; anything else is `Cellular`.
    public static func kind(of path: some NetworkPathTraits) -> NetworkKind {
        if path.isConstrained { return .constrained }
        if path.usesInterfaceType(.wifi) || path.usesInterfaceType(.wiredEthernet) { return .wifi }
        return .cellular
    }

    public func start(device: any DeviceHandle, changed: @escaping @Sendable () -> Void) async {
        attach(device: device, changed: changed)
        let monitor = NWPathMonitor()
        let queue = DispatchQueue(label: "barking.network-kind")
        monitor.pathUpdateHandler = { [weak self] path in self?.receive(Self.kind(of: path)) }
        await withCheckedContinuation { (first: CheckedContinuation<Void, Never>) in
            lock.withLock {
                self.monitor = monitor
                firstGiven = first
            }
            monitor.start(queue: queue)
            queue.asyncAfter(deadline: .now() + Self.firstPathTimeout) { [weak self] in self?.releaseStart() }
        }
    }

    public func cancel() {
        let monitor = lock.withLock {
            defer { self.monitor = nil; device = nil; changed = nil }
            return self.monitor
        }
        monitor?.cancel()
        releaseStart()
    }

    func attach(device: any DeviceHandle, changed: @escaping @Sendable () -> Void) {
        lock.withLock {
            self.device = device
            self.changed = changed
        }
    }

    /// A path: the device gets its kind when it is new; a change after the
    /// first runs `changed`.
    func receive(_ kind: NetworkKind) {
        let (device, changed, first): ((any DeviceHandle)?, (@Sendable () -> Void)?, Bool) = lock.withLock {
            guard kind != current else { return (nil, nil, false) }
            let first = current == nil
            current = kind
            return (device, changed, first)
        }
        guard let device else { return }
        device.setNetwork(kind: kind)
        if first { releaseStart() } else { changed?() }
    }

    /// `start` returns, once.
    private func releaseStart() {
        let first = lock.withLock {
            defer { firstGiven = nil }
            return firstGiven
        }
        first?.resume()
    }
}
