import SwiftUI

@main
struct BarkingApp: App {
    @UIApplicationDelegateAdaptor(AppDelegate.self) private var appDelegate
    @State private var router: AppRouter
    @State private var settings = AppSettings()
    @State private var lock: LockController
    /// The root's protection key: provisioned, unlocked and locked with the app.
    @State private var root = RootController()
    /// The one owner of the audio session: clips, videos, voices and
    /// recordings take it in turn.
    @State private var focus: AudioFocus
    /// Which clip has sound, one at a time in the whole app (spec §7.1).
    @State private var clipAudio: ClipAudio

    init() {
        BarkingNavigationAppearance.apply()
        // Low Data Mode is known before a GIF can load on its own.
        GifNetworkPath.start()
        // Built here, not lazily by the view: a background wake launches
        // the app without showing it, and its delegate needs the router.
        let router = AppRouter.boot()
        AppRouter.current = router
        _router = State(initialValue: router)
        // After boot: a wipe it finished (or a UI test reset) removed the
        // lock settings, and the lock must not start from the old ones.
        _lock = State(initialValue: LockController())
        let focus = AudioFocus()
        _focus = State(initialValue: focus)
        _clipAudio = State(initialValue: ClipAudio(focus: focus))
        VideoPlayback.focus = focus
    }

    var body: some Scene {
        WindowGroup {
            RootView(focus: focus)
                .environment(router)
                .environment(settings)
                .environment(lock)
                .environment(root)
                .environment(focus)
                .environment(clipAudio)
                // At the root, so onboarding, sheets, alerts and dialogs
                // inherit it, not only the tabs.
                .tint(Color.accent)
                .preferredColorScheme(settings.colorScheme)
                .onOpenURL { router.open(url: $0) }
                // UI tests: nothing animates (`-BarkingUITestNoAnimations`).
                .transaction { if UITestFlags.noAnimations { $0.disablesAnimations = true } }
        }
    }
}
