import Foundation
import XCTest
@testable import BarkingKit

/// The share extension's send (spec partie G, ruling "opening the core in
/// the extension"; pre-flight PF2): items are queued with the text as their
/// caption, or the text goes to each contact, then (a text only) a quick
/// sync whose failure is ignored. A busy core keeps the staged files and names the
/// contacts the text already went to.
final class ShareSenderTests: XCTestCase {
    private var staged: URL!
    private let contacts = ["c1", "c2", "c3", "c4", "c5"]

    override func setUpWithError() throws {
        staged = FileManager.default.temporaryDirectory.appending(path: "share-staged-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: staged, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: staged)
    }

    /// Two staged items, ready: a photo and a named file.
    private func readyItems() throws -> [SharedItem] {
        let photo = staged.appending(path: "0")
        let file = staged.appending(path: "1")
        try Data([1, 2, 3]).write(to: photo)
        try Data([4, 5]).write(to: file)
        return [
            SharedItem(id: 0, kind: .photo, state: .ready(photo, bytes: 3), fileName: nil, mime: "image/png",
                       pixelSize: CGSize(width: 4032, height: 3024)),
            // A file's size, were one given, is not queued.
            SharedItem(id: 1, kind: .file, state: .ready(file, bytes: 2), fileName: "a.pdf", mime: "application/pdf",
                       pixelSize: CGSize(width: 10, height: 10)),
        ]
    }

    private func sender(_ device: ShareFake?) -> ShareSender {
        ShareSender(open: { device })
    }

    private func assertThrows(_ expected: ShareSendError, _ body: () async throws -> ShareOutcome,
                              file: StaticString = #filePath, line: UInt = #line) async {
        do {
            let outcome = try await body()
            XCTFail("expected \(expected), got \(outcome)", file: file, line: line)
        } catch let error as ShareSendError {
            XCTAssertEqual(error, expected, file: file, line: line)
        } catch {
            XCTFail("expected \(expected), got \(error)", file: file, line: line)
        }
    }

    func testQueuesItemsWithCaption() async throws {
        let device = ShareFake()
        let items = try readyItems()

        let outcome = try await sender(device).send(items: items, text: "Regarde", to: contacts)

        XCTAssertEqual(outcome, .sent)
        XCTAssertEqual(device.queued.count, 1)
        let call = try XCTUnwrap(device.queued.first)
        XCTAssertEqual(call.contacts, contacts)
        XCTAssertEqual(call.caption, "Regarde")
        XCTAssertEqual(call.items, [
            QueuedInput(path: staged.appending(path: "0").path, kind: .photo, fileName: nil, mime: "image/png",
                        width: 4032, height: 3024),
            QueuedInput(path: staged.appending(path: "1").path, kind: .file, fileName: "a.pdf", mime: "application/pdf",
                        width: 0, height: 0),
        ])
        XCTAssertEqual(device.texts.count, 0)
        // Nothing of an item can go before the app prepares it: no quick sync.
        XCTAssertEqual(device.events, ["queue"])
        XCTAssertEqual(device.quickDeadlines, [])
    }

    func testTextOnlySendsEachContact() async throws {
        let device = ShareFake()

        let outcome = try await sender(device).send(items: [], text: "Bonjour", to: contacts)

        XCTAssertEqual(outcome, .sent)
        XCTAssertEqual(device.texts.map(\.contact), contacts)
        XCTAssertTrue(device.texts.allSatisfy { $0.text == "Bonjour" })
        XCTAssertEqual(device.queued.count, 0)
        XCTAssertEqual(device.events, contacts.map { "text:\($0)" } + ["quick"])
        XCTAssertEqual(device.quickDeadlines, [Budget.shareSyncMs])
    }

    func testLockedCoreKeepsItems() async throws {
        let device = ShareFake()
        device.queueError = BarkingError.Locked
        let items = try readyItems()

        await assertThrows(.busy(sent: [])) {
            try await self.sender(device).send(items: items, text: "", to: self.contacts)
        }

        XCTAssertTrue(FileManager.default.fileExists(atPath: staged.appending(path: "0").path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: staged.appending(path: "1").path))
        XCTAssertEqual(device.quickDeadlines, [])
    }

    /// The lock wait of the open itself ran out.
    func testLockedOpenIsBusy() async throws {
        let items = try readyItems()
        let busy = ShareSender(open: { throw BarkingError.Locked })

        await assertThrows(.busy(sent: [])) {
            try await busy.send(items: items, text: "", to: self.contacts)
        }
    }

    func testTextBusyMidwayReportsSent() async throws {
        let device = ShareFake()
        device.textErrorAt = 1

        await assertThrows(.busy(sent: ["c1"])) {
            try await self.sender(device).send(items: [], text: "Bonjour", to: self.contacts)
        }

        XCTAssertEqual(device.texts.map(\.contact), ["c1"])
        XCTAssertEqual(device.quickDeadlines, [])
    }

    func testNoDevice() async throws {
        await assertThrows(.notReady) {
            try await self.sender(nil).send(items: [], text: "Bonjour", to: self.contacts)
        }
    }

    /// No identity readable yet (before the first unlock) or a wipe under
    /// way: not ready either.
    func testOpenFailureIsNotReady() async throws {
        let failing = ShareSender(open: { throw KeyStore.Locked() })
        await assertThrows(.notReady) {
            try await failing.send(items: [], text: "Bonjour", to: self.contacts)
        }
    }

    /// An item still copying, or failed, is never sent.
    func testItemNotReadyRefused() async throws {
        let device = ShareFake()
        var items = try readyItems()
        items[1].state = .copying

        await assertThrows(.notReady) {
            try await self.sender(device).send(items: items, text: "", to: self.contacts)
        }
        XCTAssertEqual(device.queued.count, 0)
    }

    func testQuickSyncFailureIgnored() async throws {
        let device = ShareFake()
        device.quickError = BarkingError.Network(detail: "down")

        let outcome = try await sender(device).send(items: [], text: "Bonjour", to: ["c1"])

        XCTAssertEqual(outcome, .sent)
        XCTAssertEqual(device.events, ["text:c1", "quick"])
    }

    /// The app's device handle is a share device.
    func testDeviceHandleIsAShareDevice() {
        let handle: any DeviceHandle = FakeDevice()
        XCTAssertNotNil(handle as any ShareDevice)
    }
}

/// The share calls of the core, recorded.
private final class ShareFake: ShareDevice, @unchecked Sendable {
    private let lock = NSLock()
    private var _queued: [(contacts: [String], items: [QueuedInput], caption: String)] = []
    private var _texts: [(contact: String, text: String)] = []
    private var _events: [String] = []
    private var _quickDeadlines: [UInt64] = []
    var queueError: Error?
    var quickError: Error?
    /// The `sendText` call (0-based) that throws `Locked`.
    var textErrorAt: Int?

    var queued: [(contacts: [String], items: [QueuedInput], caption: String)] { lock.withLock { _queued } }
    var texts: [(contact: String, text: String)] { lock.withLock { _texts } }
    var events: [String] { lock.withLock { _events } }
    var quickDeadlines: [UInt64] { lock.withLock { _quickDeadlines } }

    func queueAttachments(contacts: [String], items: [QueuedInput], caption: String) throws -> [Int64] {
        if let queueError { throw queueError }
        return lock.withLock {
            _queued.append((contacts, items, caption))
            _events.append("queue")
            return contacts.indices.map { Int64($0) }
        }
    }

    func sendText(contact: String, text: String, replyTo: Int64?, ttlSecs: UInt32?) throws {
        try lock.withLock {
            if textErrorAt == _texts.count { throw BarkingError.Locked }
            _texts.append((contact, text))
            _events.append("text:\(contact)")
        }
    }

    func quickSync(deadlineMs: UInt64) throws -> SyncSummary {
        lock.withLock {
            _quickDeadlines.append(deadlineMs)
            _events.append("quick")
        }
        if let quickError { throw quickError }
        return SyncSummary(itemsReceived: 0, sent: 0, newMessages: [], networkUp: true, error: nil)
    }

    func shareTargets() throws -> [ShareTarget] { [] }
}
