import BarkingKit
import SwiftUI
import UserNotifications

/// Onboarding navigation: welcome, then create (names, phrase, confirmation,
/// lock, and the page that says it is ready), or the choice of a way back,
/// which leads to link or recover.
struct OnboardingFlow: View {
    @Environment(AppRouter.self) private var router
    @Environment(RootController.self) private var root
    @Environment(\.scenePhase) private var phase
    @State private var model = OnboardingModel()

    var body: some View {
        NavigationStack(path: $model.path) {
            WelcomeView(onCreate: { model.path.append(.create) },
                        onExisting: { model.path.append(.existing) })
                .toolbar(.hidden, for: .navigationBar)
                .navigationDestination(for: OnboardingModel.Step.self) { step in
                    switch step {
                    case .create:
                        CreateIdentityView(model: model) { model.path.append(.phrase) }
                    case .phrase:
                        PhraseView(model: model) { model.path.append(.confirm) }
                    case .confirm:
                        PhraseConfirmView(model: model) { finish() }
                    case .existing:
                        IdentityChoiceView(onDevice: { model.path.append(.link) }, onWords: { model.path.append(.recover) })
                    case .recover:
                        RecoverView(model: model) { core in model.lock(core, then: .restore) }
                    case .lock:
                        if let locking = model.locking {
                            LockIdentityView(core: locking.core, track: locking.then == .ready ? lockTrack : nil,
                                             onStart: { model.lockStarted() }) {
                                switch locking.then {
                                case .ready: await locked(locking.core)
                                case .restore: await model.recovered(locking.core, exits: exits)
                                }
                            }
                        }
                    case .ready:
                        if let facts = model.readyFacts {
                            ReadyView(facts: facts, onAdd: { model.leaveReady(adding: true, exits: exits) },
                                      onLater: { model.leaveReady(adding: false, exits: exits) })
                        }
                    case .link:
                        LinkFromExistingView()
                    case .restoreResult:
                        RestoreResultView(state: model.restoreState ?? .searching) { restoreAction($0) }
                    }
                }
        }
        // Unreadable data was erased to link or recover (spec §7.2).
        .onAppear {
            model.reopen = { [root] in await root.reopenInFront($0) }
            if let step = router.takeOnboardingStep() { model.path = [step] }
        }
        // The lock step opens the identity, and the pages after it can wait:
        // closed when the app is left, as in the app.
        .onChange(of: phase) { _, now in
            if let core = model.identityToClose(on: now) { Task { await root.backgrounded(core) } }
            if now == .active, model.path.last == .ready, let core = model.locking?.core {
                Task { model.updateReady(lock: await lockFact(core)) }
            }
        }
    }

    /// The check of the phrase put off is not drawn as done.
    private var lockTrack: Track { .creation(3, skipped: model.phraseConfirmed ? [] : [2]) }

    /// The phrase is done (confirmed or "Later"): the lock step, then the ready page.
    private func finish() {
        if let core = model.createdCore { model.lock(core, then: .ready) }
    }

    /// The ways out of the restore screen and of the ready page, with the app's real effects.
    private var exits: OnboardingModel.RestoreExits {
        .app(router) { PhraseMemory.shared.phrase = model.phraseToCheck }
    }

    private func restoreAction(_ action: RestoreState.Action) {
        let exits = exits
        Task { await model.handle(action, exits: exits) }
    }

    /// The lock step is done, whatever came of it: the state is read again,
    /// so that the page says what is.
    private func locked(_ core: CoreService) async {
        model.showReady(lock: await lockFact(core))
    }

    private func lockFact(_ core: CoreService) async -> ReadyFacts.Lock {
        ReadyFacts.Lock(await root.refresh(core), method: .current)
    }

    /// Asks iOS for the notification permission, then applies the push guard
    /// to `core`: it was created while the status was still undetermined, so
    /// it holds push off, and no foreground transition follows the alert.
    /// Allowed, the subscriptions are placed at once (`subscribeNow`): a
    /// phone closed right after onboarding is then already woken.
    static func askForNotifications(
        core: CoreService, push: PushToken = .shared,
        request: @Sendable () async -> Void = {
            _ = try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .badge, .sound])
        }
    ) async {
        await request()
        await push.subscribeNow(core)
    }
}

@MainActor extension OnboardingModel.RestoreExits {
    /// The app's real effects; `beforeReady` runs as the app opens.
    static func app(_ router: AppRouter, beforeReady: @escaping () -> Void = {}) -> Self {
        .init(becomeReady: { core in
                  beforeReady()
                  router.becomeReady(core: core)
              },
              requestAddContact: { router.requestAddContact() },
              askNotifications: { core in Task { await OnboardingFlow.askForNotifications(core: core) } },
              askNotificationsAfterSheet: { core in
                  // The alert would land over the add sheet: it waits for it.
                  router.deferUntilAddSheetCloses { Task { await OnboardingFlow.askForNotifications(core: core) } }
              })
    }
}

/// The phrase kept in memory after onboarding, for a later confirmation
/// (spec §5.2): gone when the app quits, or when the reminder is closed.
/// Observable: the reminder goes as soon as the phrase does.
@MainActor @Observable
final class PhraseMemory {
    static let shared = PhraseMemory()
    var phrase: [String]?
}
