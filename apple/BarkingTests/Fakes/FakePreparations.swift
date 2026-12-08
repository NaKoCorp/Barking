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
        case .file(let url): url.lastPathComponent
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

/// Counts the background tasks a sender begins and ends.
@MainActor
final class FakeBackground {
    private(set) var begun = 0
    private(set) var ended = 0
    /// What `atBegin`/`atEnd` read when each happened.
    var atBegin: () -> Int = { 0 }
    private(set) var readAtBegin: [Int] = []
    var atEnd: () -> Int = { 0 }
    private(set) var readAtEnd: [Int] = []

    var begin: @MainActor () -> (() -> Void) {
        { [self] in
            begun += 1
            readAtBegin.append(atBegin())
            return { [self] in
                ended += 1
                readAtEnd.append(atEnd())
            }
        }
    }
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
