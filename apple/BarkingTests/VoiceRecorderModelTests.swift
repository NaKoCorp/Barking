import AVFoundation
import BarkingKit
import XCTest
@testable import Barking

/// The recording state machine (plan Task 6).
@MainActor
final class VoiceRecorderModelTests: XCTestCase {
    private var root: URL!
    private var scratch: URL!
    private var draftDir: URL!
    private var engine: ModelFakeEngine!
    private var center: NotificationCenter!
    private var sent: [VoiceDraft] = []
    private var sendResult = true
    private var idle: [Bool] = []
    private var access: MicAccess = .allowed
    private var requests = 0
    private var hintGate: HintGate!
    /// When set, `send` waits on it.
    private var sendGate: HintGate?
    private var haptics: [Haptic] = []

    override func setUp() async throws {
        root = FileManager.default.temporaryDirectory.appending(path: "VoiceRecorderModelTests-\(UUID().uuidString)")
        scratch = root.appending(path: "scratch")
        draftDir = root.appending(path: "drafts")
        for url in [scratch!, draftDir!] {
            try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        }
        engine = ModelFakeEngine()
        center = NotificationCenter()
        sent = []
        sendResult = true
        idle = []
        access = .allowed
        requests = 0
        hintGate = HintGate()
        sendGate = nil
        haptics = []
    }

    override func tearDown() async throws {
        hintGate.open()
        sendGate?.open()
        try? FileManager.default.removeItem(at: root)
    }

    private func makeModel(contact: String = "alice", drafts: VoiceDraftStore? = nil) -> VoiceRecorderModel {
        let dir = draftDir!, scratchDir = scratch!, gate = hintGate!
        return VoiceRecorderModel(
            contact: contact, engine: engine, drafts: drafts ?? VoiceDraftStore(dir: { dir }),
            access: { [unowned self] in self.access },
            request: { [unowned self] in
                self.requests += 1
                self.access = .allowed
                return true
            },
            scratch: { scratchDir },
            send: { [unowned self] draft in
                self.sent.append(draft)
                if let wait = self.sendGate { await wait.wait() }
                return self.sendResult
            },
            notifications: center,
            idleTimer: { [unowned self] in self.idle.append($0) },
            sleep: { _ in await gate.wait() },
            haptic: { [unowned self] in self.haptics.append($0) })
    }

    private var scratchFiles: [String] {
        (try? FileManager.default.contentsOfDirectory(atPath: scratch.path)) ?? []
    }

    private var draftFiles: [String] {
        (try? FileManager.default.contentsOfDirectory(atPath: draftDir.path)) ?? []
    }

    private func waitUntil(_ condition: () -> Bool) async throws {
        for _ in 0..<1000 where !condition() { await Task.yield() }
        XCTAssertTrue(condition(), "condition never met")
    }

    // MARK: Hold

    func testHoldAndReleaseSends() async throws {
        let model = makeModel()
        await model.pressBegan()
        XCTAssertEqual(model.phase, .holding)
        engine.ms = 2000
        model.pressEnded()
        XCTAssertEqual(model.phase, .idle)
        try await waitUntil { sent.count == 1 && draftFiles.isEmpty }
        XCTAssertEqual(sent.first?.durationMs, 2000)
        XCTAssertEqual(sent.first?.contact, "alice")
        XCTAssertEqual(model.phase, .idle)
        XCTAssertTrue(draftFiles.isEmpty, "no draft left")
        XCTAssertTrue(scratchFiles.isEmpty)
    }

    func testShortPressSendsNothingAndHints() async throws {
        let model = makeModel()
        await model.pressBegan()
        engine.ms = 300
        model.pressEnded()
        XCTAssertTrue(model.hintShown)
        XCTAssertEqual(model.phase, .idle)
        hintGate.open()
        try await waitUntil { !model.hintShown }
        XCTAssertTrue(sent.isEmpty)
        XCTAssertTrue(scratchFiles.isEmpty)
        XCTAssertTrue(draftFiles.isEmpty)
    }

    /// Both ways a start may end once released: it returns (a fake that
    /// ignores the stop), or it throws `.stopped` as the real engine does.
    func testReleaseDuringStartIsShortPress() async throws {
        for throwing in [false, true] {
            engine = ModelFakeEngine()
            engine.stopThrowsStart = throwing
            let model = makeModel()
            engine.suspendStart = true
            let pressing = Task { await model.pressBegan() }
            try await waitUntil { engine.waiting }
            model.pressEnded()
            engine.resume()
            await pressing.value
            XCTAssertEqual(engine.threwStopped, throwing)
            XCTAssertEqual(model.phase, .idle)
            XCTAssertTrue(model.hintShown)
            XCTAssertNil(model.notice)
            XCTAssertTrue(sent.isEmpty)
            XCTAssertTrue(scratchFiles.isEmpty)
            XCTAssertTrue(idle.isEmpty, "never recorded")
            XCTAssertFalse(haptics.contains(.voiceStart))
        }
    }

    func testCancelDragDuringStart() async throws {
        for throwing in [false, true] {
            engine = ModelFakeEngine()
            engine.stopThrowsStart = throwing
            haptics = []
            let model = makeModel()
            engine.suspendStart = true
            let pressing = Task { await model.pressBegan() }
            try await waitUntil { engine.waiting }
            model.dragChanged(CGSize(width: -130, height: 0))
            engine.resume()
            await pressing.value
            XCTAssertEqual(engine.threwStopped, throwing)
            XCTAssertEqual(model.phase, .idle)
            XCTAssertFalse(model.hintShown)
            XCTAssertNil(model.notice)
            XCTAssertTrue(scratchFiles.isEmpty)
            XCTAssertEqual(haptics, [.voiceCancel])
        }
    }

    /// A new start hides the hint of an earlier short press.
    func testStartClearsHint() async throws {
        let model = makeModel()
        await model.pressBegan()
        engine.ms = 100
        model.pressEnded()
        XCTAssertTrue(model.hintShown)
        await model.pressBegan()
        XCTAssertFalse(model.hintShown)
        XCTAssertEqual(model.phase, .holding)
    }

    /// A second press while the microphone prompt is up asks nothing more.
    func testSecondPressDuringAskDoesNotAskAgain() async throws {
        access = .ask
        let asked = HintGate()
        var calls = 0
        let dir = draftDir!, scratchDir = scratch!
        let model = VoiceRecorderModel(
            contact: "alice", engine: engine, drafts: VoiceDraftStore(dir: { dir }),
            access: { .ask },
            request: {
                calls += 1
                await asked.wait()
                return true
            },
            scratch: { scratchDir }, send: { _ in true }, notifications: center,
            idleTimer: { _ in }, sleep: { _ in }, haptic: { _ in })
        let first = Task { await model.pressBegan() }
        try await waitUntil { calls == 1 }
        await model.pressBegan()
        await model.toggle()
        asked.open()
        await first.value
        XCTAssertEqual(calls, 1)
        XCTAssertEqual(engine.starts, 0)
    }

    func testStartFailureNotice() async throws {
        let model = makeModel()
        engine.startError = VoiceRecorderError.refused
        await model.pressBegan()
        XCTAssertEqual(model.phase, .idle)
        XCTAssertEqual(model.notice, .notRecorded)
        XCTAssertTrue(scratchFiles.isEmpty, "no file left")
        XCTAssertTrue(idle.isEmpty)
        // The next start clears it.
        engine.startError = nil
        await model.pressBegan()
        XCTAssertNil(model.notice)
        XCTAssertEqual(model.phase, .holding)
    }

    /// Controller carry (Task 5 review): the engine calls `onPreempted`
    /// inside `start` and then throws `.stopped`. One event: one notice, one
    /// return to idle, no draft, no second stop into review.
    func testPreemptedStartIsOneEvent() async throws {
        let model = makeModel()
        engine.duringStart = { model.interrupted() }
        engine.startError = VoiceRecorderError.stopped
        await model.pressBegan()
        XCTAssertEqual(model.phase, .idle)
        XCTAssertEqual(model.notice, .notRecorded)
        XCTAssertEqual(engine.starts, 1)
        XCTAssertTrue(scratchFiles.isEmpty)
        XCTAssertTrue(draftFiles.isEmpty)
        XCTAssertTrue(idle.isEmpty)
        XCTAssertTrue(sent.isEmpty)
    }

    /// Controller carry: never a second `start` without a `stop`.
    func testNoSecondStartWhileRecording() async throws {
        let model = makeModel()
        await model.pressBegan()
        await model.pressBegan()
        await model.toggle()
        XCTAssertEqual(engine.starts, 1)
        engine.suspendStart = true
        model.dragChanged(CGSize(width: -130, height: 0))
        let again = Task { await model.pressBegan() }
        try await waitUntil { engine.waiting }
        await model.pressBegan()
        engine.resume()
        await again.value
        XCTAssertEqual(engine.starts, 2)
        XCTAssertFalse(engine.startedWhileRecording)
    }

    func testIdleTimerHeldWhileRecording() async throws {
        let model = makeModel()
        await model.pressBegan()
        XCTAssertEqual(idle, [true])
        model.dragChanged(CGSize(width: 0, height: -70))
        XCTAssertEqual(model.phase, .locked)
        XCTAssertEqual(idle.last, true)
        engine.ms = 1000
        model.stopToReview()
        XCTAssertEqual(idle, [true, false])

        idle = []
        model.deleteDraft()
        await model.pressBegan()
        model.dragChanged(CGSize(width: -130, height: 0))
        XCTAssertEqual(idle, [true, false])

        idle = []
        await model.pressBegan()
        engine.ms = 1000
        model.pressEnded()
        XCTAssertEqual(idle, [true, false])
    }

    func testRepeatedShortPressesLeaveNoFile() async throws {
        let model = makeModel()
        for _ in 0..<3 {
            await model.pressBegan()
            engine.ms = 200
            model.pressEnded()
        }
        XCTAssertEqual(engine.starts, 3)
        XCTAssertEqual(Set(engine.urls).count, 3, "each recording has its own file")
        XCTAssertTrue(scratchFiles.isEmpty)
        XCTAssertTrue(sent.isEmpty)
    }

    func testSlideLeftCancels() async throws {
        let model = makeModel()
        await model.pressBegan()
        engine.ms = 2000
        model.dragChanged(CGSize(width: -60, height: 0))
        XCTAssertEqual(model.cancelOffset, -60)
        model.dragChanged(CGSize(width: -130, height: 0))
        XCTAssertEqual(model.phase, .idle)
        XCTAssertEqual(model.cancelOffset, 0)
        XCTAssertTrue(scratchFiles.isEmpty)
        model.pressEnded()
        XCTAssertEqual(model.phase, .idle)
        XCTAssertFalse(model.hintShown)
        await Task.yield()
        XCTAssertTrue(sent.isEmpty)
    }

    func testSlideUpLocks() async throws {
        let model = makeModel()
        await model.pressBegan()
        model.dragChanged(CGSize(width: 0, height: -70))
        XCTAssertEqual(model.phase, .locked)
        model.pressEnded()
        XCTAssertEqual(model.phase, .locked)
        // Once locked, sliding no longer cancels.
        model.dragChanged(CGSize(width: -200, height: 0))
        XCTAssertEqual(model.phase, .locked)
        engine.ms = 1500
        model.stopToReview()
        guard case .review(let draft) = model.phase else { return XCTFail("\(model.phase)") }
        XCTAssertEqual(draft.durationMs, 1500)
        XCTAssertEqual(model.elapsedMs, 1500)
        XCTAssertTrue(FileManager.default.fileExists(atPath: draft.file.path))
        model.deleteDraft()
        XCTAssertEqual(model.phase, .idle)
        XCTAssertNil(VoiceDraftStore(dir: { self.draftDir }).draft(for: "alice"))
        XCTAssertTrue(draftFiles.isEmpty)
        XCTAssertTrue(sent.isEmpty)
    }

    func testLeftWinsOverUp() async throws {
        let model = makeModel()
        await model.pressBegan()
        engine.ms = 2000
        model.dragChanged(CGSize(width: -130, height: -70))
        XCTAssertEqual(model.phase, .idle)
        XCTAssertTrue(scratchFiles.isEmpty)
        model.pressEnded()
        await Task.yield()
        XCTAssertTrue(sent.isEmpty)
    }

    func testLockedSendNow() async throws {
        let model = makeModel()
        await model.pressBegan()
        model.dragChanged(CGSize(width: 0, height: -70))
        engine.ms = 4000
        model.sendNow()
        XCTAssertEqual(model.phase, .idle)
        // A second tap finds nothing to send.
        model.sendNow()
        try await waitUntil { sent.count == 1 && draftFiles.isEmpty }
        XCTAssertEqual(sent.first?.durationMs, 4000)
        await Task.yield()
        XCTAssertEqual(sent.count, 1)
    }

    func testVoiceOverToggle() async throws {
        let model = makeModel()
        await model.toggle()
        XCTAssertEqual(model.phase, .locked)
        XCTAssertEqual(idle, [true])
        engine.ms = 3000
        await model.toggle()
        guard case .review(let draft) = model.phase else { return XCTFail("\(model.phase)") }
        XCTAssertEqual(draft.durationMs, 3000)
        model.sendNow()
        try await waitUntil { sent.count == 1 && draftFiles.isEmpty }
        XCTAssertEqual(sent.first, draft)
        XCTAssertEqual(model.phase, .idle)
    }

    func testMeterKeepsTheLastLevels() async throws {
        let model = makeModel()
        await model.pressBegan()
        engine.ms = 700
        for _ in 0..<60 { model.sample() }
        XCTAssertEqual(model.levels.count, VoiceRecorderModel.levelCount)
        XCTAssertEqual(model.elapsedMs, 700)
    }

    func testDeleteWhileLockedDiscards() async throws {
        let model = makeModel()
        await model.toggle()
        engine.ms = 4000
        model.deleteDraft()
        XCTAssertEqual(model.phase, .idle)
        XCTAssertEqual(haptics, [.voiceStart, .voiceCancel])
        XCTAssertEqual(idle, [true, false])
        XCTAssertTrue(scratchFiles.isEmpty)
        XCTAssertTrue(draftFiles.isEmpty)
        await Task.yield()
        XCTAssertTrue(sent.isEmpty)
    }

    /// Under 0.5 s, whatever stops it, a recording leaves no draft and no file.
    func testShortStopsLeaveNoDraft() async throws {
        let model = makeModel()
        await model.pressBegan()
        engine.ms = 200
        model.interrupted()
        XCTAssertEqual(model.phase, .idle)
        XCTAssertFalse(model.hintShown, "the hint is for a release only")

        await model.toggle()
        engine.ms = 300
        await model.toggle()
        XCTAssertEqual(model.phase, .idle)
        XCTAssertTrue(scratchFiles.isEmpty)
        XCTAssertTrue(draftFiles.isEmpty)
        XCTAssertEqual(idle, [true, false, true, false])
    }

    // MARK: A draft being sent

    /// Review finding 1a: a second recording saved while the first is being
    /// sent leaves the first on disk; refused, it comes back once the
    /// second is out of the way.
    func testSecondRecordingKeepsDraftInFlight() async throws {
        let gate = HintGate()
        sendGate = gate
        sendResult = false
        let model = makeModel()
        await model.pressBegan()
        engine.ms = 2000
        model.pressEnded()
        try await waitUntil { sent.count == 1 }
        let first = try XCTUnwrap(sent.first)

        await model.toggle()
        engine.ms = 3000
        model.stopToReview()
        guard case .review(let second) = model.phase else { return XCTFail("\(model.phase)") }
        XCTAssertTrue(FileManager.default.fileExists(atPath: first.file.path), "the draft being sent stays")

        gate.open()
        for _ in 0..<50 { await Task.yield() }
        XCTAssertEqual(model.phase, .review(second), "the draft on screen stays")
        XCTAssertTrue(FileManager.default.fileExists(atPath: first.file.path), "refused, it is kept")

        model.deleteDraft()
        XCTAssertEqual(model.phase, .review(first))
        XCTAssertFalse(FileManager.default.fileExists(atPath: second.file.path))
    }

    /// Refused while nothing else is on screen: back in review at once.
    func testRefusedDraftComesBack() async throws {
        sendResult = false
        let model = makeModel()
        await model.pressBegan()
        engine.ms = 2000
        model.pressEnded()
        try await waitUntil { model.phase != .idle }
        XCTAssertEqual(model.phase, .review(try XCTUnwrap(sent.first)))
    }

    /// Review finding 1b: `restoreDraft` while the draft is being sent does
    /// not bring it back, so it cannot be sent twice.
    func testRestoreDuringSendSkipsDraftInFlight() async throws {
        let gate = HintGate()
        sendGate = gate
        let model = makeModel()
        await model.pressBegan()
        engine.ms = 2000
        model.pressEnded()
        try await waitUntil { sent.count == 1 }
        model.restoreDraft()
        XCTAssertEqual(model.phase, .idle)
        model.sendNow()
        gate.open()
        try await waitUntil { draftFiles.isEmpty }
        XCTAssertEqual(sent.count, 1)
        XCTAssertEqual(model.phase, .idle)
    }

    /// Final review I1: the conversation opened again (a second model on
    /// the app's one store) while a voice is being sent neither shows that
    /// draft (a second send) nor deletes it with a new recording; refused,
    /// it comes back on either screen.
    func testSecondScreenSharesDraftsInFlight() async throws {
        let dir = draftDir!
        let store = VoiceDraftStore(dir: { dir })
        let gate = HintGate()
        sendGate = gate
        sendResult = false
        var first: VoiceRecorderModel? = makeModel(drafts: store)
        await first?.pressBegan()
        engine.ms = 2000
        first?.pressEnded()
        try await waitUntil { sent.count == 1 }
        let a = try XCTUnwrap(sent.first)
        // The first screen goes; the conversation opens again.
        first?.leave()
        first = nil

        let second = makeModel(drafts: store)
        second.restoreDraft()
        XCTAssertEqual(second.phase, .idle, "the draft in flight is not shown again")
        await second.toggle()
        engine.ms = 3000
        second.stopToReview()
        guard case .review(let b) = second.phase else { return XCTFail("\(second.phase)") }
        XCTAssertNotEqual(b.id, a.id)
        XCTAssertTrue(FileManager.default.fileExists(atPath: a.file.path), "a new recording keeps the draft in flight")

        let refusals = store.refusals
        gate.open()
        try await waitUntil { store.refusals > refusals }
        XCTAssertTrue(FileManager.default.fileExists(atPath: a.file.path), "refused, it is kept")
        XCTAssertEqual(second.phase, .review(b), "the draft on screen stays")
        second.deleteDraft()
        XCTAssertEqual(second.phase, .review(a), "the refused draft comes back on the other screen")

        // Or on a screen opened afresh.
        second.leave()
        let third = makeModel(drafts: store)
        XCTAssertEqual(third.restoreDraftResult(), a)
        XCTAssertEqual(sent.count, 1, "sent once")
    }

    /// Final review 3: the notice is worded in the screen's language.
    func testNoticeWordedInLocale() throws {
        let fr = Locale(identifier: "fr")
        XCTAssertEqual(VoiceRecorderModel.Notice.notRecorded.text(bundle: .strings(for: fr), locale: fr),
                       "Impossible d’enregistrer le message vocal")
        let en = Locale(identifier: "en")
        XCTAssertEqual(VoiceRecorderModel.Notice.notRecorded.text(bundle: .strings(for: en), locale: en),
                       "Couldn’t record the voice message")
    }

    /// T6: a draft refused while a recording was on screen comes back at
    /// once when that recording is discarded or too short.
    func testRefusedDraftReturnsAfterDiscardOrShortStop() async throws {
        for ending in ["cancel", "short"] {
            let gate = HintGate()
            sendGate = gate
            sendResult = false
            sent = []
            let dir = draftDir!
            let store = VoiceDraftStore(dir: { dir })
            let model = makeModel(drafts: store)
            await model.pressBegan()
            engine.ms = 2000
            model.pressEnded()
            try await waitUntil { sent.count == 1 }
            let refused = try XCTUnwrap(sent.first)
            await model.pressBegan()
            XCTAssertEqual(model.phase, .holding)
            let refusals = store.refusals
            gate.open()
            try await waitUntil { store.refusals > refusals }
            XCTAssertEqual(model.phase, .holding, "the recording on screen stays")
            if ending == "cancel" {
                model.dragChanged(CGSize(width: -200, height: 0))
            } else {
                engine.ms = 300
                model.pressEnded()
            }
            XCTAssertEqual(model.phase, .review(refused), ending)
            store.remove(refused.id)
            model.deleteDraft()
        }
    }

    // MARK: Stopped by something else

    func testInterruptionWhileHoldingKeepsDraft() async throws {
        let model = makeModel()
        await model.pressBegan()
        engine.ms = 3000
        center.post(name: AVAudioSession.interruptionNotification, object: nil,
                    userInfo: [AVAudioSessionInterruptionTypeKey: AVAudioSession.InterruptionType.began.rawValue])
        try await waitUntil { model.phase != .holding }
        guard case .review(let draft) = model.phase else { return XCTFail("\(model.phase)") }
        XCTAssertEqual(draft.durationMs, 3000)
        model.pressEnded()
        XCTAssertEqual(model.phase, .review(draft))
        await Task.yield()
        XCTAssertTrue(sent.isEmpty)
        XCTAssertEqual(idle, [true, false])
    }

    func testInterruptionEndingStopsNothing() async throws {
        let model = makeModel()
        await model.pressBegan()
        center.post(name: AVAudioSession.interruptionNotification, object: nil,
                    userInfo: [AVAudioSessionInterruptionTypeKey: AVAudioSession.InterruptionType.ended.rawValue])
        for _ in 0..<50 { await Task.yield() }
        XCTAssertEqual(model.phase, .holding)
    }

    func testBackgroundWhileLockedKeepsDraft() async throws {
        let model = makeModel()
        await model.toggle()
        engine.ms = 5000
        center.post(name: UIApplication.didEnterBackgroundNotification, object: nil)
        try await waitUntil { model.phase != .locked }
        guard case .review(let draft) = model.phase else { return XCTFail("\(model.phase)") }
        XCTAssertEqual(draft.durationMs, 5000)
        XCTAssertTrue(sent.isEmpty)
    }

    func testCapReachedGoesToReview() async throws {
        let model = makeModel()
        await model.pressBegan()
        engine.ms = VoiceFormat.maxDurationMs
        engine.onFinished?()
        guard case .review(let draft) = model.phase else { return XCTFail("\(model.phase)") }
        XCTAssertEqual(draft.durationMs, VoiceFormat.maxDurationMs)
        model.pressEnded()
        await Task.yield()
        XCTAssertTrue(sent.isEmpty)
        XCTAssertEqual(model.phase, .review(draft))
    }

    func testLeaveWhileLockedKeepsDraft() async throws {
        let model = makeModel()
        await model.toggle()
        engine.ms = 2500
        model.leave()
        guard case .review(let draft) = model.phase else { return XCTFail("\(model.phase)") }
        XCTAssertEqual(VoiceDraftStore(dir: { self.draftDir }).draft(for: "alice"), draft)
        XCTAssertTrue(sent.isEmpty)
        XCTAssertEqual(idle, [true, false])
    }

    // MARK: The erase

    /// An erase ends the recording and lets the microphone go before the core
    /// closes; the conversation that goes then keeps no draft.
    func testAnEraseLeavesNoRecording() async throws {
        let model = makeModel(), router = AppRouter(start: .onboarding)
        router.recorder = model
        await model.toggle()
        engine.ms = 2500
        var running: Bool?
        try await router.eraseAndRestart { _ in running = self.engine.isRecording }
        XCTAssertEqual(running, false, "recording while the data goes")
        XCTAssertEqual(model.phase, .idle)
        model.leave()
        XCTAssertEqual(draftFiles, [], "a draft after the erase")
        XCTAssertEqual(scratchFiles, [])
        XCTAssertEqual(idle, [true, false])
        await model.toggle()
        XCTAssertEqual(engine.starts, 1, "a recording after the erase")
    }

    /// The erase comes while the microphone starts.
    func testAnEraseEndsAStart() async throws {
        engine.suspendStart = true
        engine.stopThrowsStart = true
        let model = makeModel(), router = AppRouter(start: .onboarding)
        router.recorder = model
        let press = Task { await model.toggle() }
        try await waitUntil { engine.waiting }
        try await router.eraseAndRestart { _ in }
        engine.resume()
        await press.value
        XCTAssertEqual(model.phase, .idle)
        XCTAssertFalse(engine.isRecording)
        XCTAssertEqual(draftFiles + scratchFiles, [])
    }

    /// The screen went without `leave()` (fix 1): the model's deinit stops
    /// the recording into a draft and gives the idle timer back.
    func testDeinitWhileLockedKeepsDraft() async throws {
        var model: VoiceRecorderModel? = makeModel()
        await model?.toggle()
        engine.ms = 2500
        weak let gone = model
        model = nil
        XCTAssertNil(gone)
        XCTAssertEqual(VoiceDraftStore(dir: { self.draftDir }).draft(for: "alice")?.durationMs, 2500)
        XCTAssertTrue(sent.isEmpty)
        XCTAssertEqual(idle, [true, false])
    }

    /// A failure is said until the next press, or until the conversation
    /// shows again (fix 1).
    func testNoticeClearsOnReappear() async throws {
        let model = makeModel()
        engine.startError = VoiceRecorderError.refused
        await model.pressBegan()
        XCTAssertNotNil(model.notice)
        model.restoreDraft()
        XCTAssertNil(model.notice)
    }

    func testDraftSurvivesRelaunch() async throws {
        var first: VoiceRecorderModel? = makeModel()
        await first?.pressBegan()
        engine.ms = 3200
        first?.stopToReview()
        weak let gone = first
        first = nil
        XCTAssertNil(gone)

        engine = ModelFakeEngine()
        let next = makeModel()
        next.restoreDraft()
        guard case .review(let draft) = next.phase else { return XCTFail("\(next.phase)") }
        XCTAssertEqual(draft.durationMs, 3200)
        XCTAssertEqual(next.elapsedMs, 3200)
        XCTAssertTrue(FileManager.default.fileExists(atPath: draft.file.path))
        XCTAssertNil(makeModel(contact: "bob").restoreDraftResult())
    }

    // MARK: Access and send

    func testFirstPressOnlyAsks() async throws {
        access = .ask
        let model = makeModel()
        await model.pressBegan()
        XCTAssertEqual(requests, 1)
        XCTAssertEqual(model.phase, .idle)
        XCTAssertEqual(engine.starts, 0)
        await model.pressBegan()
        XCTAssertEqual(model.phase, .holding)
        XCTAssertEqual(engine.starts, 1)
    }

    func testDeniedShowsAlert() async throws {
        access = .denied
        let model = makeModel()
        await model.pressBegan()
        XCTAssertEqual(model.phase, .denied)
        XCTAssertEqual(engine.starts, 0)
        model.deniedShown()
        XCTAssertEqual(model.phase, .idle)
    }

    func testSendFailureKeepsDraft() async throws {
        sendResult = false
        let model = makeModel()
        await model.pressBegan()
        engine.ms = 2000
        model.pressEnded()
        try await waitUntil { sent.count == 1 && model.phase != .idle }
        guard case .review(let draft) = model.phase else { return XCTFail("\(model.phase)") }
        XCTAssertEqual(draft.durationMs, 2000)
        XCTAssertEqual(VoiceDraftStore(dir: { self.draftDir }).draft(for: "alice"), draft)
        XCTAssertTrue(FileManager.default.fileExists(atPath: draft.file.path))
    }
}

private extension VoiceRecorderModel {
    /// The draft `restoreDraft` brings back, nil when none.
    func restoreDraftResult() -> VoiceDraft? {
        restoreDraft()
        if case .review(let draft) = phase { return draft }
        return nil
    }
}

/// The hint's wait, which the test lets through.
private final class HintGate: @unchecked Sendable {
    private let lock = NSLock()
    private var opened = false
    private var waiters: [CheckedContinuation<Void, Never>] = []

    func wait() async {
        await withCheckedContinuation { continuation in
            let now = lock.withLock {
                if opened { return true }
                waiters.append(continuation)
                return false
            }
            if now { continuation.resume() }
        }
    }

    func open() {
        let resumed = lock.withLock {
            opened = true
            defer { waiters = [] }
            return waiters
        }
        for waiter in resumed { waiter.resume() }
    }
}

/// A microphone whose time the test sets: `start` makes the file as the
/// real recorder does, may wait for the test or throw; `stop` gives the file.
@MainActor
private final class ModelFakeEngine: VoiceRecorderEngine {
    var onFinished: (@MainActor () -> Void)?
    var ms: UInt32 = 0
    var suspendStart = false
    var startError: (any Error)?
    var duringStart: (@MainActor () -> Void)?
    /// As the real engine: a `stop` while `start` waits makes it throw
    /// `.stopped`.
    var stopThrowsStart = false
    private(set) var threwStopped = false
    private var stoppedWhileWaiting = false
    private(set) var starts = 0
    var isRecording: Bool { current != nil }
    private(set) var urls: [URL] = []
    private(set) var waiting = false
    private(set) var startedWhileRecording = false
    private var gate: CheckedContinuation<Void, Never>?
    private var current: URL?
    private var meter: UInt8 = 0

    func start(to url: URL) async throws {
        if current != nil { startedWhileRecording = true }
        starts += 1
        urls.append(url)
        ms = 0
        current = url
        FileManager.default.createFile(atPath: url.path, contents: Data([0, 1, 2, 3]))
        duringStart?()
        stoppedWhileWaiting = false
        if suspendStart {
            suspendStart = false
            waiting = true
            await withCheckedContinuation { gate = $0 }
            waiting = false
            if stoppedWhileWaiting && stopThrowsStart {
                threwStopped = true
                throw VoiceRecorderError.stopped
            }
        }
        if let startError {
            current = nil
            try? FileManager.default.removeItem(at: url)
            throw startError
        }
    }

    func resume() {
        gate?.resume()
        gate = nil
    }

    func stop() -> URL? {
        if waiting { stoppedWhileWaiting = true }
        defer { current = nil }
        guard let current, FileManager.default.fileExists(atPath: current.path) else { return nil }
        return current
    }

    var elapsedMs: UInt32 { ms }

    func level() -> UInt8 {
        defer { meter = (meter + 1) % 16 }
        return meter
    }
}
