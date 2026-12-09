import BarkingKit
import Observation
import SwiftUI
import UIKit

/// The share extension's entry point (spec partie G): hosts `ShareView`.
/// It only queues; the app prepares, uploads and syncs (CI guard).
final class ShareViewController: UIViewController {
    private var model: ShareModel?

    override func viewDidLoad() {
        super.viewDidLoad()
        // The gate reads the lock first and alone: nothing else before the
        // owner check when it holds.
        let made = ShareModel(intake: ShareIntake(session: Self.session()), sender: ShareSender(),
                              targets: DeviceTargets(), gate: ShareGate.state(), owner: LiveOwner(),
                              regate: { ShareGate.state(unlocked: true) })
        model = made
        track(made)
        let root = ShareView(model: made) { [weak self] end in self?.finish(end) }
        let host = UIHostingController(rootView: root)
        addChild(host)
        host.view.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(host.view)
        NSLayoutConstraint.activate([
            host.view.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            host.view.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            host.view.topAnchor.constraint(equalTo: view.topAnchor),
            host.view.bottomAnchor.constraint(equalTo: view.bottomAnchor),
        ])
        host.didMove(toParent: self)
        let providers = (extensionContext?.inputItems as? [NSExtensionItem] ?? []).flatMap { $0.attachments ?? [] }
        // Kept until the owner check succeeds when the lock holds.
        Task { await made.start(providers) }
    }

    /// Follows `ShareModel.blocksDismiss`: no swipe down while a send runs,
    /// as Cancel.
    private func track(_ sheet: ShareModel) {
        let blocks = withObservationTracking { sheet.blocksDismiss } onChange: { [weak self] in
            Task { @MainActor in self?.track(sheet) }
        }
        isModalInPresentation = blocks
    }

    /// This share's staging folder, `<shareInbox>/<UUID>`; a temporary one
    /// when the container is out of reach (nothing is then sent: the gate
    /// says "Open Barking to get started").
    private static func session() -> URL {
        let inbox = (try? SharedPaths.shareInbox) ?? FileManager.default.temporaryDirectory
        return inbox.appending(path: UUID().uuidString)
    }

    private func finish(_ end: ShareEnd) {
        switch end {
        case .done:
            extensionContext?.completeRequest(returningItems: nil)
        case .cancelled:
            extensionContext?.cancelRequest(withError: NSError(domain: NSCocoaErrorDomain, code: NSUserCancelledError))
        }
    }
}
