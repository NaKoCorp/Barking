#if BARKING_DEV
import BarkingKit
import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// `-BarkingUITestShareSheet` (partie G, ruling "UI-test hooks"): the share
/// sheet shown in the app, fed by `sampleItems()` and driven by the seeded
/// core. Send queues for real. `-BarkingUITestShareLocked`: it starts
/// locked, its automatic owner check is refused and "Unlock" succeeds.
/// Never compiled into Release.
@MainActor
enum UITestShare {
    /// The shared text: a web URL.
    static let text = "https://example.org"

    /// One PNG drawn in memory, the sample PDF of partie F, and the text.
    static func sampleItems() throws -> [NSItemProvider] {
        let png = UIGraphicsImageRenderer(size: CGSize(width: 96, height: 64)).pngData { context in
            UIColor(red: 0.0, green: 0.76, blue: 0.82, alpha: 1).setFill()
            context.fill(CGRect(x: 0, y: 0, width: 96, height: 64))
        }
        let photo = NSItemProvider(item: png as NSData, typeIdentifier: UTType.png.identifier)
        let file = NSItemProvider(contentsOf: try UITestFiles.samplePDF())
        // As Files names it: `contentsOf` leaves the name out.
        file?.suggestedName = UITestFiles.name
        let link = URL(string: text).map { NSItemProvider(object: $0 as NSURL) }
        return [photo, file, link].compactMap(\.self)
    }

    /// The sheet's model on the app's core: its contacts, its queue.
    static func model(core: CoreService) -> ShareModel {
        let inbox = (try? SharedPaths.shareInbox) ?? FileManager.default.temporaryDirectory
        return ShareModel(intake: ShareIntake(session: inbox.appending(path: UUID().uuidString)),
                          sender: CoreShareSender(core: core), targets: CoreShareTargets(core: core),
                          gate: UITestFlags.shareLocked ? .locked : .open, owner: UnlockOwner())
    }
}

/// The extension's send, through the app's core (the app holds the core's
/// lock, so a second device cannot open in this process).
private struct CoreShareSender: ShareSending {
    let core: CoreService

    func send(items: [SharedItem], text: String, to contacts: [String]) async throws -> ShareOutcome {
        let inputs = try items.map { item -> QueuedInput in
            guard case .ready(let url, _) = item.state else { throw ShareSendError.notReady }
            let (width, height) = item.queuedSize
            return QueuedInput(path: url.path, kind: item.kind, fileName: item.fileName, mime: item.mime,
                               width: width, height: height)
        }
        var sent: [String] = []
        do {
            if inputs.isEmpty {
                for contact in contacts {
                    _ = try await core.send(text, to: contact)
                    sent.append(contact)
                }
            } else {
                _ = try await core.queueAttachments(inputs, to: contacts, caption: text)
            }
        } catch BarkingError.Locked {
            throw ShareSendError.busy(sent: sent)
        } catch {
            throw ShareSendError.failed(sent: sent)
        }
        return .sent
    }
}

private struct CoreShareTargets: ShareTargetsLoading {
    let core: CoreService
    func targets() async throws -> [ShareTarget] { try await core.shareTargets() }
}

/// No Face ID on the test runner. The locked sheet asks at once as it
/// shows: that first check is refused, as a cancelled Face ID, so the
/// locked view stays; "Unlock" then succeeds.
private actor UnlockOwner: OwnerChecking {
    private var asked = false

    func check(reason: String) async -> Bool {
        defer { asked = true }
        return asked
    }
}

/// The sheet over the chats; it closes on Send or Cancel, then the app
/// prepares what was queued.
struct UITestShareSheet: View {
    @State private var model: ShareModel
    let onEnd: (ShareEnd) -> Void

    init(core: CoreService, onEnd: @escaping (ShareEnd) -> Void) {
        _model = State(initialValue: UITestShare.model(core: core))
        self.onEnd = onEnd
    }

    var body: some View {
        ShareView(model: model) { end in onEnd(end) }
            .task { await model.start((try? UITestShare.sampleItems()) ?? []) }
    }
}
#endif
