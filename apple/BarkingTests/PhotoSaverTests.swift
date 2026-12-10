import Photos
import UniformTypeIdentifiers
import XCTest
@testable import Barking
@testable import BarkingKit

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
        XCTAssertEqual(PhotoSaver.libraryName(mime: "video/mp4"), "Video.mp4")
        XCTAssertEqual(PhotoSaver.libraryName(mime: "video/quicktime"), "Video.mov")
    }

    /// The library's resource: a video goes in as a video of its type, a
    /// GIF as a GIF (never re-read as a JPEG).
    func testResourceByMime() {
        let cases: [(String, PHAssetResourceType, UTType)] = [
            ("video/mp4", .video, .mpeg4Movie), ("video/quicktime", .video, .quickTimeMovie),
            ("image/gif", .photo, .gif), ("image/jpeg", .photo, .jpeg),
        ]
        for (mime, type, uti) in cases {
            let resource = PhotoSaver.resource(mime: mime)
            XCTAssertEqual(resource.0, type, mime)
            XCTAssertEqual(resource.1, uti, mime)
        }
    }

    /// F22: what the share sheet is offered goes by the exact MIME; a video
    /// is never offered as a JPEG, nor a photo as a movie.
    func testExportedTypesByMime() {
        func types(_ mime: String) -> [UTType] {
            ExportedPhoto(source: url, mime: mime, date: .now).exportedContentTypes()
        }
        XCTAssertEqual(types("video/mp4"), [.mpeg4Movie])
        XCTAssertEqual(types("video/quicktime"), [.quickTimeMovie])
        XCTAssertEqual(types("image/jpeg"), [.jpeg])
        XCTAssertEqual(types("image/gif"), [.gif])
        XCTAssertFalse(types("video/mp4").contains(.jpeg))
    }

    /// #134: the share's copy is the file's bytes under its export name,
    /// in `SharedPaths.preparing`, and it goes with `removeCopies`.
    func testShareCopyGoesWithRemoveCopies() throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let stored = folder.appending(path: "stored")
        try Data("movie".utf8).write(to: stored)
        let date = Date(timeIntervalSince1970: 1_796_652_189)

        let copy = try ExportedPhoto(source: stored, mime: "video/mp4", date: date).copy()
        XCTAssertEqual(copy.pathExtension, "mp4")
        XCTAssertEqual(try Data(contentsOf: copy), Data("movie".utf8))
        let preparing = try SharedPaths.preparing.standardizedFileURL.path
        XCTAssertTrue(copy.standardizedFileURL.path.hasPrefix(preparing), "the copy is made in preparing")
        ExportedPhoto.removeCopies()
        XCTAssertFalse(FileManager.default.fileExists(atPath: copy.path), "the copy is left behind")
        XCTAssertFalse(FileManager.default.fileExists(atPath: copy.deletingLastPathComponent().path),
                       "its folder is left behind")
        XCTAssertTrue(FileManager.default.fileExists(atPath: stored.path), "the stored file stays")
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
        try await PhotoSaver.withLibraryCopy(of: stored, mime: "video/mp4", in: parent) { copy in
            folders.append(copy.deletingLastPathComponent())
            XCTAssertEqual(copy.lastPathComponent, "Video.mp4")
        }
        XCTAssertEqual(folders.count, 3)
        for folder in folders {
            XCTAssertFalse(FileManager.default.fileExists(atPath: folder.path), "\(folder.lastPathComponent) left behind")
        }
        XCTAssertTrue(FileManager.default.fileExists(atPath: stored.path), "the stored file stays")
    }

    /// By default the copy is made in `SharedPaths.preparing` (protected,
    /// out of backups), never in the bare temporary directory.
    func testLibraryCopyDefaultsToPreparing() async throws {
        let stored = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try Data("GIF89a".utf8).write(to: stored)
        defer { try? FileManager.default.removeItem(at: stored) }
        let preparing = try SharedPaths.preparing.standardizedFileURL.path
        var folder: URL?
        try await PhotoSaver.withLibraryCopy(of: stored, mime: "image/gif") { copy in
            folder = copy.deletingLastPathComponent()
            XCTAssertEqual(copy.deletingLastPathComponent().deletingLastPathComponent().standardizedFileURL.path,
                           preparing)
        }
        let used = try XCTUnwrap(folder)
        XCTAssertFalse(FileManager.default.fileExists(atPath: used.path), "its folder goes")
    }
}
