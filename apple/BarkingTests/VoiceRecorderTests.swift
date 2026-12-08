import AVFoundation
import BarkingKit
import XCTest
@testable import Barking

/// Microphone access and the recorder engine (plan Task 5).
@MainActor
final class VoiceRecorderTests: XCTestCase {
    private var dir: URL!

    override func setUp() async throws {
        dir = FileManager.default.temporaryDirectory.appending(path: "VoiceRecorderTests-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: dir)
    }

    func testMicAccessMapping() {
        XCTAssertEqual(MicAccess.of(.granted), .allowed)
        XCTAssertEqual(MicAccess.of(.undetermined), .ask)
        XCTAssertEqual(MicAccess.of(.denied), .denied)
    }

    func testStopsOn() {
        func interruption(_ type: AVAudioSession.InterruptionType) -> Notification {
            Notification(name: AVAudioSession.interruptionNotification, object: nil,
                         userInfo: [AVAudioSessionInterruptionTypeKey: type.rawValue])
        }
        XCTAssertTrue(RecordingStop.stops(interruption(.began)))
        XCTAssertFalse(RecordingStop.stops(interruption(.ended)))
        XCTAssertTrue(RecordingStop.stops(Notification(name: UIApplication.didEnterBackgroundNotification)))
        XCTAssertTrue(RecordingStop.stops(Notification(name: AVAudioSession.mediaServicesWereResetNotification)))
        XCTAssertEqual(Set(RecordingStop.notifications), [
            AVAudioSession.interruptionNotification,
            UIApplication.didEnterBackgroundNotification,
            AVAudioSession.mediaServicesWereResetNotification,
        ])
    }

    func testFakeEngineWritesPlayableFile() async throws {
        let clock = Clock(Date(timeIntervalSince1970: 1000))
        let engine = FakeMicEngine { clock.now }
        let url = dir.appending(path: "fake.m4a")
        try await engine.start(to: url)
        let first = engine.level()
        XCTAssertEqual(engine.level(), (first + 1) % 16)
        clock.now += 2
        XCTAssertEqual(engine.elapsedMs, 2000)
        let written = try XCTUnwrap(engine.stop())
        XCTAssertEqual(written, url)
        let voice = try await VoicePreparer.prepare(written, into: dir)
        XCTAssertTrue((1950...2050).contains(voice.durationMs), "\(voice.durationMs)")
    }

    /// The fake stopped before any time passed wrote nothing.
    func testFakeEngineStoppedAtOnceWritesNothing() async throws {
        let engine = FakeMicEngine { Date(timeIntervalSince1970: 1000) }
        let url = dir.appending(path: "empty.m4a")
        try await engine.start(to: url)
        XCTAssertNil(engine.stop())
        XCTAssertFalse(FileManager.default.fileExists(atPath: url.path))
    }

    /// F10: the engine records with the format's settings (no second
    /// definition), and they make a 24 kHz mono AAC recorder. The recorder
    /// reads its format only once prepared, which needs a session that
    /// records and an input; it is never started.
    func testRecorderSettingsAreTheFormat() throws {
        let engine = AudioRecorderEngine(focus: AudioFocus { _ in }, onPreempted: {})
        XCTAssertTrue(NSDictionary(dictionary: engine.settings).isEqual(to: VoiceFormat.recorderSettings))

        let session = AVAudioSession.sharedInstance()
        try session.setCategory(.playAndRecord)
        try session.setActive(true)
        defer {
            try? session.setActive(false)
            try? session.setCategory(.ambient)
        }
        guard session.isInputAvailable else { throw XCTSkip("no audio input on this host") }
        let recorder = try AVAudioRecorder(url: dir.appending(path: "tmp.m4a"), settings: VoiceFormat.recorderSettings)
        XCTAssertTrue(recorder.prepareToRecord())
        XCTAssertFalse(recorder.isRecording)
        XCTAssertEqual(recorder.format.sampleRate, 24_000)
        XCTAssertEqual(recorder.format.channelCount, 1)
        XCTAssertEqual(recorder.settings[AVFormatIDKey] as? UInt32, kAudioFormatMPEG4AAC)
    }

    /// F5: the recorder starts only once the session has `.recording`. The
    /// fake session change waits on the focus's queue until the test lets
    /// it through, as the real one may take a moment; without the wait for
    /// `activated()` the recorder would record while the gate is shut.
    func testStartsOnlyOnceActivated() async throws {
        let gate = DispatchSemaphore(value: 0)
        defer { gate.signal() }
        let session = SessionState()
        let focus = AudioFocus { role in
            AudioFocus.queue.async {
                gate.wait()
                session.set(role)
            }
        }
        var made: FakeRecorder?
        let engine = AudioRecorderEngine(focus: focus, onPreempted: {}) { url, settings in
            let recorder = try FakeRecorder(url: url, settings: settings, session: session)
            made = recorder
            return recorder
        }
        let started = Task { try await engine.start(to: self.dir.appending(path: "rec.m4a")) }
        try await waitUntil { focus.holder == .recording }
        // Taken, not yet applied: nothing records.
        XCTAssertEqual(made?.recordCalls ?? 0, 0)
        XCTAssertNil(session.role)
        gate.signal()
        try await started.value
        let recorder = try XCTUnwrap(made)
        XCTAssertEqual(recorder.recordCalls, 1)
        XCTAssertEqual(recorder.sessionAtRecord, .recording)
        XCTAssertEqual(recorder.duration, 1800)
        XCTAssertTrue(recorder.isMeteringEnabled)
        XCTAssertTrue(recorder.preparedBeforeRecord)
    }

    /// A stop while the start waits for the session: nothing records and
    /// the focus is let go.
    func testStopDuringStartRecordsNothing() async throws {
        let gate = DispatchSemaphore(value: 0)
        defer { gate.signal() }
        let focus = AudioFocus { _ in AudioFocus.queue.async { gate.wait() } }
        var made: FakeRecorder?
        let engine = AudioRecorderEngine(focus: focus, onPreempted: {}) { url, settings in
            let recorder = try FakeRecorder(url: url, settings: settings, session: SessionState())
            made = recorder
            return recorder
        }
        let started = Task { try await engine.start(to: self.dir.appending(path: "rec.m4a")) }
        try await waitUntil { focus.holder == .recording }
        XCTAssertNil(engine.stop())
        XCTAssertNil(focus.holder)
        gate.signal()
        do {
            try await started.value
            XCTFail("a stopped start must throw")
        } catch {}
        XCTAssertNil(made)
        XCTAssertNil(focus.holder)
    }

    /// A start stopped while it waited, then a new start: the stale one
    /// throws and leaves the new one's session alone.
    func testStaleStartLeavesTheNextSession() async throws {
        let gate = DispatchSemaphore(value: 0)
        defer { gate.signal() }
        var shut = true
        let focus = AudioFocus { _ in
            guard shut else { return }
            shut = false
            AudioFocus.queue.async { gate.wait() }
        }
        var made: [FakeRecorder] = []
        let engine = AudioRecorderEngine(focus: focus, onPreempted: {}) { url, settings in
            let recorder = try FakeRecorder(url: url, settings: settings, session: SessionState())
            made.append(recorder)
            return recorder
        }
        let stale = Task { try await engine.start(to: self.dir.appending(path: "a.m4a")) }
        try await waitUntil { focus.holder == .recording }
        XCTAssertNil(engine.stop())
        let next = Task { try await engine.start(to: self.dir.appending(path: "b.m4a")) }
        try await waitUntil { focus.holder == .recording }
        gate.signal()
        do {
            try await stale.value
            XCTFail("a stopped start must throw")
        } catch {}
        try await next.value
        XCTAssertEqual(focus.holder, .recording)
        XCTAssertEqual(made.count, 1)
        XCTAssertEqual(made.first?.url.lastPathComponent, "b.m4a")
    }

    /// `record` refusing throws, and the focus is let go.
    func testStartThrowsWhenRecordFails() async throws {
        let focus = AudioFocus { _ in }
        let engine = AudioRecorderEngine(focus: focus, onPreempted: {}) { url, settings in
            let recorder = try FakeRecorder(url: url, settings: settings, session: SessionState())
            recorder.refuses = true
            return recorder
        }
        let url = dir.appending(path: "rec.m4a")
        do {
            try await engine.start(to: url)
            XCTFail("a refused record must throw")
        } catch {}
        XCTAssertNil(focus.holder)
        XCTAssertFalse(FileManager.default.fileExists(atPath: url.path), "no file is left")
    }

    /// Recording holds `.recording`; another role pre-empts it; `stop`
    /// lets it go and gives the file.
    func testFocusAndStop() async throws {
        let focus = AudioFocus { _ in }
        var preempted = 0
        let url = dir.appending(path: "rec.m4a")
        var made: FakeRecorder?
        let engine = AudioRecorderEngine(focus: focus, onPreempted: { preempted += 1 }) { url, settings in
            let recorder = try FakeRecorder(url: url, settings: settings, session: SessionState())
            made = recorder
            return recorder
        }
        try await engine.start(to: url)
        XCTAssertEqual(focus.holder, .recording)
        made?.time = 3.25
        XCTAssertEqual(engine.elapsedMs, 3250)
        made?.power = 0
        XCTAssertEqual(engine.level(), 15)
        made?.power = -160
        XCTAssertEqual(engine.level(), 0)

        _ = focus.take(.voice) {}
        XCTAssertEqual(preempted, 1)

        try Data([1, 2, 3]).write(to: url)
        XCTAssertEqual(engine.stop(), url)
        XCTAssertEqual(engine.elapsedMs, 3250)
        XCTAssertEqual(made?.stopCalls, 1)
        XCTAssertEqual(focus.holder, .voice, "a stale token lets nothing go")
    }

    /// The safety net (fix 1): an engine that goes while recording stops
    /// its recorder and lets the session go.
    func testDeinitStopsAndLetsGo() async throws {
        let focus = AudioFocus { _ in }
        var made: FakeRecorder?
        var engine: AudioRecorderEngine? = AudioRecorderEngine(focus: focus, onPreempted: {}) { url, settings in
            let recorder = try FakeRecorder(url: url, settings: settings, session: SessionState())
            made = recorder
            return recorder
        }
        try await engine?.start(to: dir.appending(path: "rec.m4a"))
        XCTAssertEqual(focus.holder, .recording)
        weak let gone = engine
        engine = nil
        XCTAssertNil(gone)
        XCTAssertEqual(made?.stopCalls, 1)
        XCTAssertNil(focus.holder)
    }

    /// Nothing written: `stop` gives nil and lets the focus go.
    func testStopWithoutFileIsNil() async throws {
        let focus = AudioFocus { _ in }
        let engine = AudioRecorderEngine(focus: focus, onPreempted: {}) { url, settings in
            try FakeRecorder(url: url, settings: settings, session: SessionState())
        }
        let url = dir.appending(path: "rec.m4a")
        try await engine.start(to: url)
        // The recorder made the file and wrote nothing in it (T5).
        FileManager.default.createFile(atPath: url.path, contents: Data())
        XCTAssertNil(engine.stop())
        XCTAssertNil(focus.holder)
        XCTAssertFalse(FileManager.default.fileExists(atPath: url.path), "the empty file goes")
    }

    /// T5: another role takes the session while the start waits for it:
    /// the start throws, records nothing, and the other role keeps it.
    func testPreemptedDuringStartRecordsNothing() async throws {
        let gate = DispatchSemaphore(value: 0)
        defer { gate.signal() }
        var shut = true
        let focus = AudioFocus { _ in
            guard shut else { return }
            shut = false
            AudioFocus.queue.async { gate.wait() }
        }
        var preempted = 0
        var made: FakeRecorder?
        let engine = AudioRecorderEngine(focus: focus, onPreempted: { preempted += 1 }) { url, settings in
            let recorder = try FakeRecorder(url: url, settings: settings, session: SessionState())
            made = recorder
            return recorder
        }
        let started = Task { try await engine.start(to: self.dir.appending(path: "rec.m4a")) }
        try await waitUntil { focus.holder == .recording }
        _ = focus.take(.voice) {}
        XCTAssertEqual(preempted, 1)
        gate.signal()
        do {
            try await started.value
            XCTFail("a pre-empted start must throw")
        } catch {
            XCTAssertEqual(error as? VoiceRecorderError, .stopped)
        }
        XCTAssertNil(made)
        XCTAssertEqual(focus.holder, .voice)
    }

    /// T5: a `didFinish` while the recorder still records is not its end.
    func testFinishWhileRecordingIsIgnored() async throws {
        var made: FakeRecorder?
        let engine = AudioRecorderEngine(focus: AudioFocus { _ in }, onPreempted: {}) { url, settings in
            let recorder = try FakeRecorder(url: url, settings: settings, session: SessionState())
            made = recorder
            return recorder
        }
        try await engine.start(to: dir.appending(path: "rec.m4a"))
        let ignored = expectation(description: "ignored")
        ignored.isInverted = true
        engine.onFinished = { ignored.fulfill() }
        let recorder = try XCTUnwrap(made)
        recorder.active = true
        engine.audioRecorderDidFinishRecording(recorder, successfully: true)
        await fulfillment(of: [ignored], timeout: 0.5)
    }

    /// F7b: the recorder finishing by itself (the 30-min cap) calls
    /// `onFinished` after a hop to the main actor.
    func testFinishingByItselfCallsOnFinished() async throws {
        var made: FakeRecorder?
        let engine = AudioRecorderEngine(focus: AudioFocus { _ in }, onPreempted: {}) { url, settings in
            let recorder = try FakeRecorder(url: url, settings: settings, session: SessionState())
            made = recorder
            return recorder
        }
        try await engine.start(to: dir.appending(path: "rec.m4a"))
        let finished = expectation(description: "finished")
        engine.onFinished = { finished.fulfill() }
        let recorder = try XCTUnwrap(made)
        recorder.active = false
        engine.audioRecorderDidFinishRecording(recorder, successfully: true)
        await fulfillment(of: [finished], timeout: 2)
        XCTAssertEqual(engine.elapsedMs, VoiceFormat.maxDurationMs)
    }

    /// An encoding error ends the recording without reaching the cap: the
    /// length is not 30:00. A new start shows nothing of the previous one.
    func testErrorFinishIsNotTheCap() async throws {
        var made: FakeRecorder?
        let engine = AudioRecorderEngine(focus: AudioFocus { _ in }, onPreempted: {}) { url, settings in
            let recorder = try FakeRecorder(url: url, settings: settings, session: SessionState())
            made = recorder
            return recorder
        }
        try await engine.start(to: dir.appending(path: "rec.m4a"))
        let finished = expectation(description: "finished")
        engine.onFinished = { finished.fulfill() }
        let recorder = try XCTUnwrap(made)
        recorder.time = 4
        engine.audioRecorderEncodeErrorDidOccur(recorder, error: nil)
        await fulfillment(of: [finished], timeout: 2)
        XCTAssertEqual(engine.elapsedMs, 4000)
        _ = engine.stop()
        XCTAssertEqual(engine.elapsedMs, 4000)
        try await engine.start(to: dir.appending(path: "next.m4a"))
        XCTAssertEqual(engine.elapsedMs, 0)
    }

    /// `didFinish` after our own `stop`, or from a recorder that is no
    /// longer current, is ignored.
    func testFinishAfterOwnStopIsIgnored() async throws {
        var made: [FakeRecorder] = []
        let engine = AudioRecorderEngine(focus: AudioFocus { _ in }, onPreempted: {}) { url, settings in
            let recorder = try FakeRecorder(url: url, settings: settings, session: SessionState())
            made.append(recorder)
            return recorder
        }
        let ignored = expectation(description: "ignored")
        ignored.isInverted = true
        engine.onFinished = { ignored.fulfill() }
        try await engine.start(to: dir.appending(path: "a.m4a"))
        _ = engine.stop()
        engine.audioRecorderDidFinishRecording(made[0], successfully: true)
        try await engine.start(to: dir.appending(path: "b.m4a"))
        // The first recorder, late: not the current one.
        engine.audioRecorderDidFinishRecording(made[0], successfully: true)
        await fulfillment(of: [ignored], timeout: 0.5)
    }

    // MARK: Helpers

    private func waitUntil(_ condition: () -> Bool) async throws {
        for _ in 0..<1000 where !condition() { await Task.yield() }
        XCTAssertTrue(condition(), "condition never met")
    }
}

/// A clock the test moves.
@MainActor
private final class Clock {
    var now: Date
    init(_ now: Date) { self.now = now }
}

/// The role the fake session has applied, written on the focus's queue.
private final class SessionState: @unchecked Sendable {
    private let lock = NSLock()
    private var applied: AudioFocus.Role?

    var role: AudioFocus.Role? { lock.withLock { applied } }
    func set(_ role: AudioFocus.Role?) { lock.withLock { applied = role } }
}

/// An `AVAudioRecorder` that records nothing: it notes what it was asked
/// and the session's role when `record` came.
/// Main actor use only, as the engine.
private final class FakeRecorder: AVAudioRecorder, @unchecked Sendable {
    private let session: SessionState
    var refuses = false
    var active = false
    var time: TimeInterval = 0
    var power: Float = -160
    private(set) var recordCalls = 0
    private(set) var stopCalls = 0
    private(set) var duration: TimeInterval?
    private(set) var sessionAtRecord: AudioFocus.Role?
    private(set) var preparedBeforeRecord = false
    private var prepared = false

    init(url: URL, settings: [String: Any], session: SessionState) throws {
        self.session = session
        try super.init(url: url, settings: settings)
    }

    override func prepareToRecord() -> Bool {
        prepared = true
        // As the real one: the file exists once prepared.
        FileManager.default.createFile(atPath: url.path, contents: nil)
        return true
    }

    override func record(forDuration duration: TimeInterval) -> Bool {
        recordCalls += 1
        self.duration = duration
        sessionAtRecord = session.role
        preparedBeforeRecord = prepared
        guard !refuses else { return false }
        active = true
        return true
    }

    override func stop() {
        stopCalls += 1
        active = false
        time = 0
    }

    override var isRecording: Bool { active }
    override var currentTime: TimeInterval { time }
    override func updateMeters() {}
    override func averagePower(forChannel channelNumber: Int) -> Float { power }
}
