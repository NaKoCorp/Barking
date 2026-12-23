import BarkingKit
import SwiftUI
import UserNotifications

/// Onboarding navigation: welcome, then create (names, phrase, confirmation),
/// or the choice of a way back, which leads to link or recover.
struct OnboardingFlow: View {
    @Environment(AppRouter.self) private var router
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
                            LockIdentityView(core: locking.core, step: locking.then == .ready ? "step 3 of 3" : nil) {
                                switch locking.then {
                                case .ready: ready(locking.core)
                                case .restore: recovered(locking.core)
                                }
                            }
                        }
                    case .link:
                        LinkFromExistingView()
                    case .restoreResult:
                        RestoreResultView(state: model.restoreState ?? .searching) { restoreAction($0) }
                    }
                }
        }
        // Unreadable data was erased to link or recover (spec §7.2).
        .onAppear { if let step = router.takeOnboardingStep() { model.path = [step] } }
    }

    /// The phrase is done (confirmed or "Later"): the lock step, then the app.
    private func finish() {
        if let core = model.createdCore { model.lock(core, then: .ready) }
    }

    /// The ways out of the restore screen, with the app's real effects.
    private var exits: OnboardingModel.RestoreExits {
        .init(becomeReady: { core in
                  PhraseMemory.shared.phrase = model.phrase
                  router.becomeReady(core: core)
              },
              requestAddContact: { router.requestAddContact() },
              askNotifications: { core in Task { await Self.askForNotifications(core: core) } },
              askNotificationsAfterSheet: { core in
                  // The alert would land over the add sheet: it waits for it.
                  router.deferUntilAddSheetCloses { Task { await Self.askForNotifications(core: core) } }
              })
    }

    private func recovered(_ core: CoreService) {
        let exits = exits
        Task { await model.recovered(core, exits: exits) }
    }

    private func restoreAction(_ action: RestoreState.Action) {
        let exits = exits
        Task { await model.handle(action, exits: exits) }
    }

    private func ready(_ core: CoreService) {
        exits.becomeReady(core)
        exits.askNotifications(core)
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

/// The phrase kept in memory after onboarding, for a later confirmation
/// (spec §5.2): gone when the app quits, or when the reminder is closed.
/// Observable: the reminder goes as soon as the phrase does.
@MainActor @Observable
final class PhraseMemory {
    static let shared = PhraseMemory()
    var phrase: [String]?
}
