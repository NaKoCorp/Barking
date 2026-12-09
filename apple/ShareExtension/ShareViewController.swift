import BarkingKit
import SwiftUI
import UIKit

/// How the sheet ends: sent (`completeRequest`) or cancelled (`cancelRequest`).
enum ShareEnd {
    case done, cancelled
}

/// The share extension's entry point (spec partie G): hosts `ShareRoot`.
/// It only queues; the app prepares, uploads and syncs (CI guard).
final class ShareViewController: UIViewController {
    override func viewDidLoad() {
        super.viewDidLoad()
        // The gate reads the lock first and alone: nothing else before the
        // owner check when it holds.
        let root = ShareRoot(state: ShareGate.state()) { [weak self] end in self?.finish(end) }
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

/// The sheet's first choice (ruling "Verrouiller Barking"): the locked view,
/// "Open Barking to get started", or the sheet.
struct ShareRoot: View {
    @State var state: ShareGateState
    let finish: @MainActor (ShareEnd) -> Void

    var body: some View {
        Group {
            switch state {
            case .locked:
                // Its unlock is the extension's own: the app stays locked.
                ShareLockView(onUnlocked: { state = ShareGate.state(unlocked: true) },
                              onCancel: { finish(.cancelled) })
            case .notReady:
                ShareNotReadyView(onClose: { finish(.cancelled) })
            case .open:
                SharePlaceholder(onCancel: { finish(.cancelled) })
            }
        }
        .barkingAnimation(Motion.feedback, value: state)
    }
}

/// Stands for `ShareView` (Task 6): the top bar's "Cancel" and title.
struct SharePlaceholder: View {
    let onCancel: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                TextLink("Cancel", tint: .accent, action: onCancel)
                    .frame(minWidth: 44, minHeight: 44)
                    .accessibilityIdentifier("share.cancel")
                Spacer()
            }
            .overlay {
                Text("Barking")
                    .font(BarkingFont.mono(.headline, size: 17, weight: .semibold))
                    .foregroundStyle(Color.fg)
                    .accessibilityAddTraits(.isHeader)
            }
            .padding(.horizontal, Space.s4)
            .padding(.top, Space.s2)
            Spacer()
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color.surface.ignoresSafeArea())
    }
}
