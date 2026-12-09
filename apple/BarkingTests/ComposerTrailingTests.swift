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

    /// The right circle per phase (fix 1): with VoiceOver, locked keeps the
    /// microphone (as "Stop recording") so the focus stays on it; without,
    /// locked shows the voice's send.
    func testShownFollowsVoiceOver() {
        typealias C = ComposerTrailingControl
        let draft = VoiceDraft(id: UUID(), contact: "a", durationMs: 1000, file: URL(fileURLWithPath: "/x.m4a"))
        XCTAssertEqual(C.shown(phase: .locked, mode: .voice, voiceOver: true), .mic)
        XCTAssertEqual(C.shown(phase: .locked, mode: .voice, voiceOver: false), .voiceSend)
        XCTAssertEqual(C.shown(phase: .holding, mode: .voice, voiceOver: false), .mic)
        XCTAssertEqual(C.shown(phase: .review(draft), mode: .voice, voiceOver: true), .voiceSend)
        XCTAssertEqual(C.shown(phase: .idle, mode: .voice, voiceOver: true), .mic)
        XCTAssertEqual(C.shown(phase: .idle, mode: .send, voiceOver: false), .send)
        XCTAssertEqual(C.shown(phase: nil, mode: .voice, voiceOver: false), .send, "no recorder, no microphone")
    }

    /// Partie E turns the microphone on: an empty field shows it, a typed
    /// one the send arrow (pre-flight F20).
    func testMicWhenEmpty() {
        XCTAssertTrue(ComposerTrailing.voiceAvailable)
        XCTAssertEqual(ComposerTrailing.mode(draftEmpty: true, voiceAvailable: ComposerTrailing.voiceAvailable), .voice)
        XCTAssertEqual(ComposerTrailing.mode(draftEmpty: false, voiceAvailable: ComposerTrailing.voiceAvailable), .send)
    }

    /// The "+" menu's rows (spec partie H, pre-flight P10): File after the
    /// camera, always shown; the camera only with one.
    func testMenuRows() {
        XCTAssertEqual(AttachMenu.rows(hasCamera: true), [.photos, .camera, .file, .delays])
        XCTAssertEqual(AttachMenu.rows(hasCamera: false), [.photos, .file, .delays])
    }

    /// H-V21, Review Focus 5: the microphone grows to 1.1 while it is
    /// held, and not under Reduce Motion, without animations, or locked.
    func testMicScaleGated() {
        XCTAssertEqual(VoiceMicControl.scale(phase: .holding, reduceMotion: false, testsOff: false), 1.1)
        XCTAssertEqual(VoiceMicControl.scale(phase: .holding, reduceMotion: true, testsOff: false), 1.0)
        XCTAssertEqual(VoiceMicControl.scale(phase: .holding, reduceMotion: false, testsOff: true), 1.0)
        XCTAssertEqual(VoiceMicControl.scale(phase: .locked, reduceMotion: false, testsOff: false), 1.0)
        XCTAssertEqual(VoiceMicControl.scale(phase: .idle, reduceMotion: false, testsOff: false), 1.0)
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
