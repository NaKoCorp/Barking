import UniformTypeIdentifiers
import XCTest
@testable import Barking
@testable import BarkingKit

/// The share sheet's model (spec partie G, ruling "the share sheet"): the
/// lock first, then the items, the text, the recipients (5 at most) and the
/// send, whose refusal keeps the sheet.
@MainActor
final class ShareModelTests: XCTestCase {
    // MARK: Fakes

    /// `load` gives `loaded`, `.copying`; `copy` gives `copied[id]`, else a
    /// ready copy. `hold`: copies wait until `release()`.
    final class FakeIntake: ShareIntaking, @unchecked Sendable {
        var loaded: [SharedItem] = []
        var overflow = false
        var sharedText = ""
        var copied: [Int: SharedItem.State] = [:]
        var hold = false
        private(set) var loads = 0
        private(set) var discards = 0
        private var waiting: [CheckedContinuation<Void, Never>] = []
        private let lock = NSLock()

        func load(_ providers: [ShareProvider]) -> (items: [SharedItem], overflow: Bool) {
            loads += 1
            return (loaded, overflow)
        }

        func text(from providers: [ShareProvider]) async -> String { sharedText }

        func copy(_ item: SharedItem, from provider: ShareProvider) async -> SharedItem {
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                lock.lock()
                if hold {
                    waiting.append(continuation)
                    lock.unlock()
                } else {
                    lock.unlock()
                    continuation.resume()
                }
            }
            var done = item
            done.state = copied[item.id] ?? .ready(URL(filePath: "/tmp/session/\(item.id)"), bytes: 10)
            return done
        }

        func discard() { discards += 1 }

        func release() {
            lock.lock()
            hold = false
            let resumed = waiting
            waiting = []
            lock.unlock()
            for continuation in resumed { continuation.resume() }
        }
    }

    final class FakeSender: ShareSending, @unchecked Sendable {
        var error: ShareSendError?
        private(set) var calls: [(items: [SharedItem], text: String, contacts: [String])] = []

        func send(items: [SharedItem], text: String, to contacts: [String]) async throws -> ShareOutcome {
            calls.append((items, text, contacts))
            if let error { throw error }
            return .sent
        }
    }

    final class FakeTargets: ShareTargetsLoading, @unchecked Sendable {
        var list: [ShareTarget] = []
        var error: Error?
        private(set) var loads = 0

        func targets() async throws -> [ShareTarget] {
            loads += 1
            if let error { throw error }
            return list
        }
    }

    final class FakeOwner: OwnerChecking, @unchecked Sendable {
        var answer: Bool
        private(set) var reasons: [String] = []
        init(_ answer: Bool) { self.answer = answer }

        func check(reason: String) async -> Bool {
            reasons.append(reason)
            return answer
        }
    }

    // MARK: Helpers

    private func target(_ fingerprint: String, _ name: String, alias: String? = nil) -> ShareTarget {
        ShareTarget(contact: Contact(fingerprint: fingerprint, alias: alias, displayName: name, verified: false,
                                     inviteLine: .none),
                    lastAt: nil)
    }

    private func photo(_ id: Int) -> SharedItem {
        SharedItem(id: id, kind: .photo, state: .copying, fileName: nil, mime: "image/png")
    }

    /// A provider per item: their content is the fakes' business.
    private func providers(_ count: Int) -> [NSItemProvider] {
        (0..<count).map { _ in NSItemProvider(item: Data([0x89]) as NSData, typeIdentifier: UTType.png.identifier) }
    }

    /// The haptics the model played, in order.
    private var haptics: [Haptic] = []

    private func model(gate: ShareGateState = .open, intake: FakeIntake = FakeIntake(), sender: FakeSender = FakeSender(),
                       targets: FakeTargets = FakeTargets(), owner: FakeOwner = FakeOwner(true)) -> ShareModel {
        ShareModel(intake: intake, sender: sender, targets: targets, gate: gate, owner: owner,
                   haptic: { [unowned self] in self.haptics.append($0) })
    }

    // MARK: Tests

    func testLockedShowsNothingUntilUnlocked() async {
        let intake = FakeIntake()
        intake.loaded = [photo(0)]
        let targets = FakeTargets()
        targets.list = [target("a", "Sam")]
        let owner = FakeOwner(false)
        let m = model(gate: .locked, intake: intake, targets: targets, owner: owner)
        await m.start(providers(1))
        XCTAssertEqual(m.phase, .locked)
        XCTAssertTrue(m.targets.isEmpty)
        XCTAssertTrue(m.items.isEmpty)
        XCTAssertEqual(targets.loads, 0, "no name is read before the owner check")
        XCTAssertEqual(intake.loads, 0, "no item is read before the owner check")

        await m.unlock()
        XCTAssertEqual(m.phase, .locked, "a failed check leaves the sheet locked")
        XCTAssertEqual(targets.loads, 0)
        XCTAssertEqual(owner.reasons, ["Unlock Barking to share"])

        owner.answer = true
        await m.unlock()
        await m.copied()
        XCTAssertEqual(m.phase, .ready)
        XCTAssertEqual(m.targets.map(\.contact.fingerprint), ["a"])
        XCTAssertEqual(m.items.count, 1)
    }

    func testNotReadyLoadsNothing() async {
        let targets = FakeTargets()
        let m = model(gate: .notReady, targets: targets)
        await m.start(providers(0))
        XCTAssertEqual(m.phase, .notReady)
        XCTAssertEqual(targets.loads, 0)
    }

    func testStartLoadsItemsTextAndTargets() async {
        let intake = FakeIntake()
        intake.loaded = [photo(0), photo(1)]
        intake.overflow = true
        intake.sharedText = "https://example.org"
        let targets = FakeTargets()
        targets.list = [target("a", "Sam"), target("b", "Léa")]
        let m = model(intake: intake, targets: targets)
        await m.start(providers(2))
        await m.copied()
        XCTAssertEqual(m.phase, .ready)
        XCTAssertTrue(m.overflow)
        XCTAssertEqual(m.text, "https://example.org")
        XCTAssertEqual(m.targets.count, 2)
        XCTAssertTrue(m.items.allSatisfy { if case .ready = $0.state { true } else { false } })
    }

    func testToggleCapsAtFive() async {
        let m = model()
        for fp in ["a", "b", "c", "d", "e"] { m.toggle(fp) }
        XCTAssertEqual(m.chosen, ["a", "b", "c", "d", "e"])
        XCTAssertFalse(m.limitHint)
        XCTAssertEqual(haptics, [])
        m.toggle("f")
        XCTAssertEqual(m.chosen, ["a", "b", "c", "d", "e"], "a 6th recipient is refused")
        XCTAssertTrue(m.limitHint)
        XCTAssertEqual(haptics, [.limit], "the refusal is felt")
        m.toggle("f")
        XCTAssertEqual(haptics, [.limit, .limit], "each refusal")
        m.toggle("c")
        XCTAssertEqual(m.chosen, ["a", "b", "d", "e"], "a second tap removes")
        XCTAssertFalse(m.limitHint)
        XCTAssertEqual(haptics, [.limit, .limit])
    }

    func testSearchMatchesAccentInsensitive() async {
        let targets = FakeTargets()
        targets.list = [target("a", "Éloïse"), target("b", "Sam"), target("c", "Bob", alias: "Robert")]
        let m = model(targets: targets)
        await m.start(providers(0))
        m.query = "eloise"
        XCTAssertEqual(m.visibleTargets.map(\.contact.fingerprint), ["a"])
        m.query = "ROB"
        XCTAssertEqual(m.visibleTargets.map(\.contact.fingerprint), ["c"], "the alias is the name")
        m.query = "bob"
        XCTAssertTrue(m.visibleTargets.isEmpty, "the declared name is hidden behind the alias")
        m.query = "  "
        XCTAssertEqual(m.visibleTargets.count, 3)
    }

    func testCanSend() async {
        // No recipient.
        let intake = FakeIntake()
        intake.loaded = [photo(0), photo(1)]
        intake.copied = [1: .failed(.tooLarge)]
        let m = model(intake: intake)
        await m.start(providers(2))
        await m.copied()
        XCTAssertFalse(m.canSend, "no recipient")
        m.toggle("a")
        XCTAssertFalse(m.canSend, "an item failed")
        m.remove(item: m.items[1])
        XCTAssertEqual(m.items.map(\.id), [0])
        XCTAssertTrue(m.canSend)

        // No items and empty text.
        let empty = model()
        await empty.start(providers(0))
        empty.toggle("a")
        XCTAssertFalse(empty.canSend, "nothing to send")
        empty.text = "   \n"
        XCTAssertFalse(empty.canSend, "blank text is nothing")
        empty.text = "Hello"
        XCTAssertTrue(empty.canSend)

        // Over 4000 bytes.
        empty.text = String(repeating: "é", count: 2001)
        XCTAssertTrue(empty.textTooLong)
        XCTAssertFalse(empty.canSend)
        empty.text = String(repeating: "é", count: 2000)
        XCTAssertFalse(empty.textTooLong)
        XCTAssertTrue(empty.canSend)

        // A copying item: send waits for its copy.
        let slow = FakeIntake()
        slow.loaded = [photo(0)]
        slow.hold = true
        let sender = FakeSender()
        let waiting = model(intake: slow, sender: sender)
        await waiting.start(providers(1))
        waiting.toggle("a")
        XCTAssertEqual(waiting.items.first?.state, .copying)
        XCTAssertTrue(waiting.canSend)
        let sending = Task { await waiting.send() }
        await Task.yield()
        XCTAssertTrue(sender.calls.isEmpty, "nothing goes before the copies end")
        slow.release()
        let sent = await sending.value
        XCTAssertTrue(sent)
        XCTAssertEqual(sender.calls.count, 1)
        XCTAssertEqual(sender.calls.first?.items.map(\.id), [0])
        if case .ready = sender.calls.first?.items.first?.state {} else { XCTFail("sent after its copy") }
    }

    func testSendSuccessDiscardsTheSession() async {
        let intake = FakeIntake()
        intake.loaded = [photo(0)]
        let sender = FakeSender()
        let m = model(intake: intake, sender: sender)
        await m.start(providers(1))
        m.text = "  Plage \n"
        m.toggle("b")
        m.toggle("a")
        let sent = await m.send()
        XCTAssertTrue(sent)
        XCTAssertEqual(sender.calls.first?.contacts, ["b", "a"], "in tap order")
        XCTAssertEqual(sender.calls.first?.text, "Plage")
        XCTAssertEqual(intake.discards, 1, "the staged copies go once queued")
    }

    func testSendBusyKeepsState() async {
        let intake = FakeIntake()
        intake.loaded = [photo(0)]
        let sender = FakeSender()
        sender.error = .busy(sent: [])
        let m = model(intake: intake, sender: sender)
        await m.start(providers(1))
        m.text = "Hi"
        m.toggle("a")
        m.toggle("b")
        var sent = await m.send()
        XCTAssertFalse(sent)
        XCTAssertEqual(m.phase, .busy)
        XCTAssertEqual(m.items.map(\.id), [0])
        XCTAssertEqual(m.chosen, ["a", "b"])
        XCTAssertEqual(m.text, "Hi")
        XCTAssertEqual(intake.discards, 0, "the staged files stay for the retry")
        XCTAssertTrue(m.canSend, "a retry is possible")

        sender.error = .busy(sent: ["a"])
        sent = await m.send()
        XCTAssertFalse(sent)
        XCTAssertEqual(m.chosen, ["b"], "the text already went to a")
        XCTAssertEqual(m.items.map(\.id), [0])

        sender.error = .failed(sent: ["b"])
        m.toggle("c")
        sent = await m.send()
        XCTAssertFalse(sent)
        XCTAssertEqual(m.phase, .busy, "any other failure keeps the sheet too")
        XCTAssertEqual(m.chosen, ["c"])
        XCTAssertEqual(intake.discards, 0)

        sender.error = nil
        sent = await m.send()
        XCTAssertTrue(sent)
        XCTAssertEqual(intake.discards, 1)
    }

    func testCancelDiscards() async {
        let intake = FakeIntake()
        intake.loaded = [photo(0)]
        let m = model(intake: intake)
        await m.start(providers(1))
        await m.copied()
        m.cancel()
        XCTAssertEqual(intake.discards, 1)
    }

    func testCancelIsRefusedWhileSending() async {
        let intake = FakeIntake()
        intake.loaded = [photo(0)]
        intake.hold = true
        let sender = FakeSender()
        let m = model(intake: intake, sender: sender)
        await m.start(providers(1))
        m.toggle("a")
        let sending = Task { await m.send() }
        await Task.yield()
        XCTAssertEqual(m.phase, .sending)
        XCTAssertTrue(m.blocksDismiss, "no swipe down while sending")
        m.cancel()
        XCTAssertEqual(intake.discards, 0, "the staged files stay while the core may move them")
        intake.release()
        let sent = await sending.value
        XCTAssertTrue(sent, "the send goes on: the sheet closes as sent, never as cancelled")
        XCTAssertEqual(sender.calls.count, 1)
        XCTAssertEqual(intake.discards, 1)
    }

    /// The sheet's swipe down is refused only while a send runs.
    func testBlocksDismissOnlyWhileSending() async {
        let sender = FakeSender()
        sender.error = .busy(sent: [])
        let m = model(gate: .locked, sender: sender, owner: FakeOwner(true))
        XCTAssertFalse(m.blocksDismiss, "locked")
        await m.start([])
        await m.unlock()
        XCTAssertEqual(m.phase, .ready)
        XCTAssertFalse(m.blocksDismiss, "ready")
        m.text = "Bonjour"
        m.toggle("a")
        let sent = await m.send()
        XCTAssertFalse(sent)
        XCTAssertEqual(m.phase, .busy)
        XCTAssertFalse(m.blocksDismiss, "busy: the sheet can go")
    }

    func testFailedTargetsLoadOffersARetry() async {
        struct Held: Error {}
        let targets = FakeTargets()
        targets.error = Held()
        targets.list = [target("a", "Sam")]
        let m = model(targets: targets)
        await m.start(providers(0))
        XCTAssertEqual(m.phase, .busy)
        XCTAssertTrue(m.targetsFailed, "no empty state: nothing was read")
        XCTAssertTrue(m.targets.isEmpty)

        await m.retryTargets()
        XCTAssertEqual(m.phase, .busy, "still held")
        XCTAssertTrue(m.targetsFailed)
        XCTAssertEqual(targets.loads, 2)

        targets.error = nil
        await m.retryTargets()
        XCTAssertEqual(m.phase, .ready)
        XCTAssertFalse(m.targetsFailed)
        XCTAssertEqual(m.targets.map(\.contact.fingerprint), ["a"])
    }

    func testSendRefusalIsNoTargetsFailure() async {
        let sender = FakeSender()
        sender.error = .busy(sent: [])
        let targets = FakeTargets()
        let m = model(sender: sender, targets: targets)
        await m.start(providers(0))
        m.text = "Hi"
        m.toggle("a")
        _ = await m.send()
        XCTAssertEqual(m.phase, .busy)
        XCTAssertFalse(m.targetsFailed, "a refused send is retried with Send")
        await m.retryTargets()
        XCTAssertEqual(targets.loads, 1, "no reload after a refused send")
    }

    /// H-V7: the items count reads as a limit, not a page (« 2 sur 10 max »),
    /// from the share extension's own table.
    func testCountText() async throws {
        let intake = FakeIntake()
        intake.loaded = [photo(0), photo(1)]
        let m = model(intake: intake)
        await m.start(providers(2))
        let plugins = try XCTUnwrap(Bundle.main.builtInPlugInsURL)
        let ext = try XCTUnwrap(Bundle(url: plugins.appending(path: "ShareExtension.appex")))
        func strings(_ lang: String) throws -> Bundle {
            try XCTUnwrap(ext.path(forResource: lang, ofType: "lproj").flatMap(Bundle.init(path:)), lang)
        }
        XCTAssertEqual(m.countText(bundle: try strings("fr"), locale: Locale(identifier: "fr")), "2 sur 10 max")
        XCTAssertEqual(m.countText(bundle: try strings("en"), locale: Locale(identifier: "en")), "2 of 10 max")
    }
}
