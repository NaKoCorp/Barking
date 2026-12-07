import Photos
import XCTest
@testable import Barking

/// Saving to the library (spec partie C): add-only, denied without a call
/// to the library, a failure reported.
final class PhotoSaverTests: XCTestCase {
    private struct Boom: Error {}
    private let url = URL(fileURLWithPath: "/p/a")

    private final class Calls: @unchecked Sendable { var seen: [String] = [] }

    func testAuthorizedSavesWithTheMimeType() async {
        let calls = Calls()
        let outcome = await PhotoSaver.save(fileAt: url, mime: "image/gif", authorize: { .authorized },
                                            perform: { _, mime in calls.seen.append(mime) })
        XCTAssertEqual(outcome, .saved)
        XCTAssertEqual(calls.seen, ["image/gif"])
    }

    func testLimitedCountsAsAuthorized() async {
        let outcome = await PhotoSaver.save(fileAt: url, mime: "image/jpeg", authorize: { .limited },
                                            perform: { _, _ in })
        XCTAssertEqual(outcome, .saved)
    }

    func testDeniedAndRestrictedNeverSave() async {
        for status in [PHAuthorizationStatus.denied, .restricted, .notDetermined] {
            let calls = Calls()
            let outcome = await PhotoSaver.save(fileAt: url, mime: "image/jpeg", authorize: { status },
                                                perform: { _, mime in calls.seen.append(mime) })
            XCTAssertEqual(outcome, .denied, "\(status)")
            XCTAssertTrue(calls.seen.isEmpty, "\(status)")
        }
    }

    func testAThrowingSaveFails() async {
        let outcome = await PhotoSaver.save(fileAt: url, mime: "image/jpeg", authorize: { .authorized },
                                            perform: { _, _ in throw Boom() })
        XCTAssertEqual(outcome, .failed)
    }

    /// Photos checks the resource's extension: the stored file has none.
    func testLibraryCopyHasTheTypesExtension() {
        XCTAssertEqual(PhotoSaver.libraryName(mime: "image/jpeg"), "Photo.jpg")
        XCTAssertEqual(PhotoSaver.libraryName(mime: "image/gif"), "Photo.gif")
    }

    /// The copy Photos takes: writable by the app only, named with the
    /// type's extension, the file's bytes; its folder goes after the
    /// library's step, whether that step succeeded or threw.
    func testLibraryCopyIsWritableAndItsFolderGoes() async throws {
        let parent = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: parent, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: parent) }
        // The core keeps its files read-only and without extension.
        let stored = parent.appending(path: "stored")
        try Data("GIF89a".utf8).write(to: stored)
        try FileManager.default.setAttributes([.posixPermissions: 0o400], ofItemAtPath: stored.path)
        defer { try? FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: stored.path) }

        var folders: [URL] = []
        try await PhotoSaver.withLibraryCopy(of: stored, mime: "image/gif", in: parent) { copy in
            folders.append(copy.deletingLastPathComponent())
            XCTAssertEqual(copy.lastPathComponent, "Photo.gif")
            let permissions = try FileManager.default.attributesOfItem(atPath: copy.path)[.posixPermissions] as? Int
            XCTAssertEqual(permissions, 0o600)
            XCTAssertEqual(try Data(contentsOf: copy), Data("GIF89a".utf8))
        }
        do {
            try await PhotoSaver.withLibraryCopy(of: stored, mime: "image/jpeg", in: parent) { copy in
                folders.append(copy.deletingLastPathComponent())
                XCTAssertEqual(copy.lastPathComponent, "Photo.jpg")
                throw Boom()
            }
            XCTFail("the step's error was not passed on")
        } catch is Boom {}
        XCTAssertEqual(folders.count, 2)
        for folder in folders {
            XCTAssertFalse(FileManager.default.fileExists(atPath: folder.path), "\(folder.lastPathComponent) left behind")
        }
        XCTAssertTrue(FileManager.default.fileExists(atPath: stored.path), "the stored file stays")
    }
}
