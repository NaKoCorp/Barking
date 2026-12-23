import BarkingKit
import SwiftUI

/// Onboarding until the identity exists, then the tabs.
struct RootView: View {
    @Environment(AppRouter.self) private var router
    @Environment(LockController.self) private var lock
    @Environment(RootController.self) private var root
    @Environment(\.scenePhase) private var phase
    /// The app's one audio owner, for what `MainTabView` makes in its
    /// `init`, which cannot read the environment.
    let focus: AudioFocus

    init(focus: AudioFocus) {
        self.focus = focus
    }

    var body: some View {
        content
            .accessibilityHidden(lock.covered)
            .onChange(of: phase) { _, now in lock.phaseChanged(to: now) }
            .task(id: phase) { if phase == .active { await lock.keepOpen() } }
            // The clock was changed: time away no longer counts (F9).
            .onReceive(NotificationCenter.default.publisher(for: UIApplication.significantTimeChangeNotification)) { _ in
                lock.significantTimeChange()
            }
            // The cover is a window above everything, sheets and alerts included.
            .onAppear {
                router.lock = lock
                root.lock = lock
                LockWindow.shared.install(lock: lock, router: router)
            }
    }

    @ViewBuilder private var content: some View {
        switch router.state {
        case .onboarding: OnboardingFlow()
        case .ready(let core): MainTabView(core: core, focus: focus, router: router)
        case .linking(let core): NavigationStack { LinkFromExistingView(resume: core) }
        case .failed: OpenFailedView()
        case .unreadable: UnreadableDataView()
        case .wipeFailed: WipeFailedView()
        }
    }
}

/// Chats, Contacts, Network, Settings (screens 3, 7, 8). A conversation
/// lives under Chats, a contact under Contacts: deleting one never
/// deletes the other.
struct MainTabView: View {
    enum Tabs { case chats, contacts, network, settings }
    let core: CoreService
    /// The app's one audio owner.
    let focus: AudioFocus
    /// iOS's question about notifications, when the onboarding could not ask it.
    private let question: NotificationQuestion
    @State private var tab = Tabs.chats
    /// Syncs while the app is in front (spec iOS messaging §4.2).
    @State private var loop: SyncLoop
    /// Erases ephemerals as they fall due while the app is in front.
    @State private var expiry: ExpiryTimer
    /// The photos and emoji I gave my contacts, for every screen.
    @State private var avatars: AvatarStore
    /// Prepares and sends albums: app-level, so that leaving a conversation
    /// does not stop them (plan, Decisions "preparation runs in the app").
    @State private var sender: AttachmentSender
    /// Whether this device was removed from the account, for the three
    /// screens that say so.
    @State private var removal: RemovalWatch
    /// The linked devices, and this one's departure: it goes on, and ends on
    /// the welcome screen, whatever screen is shown.
    @State private var devices: DevicesModel
    /// Plays voice messages, one at a time, app-wide. It lives with its
    /// core: a player that outlived it would play an erased file (F16).
    @State private var player: VoicePlayer
    /// The voice drafts, one owner for every conversation: a draft being
    /// sent from one screen is neither shown again nor replaced by another
    /// (final review I1).
    @State private var voiceDrafts = VoiceDraftStore()
    /// The lock screen's Now Playing and remote commands for that player;
    /// the player clears it when it lets the session go (stop, Wipe).
    @State private var nowPlaying: NowPlaying
    #if BARKING_DEV
    /// `-BarkingUITestShareSheet`: the share sheet over the chats.
    @State private var testShare = UITestFlags.shareSheet
    #endif
    @Environment(AppRouter.self) private var router
    @Environment(LockController.self) private var lock
    @Environment(RootController.self) private var root
    @Environment(\.scenePhase) private var phase

    /// In front and not under the lock cover: the root may be opened.
    private struct RootTrigger: Hashable {
        let phase: ScenePhase
        let covered: Bool
    }

    init(core: CoreService, focus: AudioFocus, router: AppRouter, devices: DevicesModel? = nil,
         question: NotificationQuestion = .shared) {
        self.question = question
        self.core = core
        self.focus = focus
        _loop = State(initialValue: SyncLoop(core: core))
        _expiry = State(initialValue: ExpiryTimer(core: core))
        _avatars = State(initialValue: AvatarStore(core: core))
        _sender = State(initialValue: AttachmentSender(core: core))
        _removal = State(initialValue: RemovalWatch(core: core))
        _devices = State(initialValue: devices ?? DevicesModel(core: core, router: router))
        let holder = VoicePlayerHolder()
        let shown = NowPlaying(handler: .driving(holder))
        let made = VoicePlayer(core: core, focus: focus, nowPlaying: shown)
        holder.player = made
        _nowPlaying = State(initialValue: shown)
        _player = State(initialValue: made)
    }

    var body: some View {
        TabView(selection: $tab) {
            Tab(value: Tabs.chats) { ChatsView(core: core) } label: { Label("Chats", pixel: "chat") }
            Tab(value: Tabs.contacts) { ContactsView(core: core) } label: { Label("Contacts", pixel: "people") }
            Tab(value: Tabs.network) { NetworkView(core: core) } label: { Label("Network", pixel: "network") }
            Tab(value: Tabs.settings) {
                SettingsView(core: core) { tab = .network }
            } label: {
                Label("Settings", pixel: "gear")
            }
        }
        // A tapped notification opens a conversation, which lives under Chats.
        .onChange(of: router.pendingOpen, initial: true) { _, target in if target != nil { tab = .chats } }
        // A tapped invitation opens its page, under Chats too.
        .onChange(of: router.pendingRequest, initial: true) { _, fp in if fp != nil { tab = .chats } }
        // A shared link: a card is added from Chats, a relay from Network.
        .onChange(of: router.pendingCardLink, initial: true) { _, link in if link != nil { tab = .chats } }
        .onChange(of: router.pendingRelayLink, initial: true) { _, link in if link != nil { tab = .network } }
        .environment(\.syncLoop, loop)
        .environment(avatars)
        .environment(sender)
        .environment(player)
        .environment(voiceDrafts)
        .environment(removal)
        .environment(devices)
        .task { await removal.watch() }
        .task { await devices.watch() }
        // Both ways: a departure asked for after an erase that failed finds
        // the core closed too.
        .onChange(of: router.eraseState) { devices.follow(erase: router.eraseState) }
        .onChange(of: devices.departure) { devices.follow(erase: router.eraseState) }
        // A wipe stops the voice before its files go.
        .onAppear {
            router.player = player
            router.sender = sender
        }
        #if BARKING_DEV
        .fullScreenCover(isPresented: $testShare) {
            UITestShareSheet(core: core) { _ in
                testShare = false
                router.prepareQueued()
            }
        }
        #endif
        .onChange(of: phase, initial: true) { _, now in
            loop.scenePhaseChanged(to: now)
            // At launch and each return: what fell due meanwhile goes (the
            // chat list follows `.expired`), then a timer to the next one.
            Task { await expiry.phaseChanged(active: now == .active) }
        }
        // An expiry, a sync or a send can move the next expiry.
        .task {
            await avatars.reload()
            for await change in await core.changes {
                switch change {
                case .expired, .network, .messages: await expiry.arm()
                // A contact deleted or added again: its avatar went with
                // it, and a removed contact's voice drafts go (R2).
                case .contacts:
                    await avatars.reload()
                    await voiceDrafts.prune(using: core)
                default: break
                }
            }
        }
        // The root (security review M4): its key is created if there is none;
        // opened when an operation needs it, or on the lock cover's own Face
        // ID; forgotten as the app leaves.
        .task { await root.attach(core) }
        .task(id: RootTrigger(phase: phase, covered: lock.locked)) {
            if phase == .active, !lock.locked { await root.activated(core) }
        }
        .onChange(of: phase) { _, now in
            if now == .background { Task { await root.backgrounded(core) } }
        }
        .task(id: RootTrigger(phase: phase, covered: lock.covered)) {
            guard phase == .active, !lock.covered else { return }
            // On its own: the prompt makes the app inactive, which ends this task.
            Task {
                await question.askIfOwed(core) {
                    lock.phase == .active && !lock.covered && !router.awaitsAddSheet
                }
            }
        }
        // What a share queued (partie G): prepared each time the app comes
        // to the front; left for the processing task when it goes.
        .onChange(of: phase, initial: true) { _, now in
            switch now {
            case .active: router.prepareQueued()
            case .background:
                // A run going now would be suspended mid-item: it stops, and
                // the processing task takes the batch over.
                let preparer = router.queuedPreparer()
                Task {
                    await preparer?.stop()
                    let left = (try? await core.queuedBatches())?.isEmpty == false
                    BackgroundPrepare.submitIfNeeded(pending: left)
                }
            default: break
            }
        }
        // The core goes (a reset, a removed device): its syncs go with it.
        .onDisappear {
            loop.stop()
            expiry.stop()
            player.stop()
            nowPlaying.clear()
        }
    }
}

/// A failure in the middle of the screen, which scrolls only when large text
/// needs more room.
private struct FailureScreen<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View {
        ViewThatFits(in: .vertical) {
            screen.frame(maxHeight: .infinity)
            ScrollView { screen }
        }
        .frame(maxWidth: .infinity)
        .background(Color.surface)
    }

    /// At its full height: a long button is not cut to one line.
    private var screen: some View {
        content.fixedSize(horizontal: false, vertical: true).padding(Space.section)
    }
}

/// The identity could not be opened: retry, never onboarding over it.
struct OpenFailedView: View {
    @Environment(AppRouter.self) private var router

    var body: some View {
        FailureScreen {
            Moment(.blanche(.worried), title: "Barking could not open your data",
                   message: "Your data is safe. Unlock the phone and try again.") {
                PrimaryButton("Try again") { router.retry() }
            }
        }
    }
}

/// An erase was asked for and could not finish: the data stays closed
/// until "Try again" runs the wipe to its end.
struct WipeFailedView: View {
    @Environment(AppRouter.self) private var router

    var body: some View {
        FailureScreen {
            Moment(.blanche(.worried), title: "Barking could not finish erasing. Try again.") {
                PrimaryButton("Try again") { router.retryWipe() }
            }
        }
    }
}

/// The database key no longer unwraps on this iPhone (spec §7.2): link it
/// or recover with the phrase, each after erasing what it cannot read.
struct UnreadableDataView: View {
    static let explanation = "This iPhone can no longer read your data, for example after restoring a backup from another iPhone."
    static let warning = "The unreadable data on this iPhone will be erased."

    @Environment(AppRouter.self) private var router
    @State private var next: OnboardingModel.Step?

    var body: some View {
        FailureScreen {
            Moment(.blanche(.worried), title: "Barking could not open your data",
                   message: LocalizedStringKey(Self.explanation)) {
                if router.eraseFailed {
                    Banner(kind: .danger, title: "Barking could not erase everything. Try again.")
                }
                PrimaryButton("Link to an existing device") { next = .link }
                SecondaryButton("Recover with 24 words") { next = .recover }
            }
        }
        .confirmationDialog("Erase and continue", isPresented: Binding(get: { next != nil }, set: { if !$0 { next = nil } }),
                            titleVisibility: .visible) {
            Button("Erase and continue", role: .destructive) {
                if let step = next { router.eraseUnreadable(then: step) }
                next = nil
            }
        } message: {
            Text(LocalizedStringKey(Self.warning))
        }
    }
}
