import BarkingKit
import Foundation
import Observation
import OSLog
import UIKit

/// The composer's voice recording for one conversation (plan Task 6): hold
/// to record, slide up to lock, slide left to cancel, release to send; the
/// buttons give the same without the hold. Whatever stops a recording
/// without the user's say (an interruption, the background, the 30-min cap,
/// leaving) leaves a review draft: nothing is ever sent by itself.
@MainActor
@Observable
final class VoiceRecorderModel {
    enum Phase: Equatable {
        case idle, holding, locked, review(VoiceDraft), denied
    }

    /// What the composer says after a recording that failed, worded by the
    /// composer in the screen's language (final review 3).
    enum Notice: Equatable {
        /// "Couldn’t record the voice message".
        case notRecorded

        func text(bundle: Bundle = .main, locale: Locale = .current) -> String {
            switch self {
            case .notRecorded:
                String(localized: "Couldn’t record the voice message", bundle: bundle, locale: locale)
            }
        }
    }

    static let minimumMs: UInt32 = 500
    static let lockDistance: CGFloat = 64
    static let cancelDistance: CGFloat = 120
    static let hintSeconds = 2.0
    /// How many meter values the locked row draws.
    static let levelCount = 48

    private(set) var phase: Phase = .idle
    private(set) var elapsedMs: UInt32 = 0
    /// The last `levelCount` meter values, 0…15, oldest first.
    private(set) var levels: [UInt8] = []
    private(set) var hintShown = false
    /// The finger's x translation while holding, 0 or less.
    private(set) var cancelOffset: CGFloat = 0
    /// After a start (or a save) that failed.
    private(set) var notice: Notice?

    let contact: String

    @ObservationIgnored private let engine: VoiceRecorderEngine
    @ObservationIgnored private let drafts: VoiceDraftStore
    @ObservationIgnored private let access: () -> MicAccess
    @ObservationIgnored private let request: () async -> Bool
    @ObservationIgnored private let scratch: () throws -> URL
    @ObservationIgnored private let send: @MainActor (VoiceDraft) async -> Bool
    @ObservationIgnored private let idleTimer: @MainActor (Bool) -> Void
    @ObservationIgnored private let sleep: @Sendable (Duration) async -> Void
    @ObservationIgnored private let haptic: @MainActor (Haptic) -> Void
    @ObservationIgnored private let center: NotificationCenter
    @ObservationIgnored nonisolated(unsafe) private var observers: [any NSObjectProtocol] = []

    /// A start waiting for the session (F5), and what ended it meanwhile.
    private struct Starting {
        let locked: Bool
        var ended: Ending?
    }

    private enum Ending {
        /// Released before it recorded: a short press.
        case released
        /// Slid left, or the trash.
        case cancelled
        /// An interruption, the background, another role, leaving.
        case stopped
    }

    @ObservationIgnored private var starting: Starting?
    /// The file being recorded, while holding or locked.
    @ObservationIgnored private var recording: URL?
    @ObservationIgnored private var meter: Task<Void, Never>?
    @ObservationIgnored private var hintRun = 0
    /// The microphone prompt is up: another press asks nothing more.
    @ObservationIgnored private var asking = false
    /// Set by `abandon`.
    @ObservationIgnored private var abandoned = false

    init(contact: String, engine: VoiceRecorderEngine, drafts: VoiceDraftStore,
         access: @escaping () -> MicAccess = MicAccess.current,
         request: @escaping () async -> Bool = MicAccess.request,
         scratch: @escaping () throws -> URL = { try SharedPaths.preparing },
         send: @escaping @MainActor (VoiceDraft) async -> Bool,
         notifications: NotificationCenter = .default,
         idleTimer: @escaping @MainActor (Bool) -> Void = { UIApplication.shared.isIdleTimerDisabled = $0 },
         sleep: @escaping @Sendable (Duration) async -> Void = { try? await Task.sleep(for: $0) },
         haptic: @escaping @MainActor (Haptic) -> Void = { $0.play() }) {
        self.contact = contact
        self.engine = engine
        self.drafts = drafts
        self.access = access
        self.request = request
        self.scratch = scratch
        self.send = send
        self.idleTimer = idleTimer
        self.sleep = sleep
        self.haptic = haptic
        self.center = notifications
        engine.onFinished = { [weak self] in self?.interrupted() }
        // F7d: parsed on `.main` into a Bool, then on the main actor.
        observers = RecordingStop.notifications.map { name in
            notifications.addObserver(forName: name, object: nil, queue: .main) { [weak self] note in
                let stops = RecordingStop.stops(note)
                guard stops else { return }
                MainActor.assumeIsolated { self?.interrupted() }
            }
        }
    }

    /// The safety net when the screen went without `leave()`: a recording
    /// still open stops into a review draft, the microphone and the idle
    /// timer let go.
    isolated deinit {
        for observer in observers { center.removeObserver(observer) }
        leave()
    }

    // MARK: Gesture

    /// Touch-down on the microphone.
    func pressBegan() async {
        guard phase == .idle, starting == nil else { return }
        // An earlier failure is said until the next try.
        notice = nil
        switch access() {
        case .ask:
            // The system prompt is the explanation; this press records nothing.
            await ask()
        case .denied:
            phase = .denied
        case .allowed:
            await start(locked: false)
        }
    }

    /// The finger moved by `translation` since touch-down. Left beyond
    /// `cancelDistance` cancels; then up beyond `lockDistance` locks.
    func dragChanged(_ translation: CGSize) {
        let left = -translation.width > Self.cancelDistance
        if var waiting = starting, waiting.ended == nil, !waiting.locked {
            guard left else { return }
            waiting.ended = .cancelled
            starting = waiting
            _ = engine.stop()
            haptic(.voiceCancel)
            return
        }
        guard phase == .holding else { return }
        if left {
            discard()
            haptic(.voiceCancel)
            return
        }
        cancelOffset = min(0, translation.width)
        if -translation.height > Self.lockDistance {
            cancelOffset = 0
            phase = .locked
            haptic(.voiceLock)
        }
    }

    /// The finger lifted: a short hold is discarded with the hint, a longer
    /// one is sent; a locked recording goes on.
    func pressEnded() {
        if var waiting = starting, waiting.ended == nil, !waiting.locked {
            waiting.ended = .released
            starting = waiting
            _ = engine.stop()
            showHint()
            return
        }
        guard phase == .holding else { return }
        guard duration() >= Self.minimumMs else {
            discard()
            showHint()
            return
        }
        guard let draft = finish() else { return }
        deliver(draft)
    }

    // MARK: Buttons

    /// The assistive path: idle starts as locked, locked stops to review.
    func toggle() async {
        switch phase {
        case .idle:
            guard starting == nil else { return }
            notice = nil
            switch access() {
            case .ask: await ask()
            case .denied: phase = .denied
            case .allowed: await start(locked: true)
            }
        case .locked:
            stopToReview()
        default:
            return
        }
    }

    private func ask() async {
        guard !asking else { return }
        asking = true
        _ = await request()
        asking = false
    }

    func stopToReview() {
        guard phase == .holding || phase == .locked else { return }
        guard let draft = finish() else { return }
        phase = .review(draft)
    }

    /// Locked: stops and sends at once. Review: sends the draft.
    func sendNow() {
        switch phase {
        case .locked:
            guard let draft = finish() else { return }
            deliver(draft)
        case .review(let draft):
            deliver(draft)
        default:
            return
        }
    }

    /// Review: deletes the draft. Locked: the trash discards the recording.
    func deleteDraft() {
        switch phase {
        case .review(let draft):
            drafts.remove(draft.id)
            phase = .idle
            elapsedMs = 0
            // A draft whose send was refused meanwhile comes back.
            restoreDraft()
        case .locked:
            discard()
            haptic(.voiceCancel)
        default:
            return
        }
    }

    /// The denied alert was shown.
    func deniedShown() {
        guard phase == .denied else { return }
        phase = .idle
    }

    // MARK: Lifecycle

    /// On appear: the contact's draft comes back in review.
    func restoreDraft() {
        // Back on screen: an earlier failure is no longer news.
        if phase == .idle, starting == nil { notice = nil }
        // The store's, app-wide: a draft another screen of this contact
        // is sending stays out of sight (final review I1).
        guard !abandoned, phase == .idle, starting == nil,
              let draft = drafts.restore(for: contact)
        else { return }
        phase = .review(draft)
        elapsedMs = draft.durationMs
    }

    /// The conversation goes: a recording stops into a review draft.
    func leave() {
        // A start in flight records nothing, and no notice for a screen
        // that is gone.
        if var waiting = starting, waiting.ended == nil {
            waiting.ended = .cancelled
            starting = waiting
            _ = engine.stop()
            return
        }
        stopToReview()
    }

    /// The data is being erased: a recording ends and is deleted, never a
    /// draft (it would be written after the erase), and none starts again.
    func abandon() {
        abandoned = true
        if var waiting = starting {
            waiting.ended = .cancelled
            starting = waiting
            _ = engine.stop()
        } else if recording != nil {
            discard()
        }
        phase = .idle
    }

    /// Something other than the user stopped the recording: an
    /// interruption, the background, a media reset, the 30-min cap, another
    /// audio role taking the session (the engine's `onPreempted`), leaving.
    /// Into review, never sent. A start in flight records nothing. Each
    /// call after the first finds nothing left to stop, so a pre-emption
    /// that also makes `start` throw is one event.
    func interrupted() {
        if var waiting = starting, waiting.ended == nil {
            waiting.ended = .stopped
            starting = waiting
            _ = engine.stop()
            return
        }
        stopToReview()
    }

    // MARK: Recording

    private func start(locked: Bool) async {
        // One recording at a time: never a second `start` before `stop`.
        guard !abandoned, starting == nil, recording == nil else { return }
        notice = nil
        let url: URL
        do {
            url = try scratch().appending(path: "\(UUID().uuidString).m4a")
        } catch {
            Self.log.error("no scratch: \((error as NSError).code, privacy: .public)")
            failed()
            return
        }
        starting = Starting(locked: locked)
        var thrown = false
        do {
            try await engine.start(to: url)
        } catch {
            thrown = true
        }
        let ended = starting?.ended
        starting = nil
        if thrown || ended != nil {
            // A start that went on although ended: let the session go.
            if !thrown { _ = engine.stop() }
            remove(url)
            // The user's own release or cancel is no failure; a start
            // refused or stopped by something else is.
            if ended == nil || ended == .stopped { failed() }
            return
        }
        recording = url
        // A hint from an earlier short press goes.
        hintRun += 1
        hintShown = false
        elapsedMs = 0
        levels = []
        cancelOffset = 0
        phase = locked ? .locked : .holding
        idleTimer(true)
        haptic(.voiceStart)
        startMeter()
    }

    /// The length so far: the engine's, or the last sample when the engine
    /// has none (a recording ended by an error).
    private func duration() -> UInt32 {
        max(engine.elapsedMs, elapsedMs)
    }

    /// Stops the recording into a stored draft; nil when there is nothing
    /// to keep (too short, nothing written, not saved), back to idle then.
    private func finish() -> VoiceDraft? {
        let ms = duration()
        let written = engine.stop()
        let url = recording
        endRecording()
        guard let written, ms >= Self.minimumMs else {
            if let url { remove(url) }
            if let written { remove(written) }
            phase = .idle
            elapsedMs = 0
            // A draft refused meanwhile comes back at once (T6).
            restoreDraft()
            return nil
        }
        do {
            // Never replaces a draft being sent or refused, from any screen.
            let draft = try drafts.save(recording: written, contact: contact, durationMs: ms)
            elapsedMs = ms
            return draft
        } catch {
            Self.log.error("draft not saved: \((error as NSError).code, privacy: .public)")
            remove(written)
            phase = .idle
            elapsedMs = 0
            notice = .notRecorded
            return nil
        }
    }

    /// Stops and deletes the recording: back to idle.
    private func discard() {
        let written = engine.stop()
        let url = recording
        endRecording()
        if let url { remove(url) }
        if let written { remove(written) }
        phase = .idle
        elapsedMs = 0
        // A draft refused meanwhile comes back at once (T6).
        restoreDraft()
    }

    /// Back to idle at once; the draft goes once `send` has it (F14).
    /// Meanwhile it is neither shown again nor replaced by a newer draft.
    /// Refused, it comes back in review, at once when nothing else is on
    /// screen, else once that is sent or deleted.
    private func deliver(_ draft: VoiceDraft) {
        phase = .idle
        elapsedMs = 0
        drafts.sendBegan(draft)
        let store = drafts, send = self.send
        Task { [weak self] in
            let sent = await send(draft)
            store.sendEnded(draft, sent: sent)
            // The refused draft, or one refused earlier.
            self?.restoreDraft()
        }
    }

    /// Leaves holding or locked: the meter stops, auto-lock comes back (F12).
    private func endRecording() {
        recording = nil
        meter?.cancel()
        meter = nil
        cancelOffset = 0
        if phase == .holding || phase == .locked { idleTimer(false) }
    }

    private func failed() {
        phase = .idle
        notice = .notRecorded
    }

    private func remove(_ url: URL) {
        try? FileManager.default.removeItem(at: url)
    }

    private func showHint() {
        hintShown = true
        hintRun += 1
        let run = hintRun, sleep = self.sleep
        Task { [weak self] in
            await sleep(.seconds(Self.hintSeconds))
            guard let self, self.hintRun == run else { return }
            self.hintShown = false
        }
    }

    /// The live meter and clock, every 100 ms while recording.
    private func startMeter() {
        meter?.cancel()
        meter = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(100))
                guard !Task.isCancelled, let self else { return }
                self.sample()
            }
        }
    }

    func sample() {
        guard recording != nil else { return }
        elapsedMs = max(elapsedMs, engine.elapsedMs)
        levels.append(engine.level())
        if levels.count > Self.levelCount { levels.removeFirst(levels.count - Self.levelCount) }
    }

    private static let log = Logger(subsystem: "barking", category: "voice-model")
}
