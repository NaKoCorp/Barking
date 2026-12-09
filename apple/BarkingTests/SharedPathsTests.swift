import XCTest
@testable import BarkingKit

/// The shared container's folders: protection, and the share extension's
/// staging folder (partie G, plan "staging"), of which the app removes only
/// the sessions a dead extension left, never a running one's, and never
/// what the app is preparing.
final class SharedPathsTests: XCTestCase {
    private var root: URL!

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appending(path: "shared-paths-\(UUID().uuidString)",
                                                                directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: root)
    }

    /// A folder of `name` under `parent`, holding one file, modified `age`
    /// seconds before `now`.
    private func folder(_ name: String, in parent: URL, age: TimeInterval, now: Date) throws -> URL {
        let url = parent.appending(path: name, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        try Data([1, 2, 3]).write(to: url.appending(path: "0"))
        try FileManager.default.setAttributes([.modificationDate: now.addingTimeInterval(-age)], ofItemAtPath: url.path)
        return url
    }

    func testProtectionApplied() throws {
        let url = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try Data("x".utf8).write(to: url)
        try SharedPaths.protect(url)
        let v = try url.resourceValues(forKeys: [.fileProtectionKey])
        XCTAssertEqual(v.fileProtection, .completeUntilFirstUserAuthentication)
    }

    func testClearStaleShareInboxKeepsRecent() throws {
        let now = Date()
        let inbox = SharedPaths.shareInboxURL(in: root)
        let old = try folder(UUID().uuidString, in: inbox, age: 2 * 3600, now: now)
        let recent = try folder(UUID().uuidString, in: inbox, age: 10 * 60, now: now)
        let prep = try folder("attachments-prep", in: root, age: 5 * 3600, now: now)

        SharedPaths.clearStaleShareInbox(in: root, olderThan: 3600, now: now)

        XCTAssertFalse(FileManager.default.fileExists(atPath: old.path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: recent.appending(path: "0").path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: prep.appending(path: "0").path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: inbox.path))
    }

    func testClearStaleShareInboxWithoutInboxDoesNothing() {
        SharedPaths.clearStaleShareInbox(in: root, olderThan: 3600)
        XCTAssertFalse(FileManager.default.fileExists(atPath: SharedPaths.shareInboxURL(in: root).path))
    }

    /// The inbox is under the container, named as the plan says.
    func testShareInboxIsInTheContainer() throws {
        let url = try SharedPaths.shareInbox
        XCTAssertEqual(url.lastPathComponent, "share-inbox")
        XCTAssertEqual(url.deletingLastPathComponent().standardizedFileURL.path,
                       try SharedPaths.container.standardizedFileURL.path)
        var isDir: ObjCBool = false
        XCTAssertTrue(FileManager.default.fileExists(atPath: url.path, isDirectory: &isDir) && isDir.boolValue)
    }
}
