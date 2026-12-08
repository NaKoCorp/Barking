import AVFoundation
import XCTest
@testable import Barking
@testable import BarkingKit

/// The composer's right control (spec partie H "Barre de saisie", plan
/// Decisions "no microphone in C"): the send arrow, or the microphone once
/// partie E turns it on and the field is empty.
final class ComposerTrailingTests: XCTestCase {
    func testModes() {
        XCTAssertEqual(ComposerTrailing.mode(draftEmpty: true, voiceAvailable: false), .send)
        XCTAssertEqual(ComposerTrailing.mode(draftEmpty: true, voiceAvailable: true), .voice)
        XCTAssertEqual(ComposerTrailing.mode(draftEmpty: false, voiceAvailable: true), .send)
        XCTAssertEqual(ComposerTrailing.mode(draftEmpty: false, voiceAvailable: false), .send)
    }

    /// Partie E turns the microphone on: an empty field shows it, a typed
    /// one the send arrow (pre-flight F20).
    func testMicWhenEmpty() {
        XCTAssertTrue(ComposerTrailing.voiceAvailable)
        XCTAssertEqual(ComposerTrailing.mode(draftEmpty: true, voiceAvailable: ComposerTrailing.voiceAvailable), .voice)
        XCTAssertEqual(ComposerTrailing.mode(draftEmpty: false, voiceAvailable: ComposerTrailing.voiceAvailable), .send)
    }
}

/// A photo from the picker is copied into the preparation folder, under a
/// name of ours (plan Decisions "preparation runs in the app").
final class PickedImageTests: XCTestCase {
    func testCopyKeepsTheBytesUnderANewName() throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        let source = fm.temporaryDirectory.appending(path: "IMG_\(UUID().uuidString).HEIC")
        try Data([1, 2, 3]).write(to: source)
        defer { try? fm.removeItem(at: source) }

        let copy = try PickedImage.copy(source, into: dir)
        XCTAssertEqual(copy.deletingLastPathComponent().standardizedFileURL, dir.standardizedFileURL)
        XCTAssertEqual(copy.pathExtension, "heic")
        XCTAssertFalse(copy.lastPathComponent.contains("IMG"), "never the picked file's name")
        XCTAssertEqual(try Data(contentsOf: copy), Data([1, 2, 3]))
        XCTAssertTrue(fm.fileExists(atPath: source.path), "the system's file is left alone")
    }

    func testOddExtensionIsDropped() throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        let source = fm.temporaryDirectory.appending(path: "\(UUID().uuidString).j p%g")
        try Data([9]).write(to: source)
        defer { try? fm.removeItem(at: source) }

        XCTAssertEqual(try PickedImage.copy(source, into: dir).pathExtension, "")
    }
}

/// The camera row: allowed opens the camera, not yet asked asks, refused
/// leads to Settings (plan Decisions: never a dead tap); restricted is in
/// `PickedMediaTests`.
final class CameraAccessTests: XCTestCase {
    func testStatuses() {
        XCTAssertEqual(CameraAccess.of(.authorized), .allowed)
        XCTAssertEqual(CameraAccess.of(.notDetermined), .ask)
        XCTAssertEqual(CameraAccess.of(.denied), .denied)
    }
}
