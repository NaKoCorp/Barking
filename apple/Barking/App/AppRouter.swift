import BarkingKit
import Foundation
import Observation
import UIKit

/// Where the app is: onboarding, or ready with its `CoreService`. Keeps a card
/// link opened before the identity exists (spec iOS messaging, Review Focus 3).
@MainActor @Observable
final class AppRouter {
    enum State {
        case onboarding
        case ready(CoreService)
        /// This device started linking and waits for its file.
        case linking(CoreService)
        /// The identity exists but could not be opened (lock, keychain).
        case failed
        /// The database key no longer unwraps: its Secure Enclave key is
        /// gone (backup restored on another iPhone, spec §7.2). Retrying
        /// cannot help; linking or recovering can, after erasing.
        case unreadable
        /// An erase was asked for and could not finish: nothing opens until
        /// it does; "Try again" runs it again.
        case wipeFailed
    }

    private(set) var state: State
    /// The app's router, for the background wake (`AppDelegate`), which
    /// SwiftUI gives no other way to reach.
    static weak var current: AppRouter?
    private(set) var pendingCardLink: String?
    /// A relay to add, from a `barking://node#…` link: the Network tab asks
    /// before adding it.
    struct RelayLink: Equatable, Identifiable {
        let id: String
        let addr: String
    }
    private(set) var pendingRelayLink: RelayLink?
    /// A `.barkinglink` file opened from AirDrop or Files.
    private(set) var pendingLinkFile: URL?
    /// A conversation to open (a tapped notification), on `messageId` when
    /// it names one; taken by the chats once they show.
    struct OpenTarget: Equatable {
        let contact: String
        let messageId: Int64?
    }
    private(set) var pendingOpen: OpenTarget?
    /// A contact request whose page opens (a tapped invitation): its
    /// fingerprint, taken by the chats once they show.
    private(set) var pendingRequest: String?
    /// "Add a contact" after a restore found no backup: the chats open the
    /// add sheet once they show.
    private(set) var pendingAddContact = false
    /// Where onboarding starts after erasing unreadable data.
    private(set) var pendingOnboardingStep: OnboardingModel.Step?
    /// Erasing the unreadable data failed; the screen offers it again.
    private(set) var eraseFailed = false

    /// Reloaded whenever the data is erased: the lock goes with it.
    weak var lock: LockController?
    /// The voice player of the core shown now: stopped before a wipe
    /// erases its files (pre-flight F16).
    @ObservationIgnored weak var player: VoicePlayer?
    /// The recorder of the conversation shown: an erase ends its recording
    /// and keeps nothing of it. One that comes during an erase, or after one
    /// that failed, records nothing.
    @ObservationIgnored weak var recorder: VoiceRecorderModel? {
        didSet { if eraseState != nil { recorder?.abandon() } }
    }
    /// Prepares the albums of the core shown now: stopped by a wipe, or it
    /// could write a file after it.
    @ObservationIgnored weak var sender: AttachmentSender?
    /// Prepares what a share queued (partie G), for the ready core.
    @ObservationIgnored private var queued: (core: CoreService, preparer: QueuedPreparer)?

    init(start: State) { state = start }

    /// The state at launch: the existing identity, else onboarding. A wipe
    /// cut short (app killed) finishes first, before the database opens.
    static func boot() -> AppRouter {
        // Photos left half prepared by the last run (spec partie C).
        try? SharedPaths.clearPreparing()
        // Shares a dead extension left staged, never a running one's (partie G).
        SharedPaths.clearStaleShareInbox(olderThan: 3600)
        // Still unfinished: the database stays closed, the erase screen shows.
        if let unfinished = afterResume({ try Wipe.resumeIfNeeded() }) { return AppRouter(start: unfinished) }
        #if BARKING_DEV
        let args = ProcessInfo.processInfo.arguments
        // Tests (UI and unit) stamp their identities with the light stamp,
        // before any is created or opened (anti-abuse spec F3 §7.3).
        if UITestNetwork.isolated || ProcessInfo.processInfo.environment["XCTestConfigurationFilePath"] != nil {
            _ = useLightStamps()
        }
        if args.contains("-BarkingUITestReset") {
            // A failure leaves the marker: creating an identity finishes it first.
            try? DeviceFactory.resetIdentity()
            for key in [OnboardingModel.confirmedKey, "barking.appearance", MediaPickerModel.tabKey,
                        ExclusionWatch.seenKey] {
                UserDefaults.standard.removeObject(forKey: key)
            }
        }
        // A pasteboard of the app's own: a test cannot give it one, and
        // reading another app's raises a prompt.
        if let i = args.firstIndex(of: "-BarkingUITestPasteboard"), i + 1 < args.count {
            UIPasteboard.general.string = args[i + 1]
        }
        if args.contains("-BarkingUITestNoAnimations") { UIView.setAnimationsEnabled(false) }
        // No real relay either (see `UITestNetwork`).
        if UITestNetwork.isolated { PushToken.shared.info["BarkingRelayHost"] = "" }
        if args.contains("-BarkingUITestPushAuthorized") {
            // The simulator never answers the permission prompt, and a build
            // may have no relay: the Notifications screen needs both.
            PushToken.shared.authorization = { .authorized }
            if ((PushToken.shared.info["BarkingRelayHost"] as? String) ?? "").isEmpty {
                PushToken.shared.info["BarkingRelayHost"] = "relay.ui-test.local"
            }
        }
        do { try UITestSeed.apply(args) } catch { fatalError("UI test seed failed: \(error)") }
        if args.contains("-BarkingDevBench") {
            // Device measurement without a push (spec §7.4): key and open
            // only, before the app opens the database; read with devicectl.
            let (record, _, _) = BenchRun.run(source: "launch", sync: false)
            try? BenchStore.shared().append(record)
            SharedPaths.devExportBench()
        }
        let router = AppRouter(start: initialState(
            opening: { try DeviceFactory.openExisting(lockTimeoutMs: Budget.appLockMs) },
            runner: AppCallRunner()))
        // A card to add at launch: after the onboarding on a fresh install,
        // over the chats on a seeded one.
        if let i = args.firstIndex(of: "-BarkingUITestOpenCard"), i + 1 < args.count {
            router.pendingCardLink = args[i + 1]
        }
        // After `clearPreparing` above: what a share queued is prepared now,
        // unless iOS launched the app for a background task, whose handler
        // runs it within that task's time.
        if UIApplication.shared.applicationState != .background { router.prepareQueued() }
        return router
        #else
        let router = AppRouter(start: initialState(
            opening: { try DeviceFactory.openExisting(lockTimeoutMs: Budget.appLockMs) },
            runner: AppCallRunner()))
        // After `clearPreparing` above: what a share queued is prepared now,
        // unless iOS launched the app for a background task, whose handler
        // runs it within that task's time.
        if UIApplication.shared.applicationState != .background { router.prepareQueued() }
        return router
        #endif
    }

    /// No identity: onboarding; a pending link: the waiting screen; an error
    /// opening: a retry screen, never onboarding (spec, review I6). A
    /// database written by an earlier version (`IncompatibleStore`, blank
    /// slate: nothing is migrated) is treated as absent: erased by `wipe`,
    /// the one wipe, then onboarding; a wipe that cannot finish shows the
    /// erase screen.
    static func initialState(opening: () throws -> (any DeviceHandle)?, runner: any CallRunner,
                             wipe: () throws -> Void = { try DeviceFactory.resetIdentity() }) -> State {
        do {
            guard let device = try opening() else { return .onboarding }
            let core = CoreService.app(device, runner: runner)
            return (try? device.isPendingLink()) == true ? .linking(core) : .ready(core)
        } catch is KeyStore.Unavailable {
            return .unreadable
        } catch BarkingError.IncompatibleStore {
            do { try wipe() } catch { return .wipeFailed }
            return .onboarding
        } catch {
            return .failed
        }
    }

    /// Erases the data this iPhone can no longer read, then opens onboarding
    /// at `step` (link or recover). A wipe that fails stays on the screen:
    /// onboarding would offer a new identity the leftover marker could erase.
    func eraseUnreadable(then step: OnboardingModel.Step,
                         wipe: () throws -> Void = { try DeviceFactory.resetIdentity() }) {
        do {
            try wipe()
        } catch {
            eraseFailed = true
            return
        }
        eraseFailed = false
        lock?.reload()
        pendingOnboardingStep = step
        state = .onboarding
    }

    /// Before anything opens: a wipe cut short must finish. `.wipeFailed`
    /// if it still cannot (the erase screen, not "your data is safe"); `nil`
    /// to go on.
    static func afterResume(_ resume: () throws -> Bool) -> State? {
        (try? resume()) == nil ? .wipeFailed : nil
    }

    /// "Try again" on the erase screen: runs the wipe again; once it
    /// finishes, the welcome screen.
    func retryWipe(resume: () throws -> Bool = { try Wipe.resumeIfNeeded() }) {
        if let unfinished = Self.afterResume(resume) {
            state = unfinished
            return
        }
        restartOnboarding()
    }

    func takeOnboardingStep() -> OnboardingModel.Step? {
        defer { pendingOnboardingStep = nil }
        return pendingOnboardingStep
    }

    func retry() {
        if let unfinished = Self.afterResume({ try Wipe.resumeIfNeeded() }) {
            state = unfinished
            return
        }
        let next = Self.initialState(
            opening: { try DeviceFactory.openExisting(lockTimeoutMs: Budget.appLockMs) },
            runner: AppCallRunner())
        // An older database erased on the way: the lock settings went with it.
        if case .onboarding = next { restartOnboarding() } else { state = next }
        prepareQueued()
    }

    /// Back to the welcome screen after a wipe: the lock settings went with
    /// the rest, so the screens must not keep showing them.
    func restartOnboarding() {
        lock?.reload()
        // What waited for the add sheet was for the identity just erased.
        afterAddSheet = nil
        // So were the words kept for a later check.
        PhraseMemory.shared.phrase = nil
        // A copy that ended during the wipe may have been made after it: a
        // picked photo, a file being opened. One still going removes itself.
        PickedCopies.giveUp()
        try? SharedPaths.clearPreparing()
        eraseState = nil
        state = .onboarding
    }

    /// How the erase of the core shown stands: closed since, nothing else can
    /// be done with it. Nil when none was started.
    enum EraseState { case running, failed }
    private(set) var eraseState: EraseState?
    /// The erase under way.
    @ObservationIgnored private var erasing: Task<Void, any Error>?

    /// The one erase: the core stops, the wipe runs, then the welcome
    /// screen. Throws if the wipe could not finish (the caller stays put).
    /// Asked for again meanwhile, from any screen, it joins the one under way.
    /// `wipe`: `Wipe.run`, or a test's own.
    func eraseAndRestart(wipe: ((CoreService?) async throws -> Void)? = nil) async throws {
        if let erasing { return try await erasing.value }
        player?.stop()
        // Before the core closes, which may wait for a sync: the microphone
        // is let go at once.
        recorder?.abandon()
        let closing = core
        let task = Task {
            await UITestFlags.holdErase()
            if let wipe {
                try await wipe(closing)
            } else {
                try await Wipe.run(closing: closing, stopping: { await self.stopPreparing() })
            }
            restartOnboarding()
        }
        erasing = task
        eraseState = .running
        defer { erasing = nil }
        do {
            try await task.value
        } catch {
            eraseState = .failed
            throw error
        }
    }

    /// Stops what prepares files to send, and waits for its end.
    func stopPreparing() async {
        await sender?.stop()
        await queued?.preparer.stopAndWait()
    }

    var core: CoreService? {
        switch state {
        case .ready(let c), .linking(let c): c
        default: nil
        }
    }

    func becomeReady(core: CoreService) {
        state = .ready(core)
        prepareQueued()
        #if BARKING_DEV
        // End-to-end tests read this device's card from the shared container.
        if ProcessInfo.processInfo.arguments.contains("-BarkingUITestOpenCard") {
            Task { if let card = try? await core.myCard() { SharedPaths.devExport("dev-card.txt", card.text) } }
        }
        #endif
    }

    /// The preparer of the ready core's share queue (one per core: it is
    /// single-flight); nil without a ready core.
    func queuedPreparer() -> QueuedPreparer? {
        guard case .ready(let core) = state else { return nil }
        if let queued, queued.core === core { return queued.preparer }
        let made = QueuedPreparer(core: core)
        queued = (core, made)
        return made
    }

    /// Prepares and completes the queued shares now (partie G): at launch
    /// once the core is ready, and each time the app becomes active.
    func prepareQueued() {
        guard let preparer = queuedPreparer() else { return }
        Task { _ = await preparer.run(until: nil) }
    }

    /// `barking://card#<card text>` keeps the card for the add-contact sheet;
    /// `barking://node#<id>@<ip:port>` the relay for the Network tab's
    /// confirmation; a `.barkinglink` file waits for the linking screen. The
    /// universal links `https://www.nakocorp.com/card/#…` and `/node/#…`
    /// (`AppLink`) count as their `barking://` form.
    func open(url opened: URL) {
        if opened.isFileURL, opened.pathExtension == "barkinglink" {
            pendingLinkFile = opened
            return
        }
        let url = URL(string: AppLink.appScheme(opened.absoluteString)) ?? opened
        if let r = NetworkModel.parseRelay(link: url.absoluteString) {
            pendingRelayLink = RelayLink(id: r.id, addr: r.addr)
            return
        }
        guard url.scheme == "barking", url.host() == "card",
              let card = url.fragment(percentEncoded: false), !card.isEmpty else { return }
        pendingCardLink = card
    }

    /// A tapped notification: an invitation's `fp` opens the request page;
    /// otherwise its `contact` (and `message_id`, for a failure) say where
    /// to go. False when it names neither.
    @discardableResult
    func open(notification userInfo: [AnyHashable: Any]) -> Bool {
        // Only an open identity has conversations: no stale target to fire later.
        guard case .ready = state else { return false }
        if let fp = userInfo[NotificationContent.fingerprintKey] as? String, !fp.isEmpty {
            pendingRequest = fp
            return true
        }
        guard let contact = userInfo[FailureNotifier.contactKey] as? String, !contact.isEmpty else { return false }
        let id = (userInfo[FailureNotifier.messageIdKey] as? NSNumber)?.int64Value
        pendingOpen = OpenTarget(contact: contact, messageId: id)
        return true
    }

    /// "Send a message" on a contact's page, under Contacts: the chats
    /// open its conversation, as a tapped notification does.
    func openConversation(with contact: String) {
        guard case .ready = state else { return }
        pendingOpen = OpenTarget(contact: contact, messageId: nil)
    }

    func takePendingOpen() -> OpenTarget? {
        defer { pendingOpen = nil }
        return pendingOpen
    }

    func takePendingRequest() -> String? {
        defer { pendingRequest = nil }
        return pendingRequest
    }

    func takePendingLinkFile() -> URL? {
        defer { pendingLinkFile = nil }
        return pendingLinkFile
    }

    func takePendingRelayLink() -> RelayLink? {
        defer { pendingRelayLink = nil }
        return pendingRelayLink
    }

    /// Asks the chats to open the add-contact sheet.
    func requestAddContact() { pendingAddContact = true }

    /// Work that waits for the add sheet to close (the notification prompt
    /// after a restore: it must not cover the sheet).
    private var afterAddSheet: (() -> Void)?

    /// The add sheet is up, or on its way, with work that waits for it.
    var awaitsAddSheet: Bool { afterAddSheet != nil }

    func deferUntilAddSheetCloses(_ work: @escaping () -> Void) { afterAddSheet = work }

    /// The add sheet closed (or never came): runs the deferred work once.
    func addSheetClosed() {
        let work = afterAddSheet
        afterAddSheet = nil
        work?()
    }

    func takePendingAddContact() -> Bool {
        defer { pendingAddContact = false }
        return pendingAddContact
    }

    func takePendingCardLink() -> String? {
        defer { pendingCardLink = nil }
        return pendingCardLink
    }
}
