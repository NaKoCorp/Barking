import BarkingKit
import XCTest
@testable import Barking

/// Voice drafts on disk (plan Task 6, F21).
@MainActor
final class VoiceDraftStoreTests: XCTestCase {
    private var root: URL!
    private var dir: URL!

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appending(path: "VoiceDraftStoreTests-\(UUID().uuidString)")
        dir = root.appending(path: "drafts")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: root)
    }

    private func store(_ folder: URL? = nil) -> VoiceDraftStore {
        let target = folder ?? dir!
        return VoiceDraftStore(dir: { target })
    }

    private func recording() throws -> URL {
        let url = root.appending(path: "\(UUID().uuidString).m4a")
        try Data([1, 2, 3]).write(to: url)
        return url
    }

    private var files: Set<String> {
        Set((try? FileManager.default.contentsOfDirectory(atPath: dir.path)) ?? [])
    }

    func testSaveMovesTheRecordingIn() throws {
        let source = try recording()
        let draft = try store().save(recording: source, contact: "alice", durationMs: 1200)
        XCTAssertFalse(FileManager.default.fileExists(atPath: source.path))
        XCTAssertEqual(draft.file, dir.appending(path: "\(draft.id.uuidString).m4a"))
        XCTAssertEqual(files, ["\(draft.id.uuidString).m4a", "\(draft.id.uuidString).json"])
        XCTAssertEqual(store().draft(for: "alice"), draft)
        XCTAssertNil(store().draft(for: "bob"))
    }

    func testSaveTwiceKeepsOneDraft() throws {
        _ = try store().save(recording: try recording(), contact: "alice", durationMs: 1000)
        let bob = try store().save(recording: try recording(), contact: "bob", durationMs: 900)
        let second = try store().save(recording: try recording(), contact: "alice", durationMs: 2000)
        XCTAssertEqual(store().draft(for: "alice"), second)
        XCTAssertEqual(store().draft(for: "bob"), bob)
        XCTAssertEqual(files.count, 4)
    }

    /// A draft being sent is not replaced by a newer one of its contact.
    func testSaveKeepsTheIdsGiven() throws {
        let first = try store().save(recording: try recording(), contact: "alice", durationMs: 1000)
        let second = try store().save(recording: try recording(), contact: "alice", durationMs: 2000,
                                      keeping: [first.id])
        XCTAssertTrue(FileManager.default.fileExists(atPath: first.file.path))
        XCTAssertEqual(store().draft(for: "alice"), second)
        XCTAssertEqual(store().draft(for: "alice", excluding: [second.id]), first)
    }

    func testRemove() throws {
        let draft = try store().save(recording: try recording(), contact: "alice", durationMs: 1000)
        store().remove(draft.id)
        XCTAssertNil(store().draft(for: "alice"))
        XCTAssertTrue(files.isEmpty)
    }

    func testPruneKeepingNoneEmptiesTheDir() throws {
        _ = try store().save(recording: try recording(), contact: "alice", durationMs: 1000)
        _ = try store().save(recording: try recording(), contact: "bob", durationMs: 1000)
        store().prune(keeping: [])
        XCTAssertTrue(files.isEmpty)
    }

    func testPruneKeepsKnownContactsAndDropsOrphans() throws {
        let alice = try store().save(recording: try recording(), contact: "alice", durationMs: 1000)
        _ = try store().save(recording: try recording(), contact: "gone", durationMs: 1000)
        // A JSON without its m4a, an m4a without its JSON, a stray file.
        let lone = try store().save(recording: try recording(), contact: "carol", durationMs: 1000)
        try FileManager.default.removeItem(at: lone.file)
        try Data([9]).write(to: dir.appending(path: "\(UUID().uuidString).m4a"))
        try Data([9]).write(to: dir.appending(path: "junk.tmp"))
        XCTAssertNil(store().draft(for: "carol"), "no draft without its recording")

        store().prune(keeping: ["alice", "carol"])
        XCTAssertEqual(files, ["\(alice.id.uuidString).m4a", "\(alice.id.uuidString).json"])
        XCTAssertEqual(store().draft(for: "alice"), alice)
    }

    /// F21: the JSON is exactly `{"contact","durationMs"}`; the id and the
    /// file come from where the draft is, so a moved folder still loads.
    func testJSONShapeAndMovedDir() throws {
        let draft = try store().save(recording: try recording(), contact: "alice", durationMs: 4321)
        let data = try Data(contentsOf: dir.appending(path: "\(draft.id.uuidString).json"))
        let object = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        XCTAssertEqual(Set(object.keys), ["contact", "durationMs"])
        XCTAssertEqual(object["contact"] as? String, "alice")
        XCTAssertEqual(object["durationMs"] as? Int, 4321)

        let moved = root.appending(path: "moved")
        try FileManager.default.moveItem(at: dir, to: moved)
        let loaded = try XCTUnwrap(store(moved).draft(for: "alice"))
        XCTAssertEqual(loaded.id, draft.id)
        XCTAssertEqual(loaded.durationMs, 4321)
        XCTAssertEqual(loaded.file, moved.appending(path: "\(draft.id.uuidString).m4a"))
        XCTAssertTrue(FileManager.default.fileExists(atPath: loaded.file.path))
    }

    func testSharedPathsVoiceDrafts() throws {
        let url = try SharedPaths.voiceDrafts
        XCTAssertEqual(url.lastPathComponent, "voice-drafts")
        XCTAssertEqual(try url.resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup, true)
        // The simulator has no data protection and reports no class; a
        // device reports the one `protect` set.
        let protection = try FileManager.default.attributesOfItem(atPath: url.path)[.protectionKey] as? FileProtectionType
        #if targetEnvironment(simulator)
        XCTAssertTrue(protection == nil || protection == .completeUntilFirstUserAuthentication)
        #else
        XCTAssertEqual(protection, .completeUntilFirstUserAuthentication)
        #endif
        try SharedPaths.clearPreparing()
        XCTAssertTrue(FileManager.default.fileExists(atPath: url.path), "clearPreparing never touches it")
    }
}
