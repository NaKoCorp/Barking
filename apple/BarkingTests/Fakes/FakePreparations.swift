import Foundation
import UIKit
import XCTest
@testable import Barking
@testable import BarkingKit

/// A stand-in for `PhotoPreparer` in `AttachmentSender`: each source is
/// held until released (all at once by default), counted while it runs,
/// and fails when its key is in `failing`. A file's key is its name, the
/// camera's is "camera".
final class FakePreparations: @unchecked Sendable {
    struct Failed: Error {}

    private let lock = NSLock()
    private var held: Bool
    private var released: Set<String> = []
    private var _running = 0
    private var _peak = 0
    private var _started: [String] = []
    private var _failing: Set<String> = []

    /// Writes each prepared file, for tests that check it is removed.
    let writes: Bool

    init(held: Bool = false, writes: Bool = false) {
        self.held = held
        self.writes = writes
    }

    /// Where the photo of source `key` is prepared.
    static func output(_ key: String) -> URL {
        FileManager.default.temporaryDirectory.appending(path: "prepared-\(key).jpg")
    }

    var running: Int { lock.withLock { _running } }
    var peak: Int { lock.withLock { _peak } }
    var started: [String] { lock.withLock { _started } }
    var failing: Set<String> {
        get { lock.withLock { _failing } }
        set { lock.withLock { _failing = newValue } }
    }

    func release(_ key: String) { lock.withLock { _ = released.insert(key) } }
    func releaseAll() { lock.withLock { held = false } }

    static func key(_ source: PreviewSource) -> String {
        switch source {
        case .file(let url), .movie(let url), .document(let url): url.lastPathComponent
        case .camera: "camera"
        }
    }

    /// The closure `AttachmentSender` takes.
    var prepare: @Sendable (PreviewSource) throws -> PreparedPhoto {
        { [self] source in try run(source) }
    }

    private func run(_ source: PreviewSource) throws -> PreparedPhoto {
        let key = Self.key(source)
        lock.withLock {
            _running += 1
            _peak = max(_peak, _running)
            _started.append(key)
        }
        defer { lock.withLock { _running -= 1 } }
        while lock.withLock({ held && !released.contains(key) }) { Thread.sleep(forTimeInterval: 0.002) }
        if failing.contains(key) { throw Failed() }
        if writes { try Data([1]).write(to: Self.output(key)) }
        return PreparedPhoto(url: Self.output(key),
                             mime: "image/jpeg", width: 40, height: 30, blurhash: "LEHV6nWB2yk8pyo0adR*.7kCMdnj",
                             originalBytes: 1000, stripped: 0, animated: false)
    }
}

/// Counts the background tasks a sender begins and ends, and keeps each
/// expiry hook it is given, for a test to play iOS taking the time back.
@MainActor
final class FakeBackground {
    private(set) var begun = 0
    private(set) var ended = 0
    private(set) var expiries: [@MainActor () -> Void] = []
    /// What `atBegin`/`atEnd` read when each happened.
    var atBegin: () -> Int = { 0 }
    private(set) var readAtBegin: [Int] = []
    var atEnd: () -> Int = { 0 }
    private(set) var readAtEnd: [Int] = []

    /// The name each task was begun with.
    private(set) var names: [String] = []

    var begin: @MainActor (_ name: String, _ onExpire: @escaping @MainActor () -> Void) -> (() -> Void) {
        { [self] name, onExpire in
            begun += 1
            names.append(name)
            expiries.append(onExpire)
            readAtBegin.append(atBegin())
            return { [self] in
                ended += 1
                readAtEnd.append(atEnd())
            }
        }
    }
}

/// A stand-in for `VideoPreparer` in `AttachmentSender`: the probe answers
/// at once (too large for the names in `tooLarge`, unreadable for those in
/// `unreadable`); each compression reports `progress`, then is held until
/// released, counted while it runs, and throws the errors `failures` holds
/// for its name, one per start, in order. A movie's key is its file name.
final class FakeVideos: @unchecked Sendable {
    private let lock = NSLock()
    private var held: Bool
    private var _running = 0
    private var _peak = 0
    private var _started: [String] = []
    private var _cancelled = 0
    private var _tooLarge: Set<String> = []
    private var _unreadable: Set<String> = []
    private var _failures: [String: [any Error]] = [:]
    private var _progress: [Double] = []

    init(held: Bool = false) { self.held = held }

    var running: Int { lock.withLock { _running } }
    var peak: Int { lock.withLock { _peak } }
    var started: [String] { lock.withLock { _started } }
    /// Compressions that ended on a cancellation.
    var cancelled: Int { lock.withLock { _cancelled } }
    var tooLarge: Set<String> {
        get { lock.withLock { _tooLarge } }
        set { lock.withLock { _tooLarge = newValue } }
    }
    var unreadable: Set<String> {
        get { lock.withLock { _unreadable } }
        set { lock.withLock { _unreadable = newValue } }
    }
    var failures: [String: [any Error]] {
        get { lock.withLock { _failures } }
        set { lock.withLock { _failures = newValue } }
    }
    var progress: [Double] {
        get { lock.withLock { _progress } }
        set { lock.withLock { _progress = newValue } }
    }

    func releaseAll() { lock.withLock { held = false } }

    /// The duration each probe reports.
    var durationMs: UInt32 {
        get { lock.withLock { _durationMs } }
        set { lock.withLock { _durationMs = newValue } }
    }
    private var _durationMs: UInt32 = 3000

    /// Probes wait while this holds.
    var probesHeld: Bool {
        get { lock.withLock { _probesHeld } }
        set { lock.withLock { _probesHeld = newValue } }
    }
    private var _probesHeld = false

    /// A movie of `name` in the temporary directory (never read).
    static func movie(_ name: String) -> PreviewSource {
        .movie(FileManager.default.temporaryDirectory.appending(path: "\(name).mov"))
    }

    /// Where the video of movie `key` is compressed.
    static func output(_ key: String) -> URL {
        FileManager.default.temporaryDirectory.appending(path: "prepared-\(key).mp4")
    }

    /// The closure `AttachmentSender` takes as `probeVideo`.
    var probe: @Sendable (URL) async throws -> VideoProbe {
        { [self] movie in
            let key = movie.lastPathComponent
            while probesHeld { try await Task.sleep(for: .milliseconds(2)) }
            if unreadable.contains(key) { throw VideoPreparationError.unreadable }
            let big = tooLarge.contains(key)
            return VideoProbe(durationMs: durationMs, width: 1280, height: 720,
                              estimatedBytes: big ? VideoPreparer.maxBytes + 1 : 500_000,
                              blurhash: "LEHV6nWB2yk8pyo0adR*.7kCMdnj", stripped: 0,
                              videoBitRate: 1_200_000, audioBitRate: 96_000)
        }
    }

    /// The closure `AttachmentSender` takes as `prepareVideo`.
    var prepare: AttachmentSender.VideoPreparation {
        { [self] movie, probed, active, report in
            try await run(movie, probed: probed, active: active(), report: report)
        }
    }

    /// Reports `value` through the progress of the compression that
    /// started last, at any time (a late report after its end included).
    func report(_ value: Double) { lock.withLock { _reporter }?(value) }
    private var _reporter: (@Sendable (Double) -> Void)?

    /// What `isActive` said as each compression started.
    var activeSeen: [Bool] { lock.withLock { _activeSeen } }
    private var _activeSeen: [Bool] = []

    private func run(_ movie: URL, probed: VideoProbe, active: Bool,
                     report: @escaping @Sendable (Double) -> Void) async throws -> PreparedVideo {
        let key = movie.lastPathComponent
        let failure: (any Error)? = lock.withLock {
            _reporter = report
            _activeSeen.append(active)
            _running += 1
            _peak = max(_peak, _running)
            _started.append(key)
            guard var errors = _failures[key], !errors.isEmpty else { return nil }
            let first = errors.removeFirst()
            _failures[key] = errors
            return first
        }
        defer { lock.withLock { _running -= 1 } }
        if let failure { throw failure }
        for value in progress { report(value) }
        do {
            while lock.withLock({ held }) { try await Task.sleep(for: .milliseconds(2)) }
        } catch {
            lock.withLock { _cancelled += 1 }
            throw error
        }
        return PreparedVideo(url: Self.output(key), mime: "video/mp4", width: probed.width, height: probed.height,
                             durationMs: probed.durationMs, blurhash: probed.blurhash, originalBytes: 1000,
                             stripped: probed.stripped)
    }
}

/// A stand-in for `FilePreparer.prepare` in `AttachmentSender`: it counts
/// its calls, waits until released when held, then throws `error` if set,
/// runs the real preparation when `real`, or else writes a 3-byte output in
/// a folder of its own (removed with the fake) and returns it as `name`,
/// `bytes`.
final class FakeFiles: @unchecked Sendable {
    private let lock = NSLock()
    private var held: Bool
    private var waiting: [CheckedContinuation<Void, Never>] = []
    private var _calls = 0
    private var _outputs: [URL] = []
    private var _error: (any Error)?
    let name: String
    let bytes: UInt64
    let real: Bool
    /// Where the fake outputs go: this fake's own folder, removed with it,
    /// so no test leaves its copies in the temporary directory.
    private let dir = FileManager.default.temporaryDirectory.appending(path: "FakeFiles-\(UUID().uuidString)",
                                                                       directoryHint: .isDirectory)

    init(held: Bool = false, name: String = "Rapport.pdf", bytes: UInt64 = 2_411_725, real: Bool = false) {
        self.held = held
        self.name = name
        self.bytes = bytes
        self.real = real
    }

    deinit {
        try? FileManager.default.removeItem(at: dir)
    }

    var calls: Int { lock.withLock { _calls } }
    /// The outputs written, in order.
    var outputs: [URL] { lock.withLock { _outputs } }
    var error: (any Error)? {
        get { lock.withLock { _error } }
        set { lock.withLock { _error = newValue } }
    }

    /// The closure `AttachmentSender` takes.
    var prepare: @Sendable (URL) async throws -> PreparedFile {
        { [self] picked in try await run(picked) }
    }

    func release() {
        let resumed = lock.withLock {
            held = false
            defer { waiting = [] }
            return waiting
        }
        for continuation in resumed { continuation.resume() }
    }

    private func run(_ picked: URL) async throws -> PreparedFile {
        lock.withLock { _calls += 1 }
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            let go = lock.withLock {
                guard held else { return true }
                waiting.append(continuation)
                return false
            }
            if go { continuation.resume() }
        }
        if let error { throw error }
        if real { return try await FilePreparer.prepare(picked, into: try SharedPaths.preparing) }
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let output = dir.appending(path: "file-\(UUID().uuidString)")
        try Data([1, 2, 3]).write(to: output)
        lock.withLock { _outputs.append(output) }
        return PreparedFile(url: output, fileName: name, mime: FilePreparer.mime(forName: name), bytes: bytes)
    }
}

/// An active flag a test sets.
final class FakeActive: @unchecked Sendable {
    private let lock = NSLock()
    private var _value = true
    var value: Bool {
        get { lock.withLock { _value } }
        set { lock.withLock { _value = newValue } }
    }
    var read: @Sendable () -> Bool { { [self] in value } }
}

extension XCTestCase {
    /// Waits, up to `timeout`, for `condition` to hold.
    @MainActor
    func poll(_ condition: @escaping @MainActor () -> Bool, timeout: TimeInterval = 3) async {
        let deadline = Date().addingTimeInterval(timeout)
        while !condition(), Date() < deadline { try? await Task.sleep(for: .milliseconds(5)) }
    }

    /// A camera shot of `width` x `height` pixels.
    func cameraShot(_ width: CGFloat = 30, _ height: CGFloat = 20) -> UIImage {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        return UIGraphicsImageRenderer(size: CGSize(width: width, height: height), format: format).image { context in
            UIColor.blue.setFill()
            context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        }
    }
}
