import BarkingKit
import UIKit

/// What a sync does with the messages it found not delivered: a local
/// notification, unless the app is in front.
///
/// An `.inactive` app (a call, the app switcher, a transition) counts as not
/// active: the notice is posted. That is safe: a notification arriving while
/// the app is still on screen is shown as a banner at worst, and it never
/// carries a name or content.
enum AppFailureNotifications {
    static let handler: @Sendable ([DeliveryChange]) async -> Void = { notices in
        let active = await MainActor.run { UIApplication.shared.applicationState == .active }
        // A preview that cannot be read counts as Generic: nothing shows.
        let core = await MainActor.run { AppRouter.current?.core }
        let preview = await (try? core?.notificationPrefs().preview) ?? .generic
        let privacy = NotificationPrivacy(locked: AppLock.isLockedForExtension, generic: preview == .generic)
        await FailureNotifier().post(notices, appActive: active, privacy: privacy)
    }
}

extension CoreService {
    /// The app's `CoreService`: wired to post failure notices, given the nodes
    /// the app was built with, and the wake-up settings by the sync loop (`PushToken.apply`).
    /// It alone may start a rescue entry, while the app is active.
    /// In development builds a UI test may ask for the core seen through
    /// `UITestDeliveries` (forced delivery states, a fake received message).
    static func app(_ device: any DeviceHandle, runner: any CallRunner = AppCallRunner()) -> CoreService {
        #if BARKING_DEV
        let device = UITestDeliveries.wrap(device)
        #endif
        var isForeground: @Sendable () async -> Bool = {
            await MainActor.run { UIApplication.shared.applicationState == .active }
        }
        #if BARKING_DEV
        // A UI test never contacts the site of a relay list, a real one
        // (`UITestDeliveries.rescueEntry` sees to it when it is there).
        if UITestNetwork.isolated, !(device is UITestDeliveries) { isForeground = { false } }
        #endif
        // The app's core alone watches the network and runs the attachment
        // transfers; the extension never builds one.
        let core = CoreService(device: device, runner: runner, onFailed: AppFailureNotifications.handler,
                               network: NetworkKindMonitor(), isForeground: isForeground)
        var info = Bundle.main.infoDictionary ?? [:]
        #if BARKING_DEV
        // A UI test never dials the nodes of a developer's Local.xcconfig: a
        // live launch sync holds the core for seconds, and the run would
        // depend on the network (CI builds have none). Nor Klipy, with the
        // developer's key.
        if UITestNetwork.isolated {
            info["BarkingBootstrapNodes"] = nil
            info["BarkingKlipyKey"] = nil
        }
        #endif
        // The GIF provider key, in the core's memory only (every device this
        // app opens or creates comes through here; the extension never does).
        device.configureMedia(klipyKey: MediaKeys.klipy(info: info))
        Task { await BootstrapNodes.add(to: core, info: info) }
        // The push guard is applied by `SyncLoop`, before the launch sync and
        // each resume sync: one ordered path.
        return core
    }
}
