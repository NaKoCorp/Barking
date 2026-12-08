import BarkingKit
import LinkPresentation
import Observation
import OSLog
import QuickLook
import SwiftUI
import UIKit

enum FileExportError: Error, Equatable {
    /// The component would not be one name directly in its folder.
    case outside
}

/// The copy a file is opened from (plan partie F, open question 1): Quick
/// Look and the share sheet show a file's name and type from its path, so
/// the core's `…/file` is cloned under its cleaned name, as one path
/// component, in a fresh folder of `SharedPaths.preparing`. That copy is
/// the one place a received name becomes a path; it is checked to stay in
/// its folder, and the folder goes once the file is closed (or at the next
/// launch, which empties `preparing`).
enum FileExport {
    /// `<root>/<UUID>/<component>`: a clone of `source` (the same volume),
    /// protected like the rest of `preparing`. `name` and `mime` are the
    /// received, untrusted ones (`FileName.exportComponent`). Nothing is
    /// left behind when it throws.
    static func copy(of source: URL, name: String?, mime: String, into root: URL) throws -> URL {
        let folder = root.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        let url = try confined(FileName.exportComponent(name, mime: mime), in: folder)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false)
        do {
            try SharedPaths.protect(folder)
            try FileManager.default.copyItem(at: source, to: url)
            try SharedPaths.protect(url)
        } catch {
            try? FileManager.default.removeItem(at: folder)
            throw error
        }
        return url
    }

    /// `component` as the one name directly in `folder`; `.outside` for
    /// anything else (a separator, an empty name, `.` or `..`). The checks
    /// stand on their own, whatever produced `component`.
    static func confined(_ component: String, in folder: URL) throws -> URL {
        guard !component.isEmpty, component != ".", component != "..",
              !component.contains("/"), !component.unicodeScalars.contains("\0") else {
            throw FileExportError.outside
        }
        let url = folder.appending(path: component, directoryHint: .notDirectory)
        guard url.lastPathComponent == component,
              url.deletingLastPathComponent().standardizedFileURL.pathComponents
                  == folder.standardizedFileURL.pathComponents else {
            throw FileExportError.outside
        }
        return url
    }

    /// Removes the folder of the copy at `url`, only when that folder is
    /// directly under `root`; anything else is left.
    static func remove(_ url: URL, root: URL) {
        let folder = url.standardizedFileURL.deletingLastPathComponent()
        guard folder.deletingLastPathComponent().pathComponents == root.standardizedFileURL.pathComponents
        else { return }
        try? FileManager.default.removeItem(at: folder)
    }
}

/// Opens a received (or my sent) file (plan partie F, Decisions "opening"):
/// Quick Look on a confined copy (`FileExport`), or the share sheet for web
/// content (open question 2: no page loads, no script runs on a tap). The
/// routing is `FileType.isWeb`, the decision the bubble's icon shows. One
/// file at a time; its copy goes when it closes, or when its message (or
/// the file, an ephemeral erased) is gone.
@MainActor @Observable
final class FileOpener {
    /// The copy Quick Look shows.
    var preview: URL?
    /// The copy the share sheet offers (web content).
    var share: URL?
    /// The file the last `open` could not open: "Couldn’t open this file"
    /// under that bubble only (P12), until the next `open`.
    private(set) var failed: (messageId: Int64, index: UInt8)?
    /// The file shown, Quick Look or the share sheet.
    private(set) var opened: (messageId: Int64, index: UInt8)?
    /// The share sheet's header: the cleaned name and the bubble's symbol.
    private(set) var shareTitle = ""
    private(set) var shareSymbol = "doc"

    @ObservationIgnored private let root: () throws -> URL
    /// The copy shown and the root it was made under.
    @ObservationIgnored private var copy: (url: URL, root: URL)?
    /// Bumped at each open: a watch of an earlier file stops.
    @ObservationIgnored private var generation = 0

    nonisolated private static let log = Logger(subsystem: "barking", category: "file-opener")

    init(root: @escaping () throws -> URL = { try SharedPaths.preparing }) {
        self.root = root
    }

    /// Opens file `info` of message `messageId`, complete here only (its
    /// `path`); without one, nothing happens.
    func open(_ info: AttachmentInfo, messageId: Int64) {
        // Written only when it changes: every row reads it, and a needless
        // write redraws them all (the short list then lost its bottom
        // anchor and scrolled out of view, iOS 27.2 simulator).
        if failed != nil { failed = nil }
        guard let path = info.path else { return }
        if opened != nil {
            preview = nil
            share = nil
            closeCopy()
        }
        generation += 1
        do {
            let base = try root()
            let url = try FileExport.copy(of: URL(fileURLWithPath: path), name: info.fileName, mime: info.mime,
                                          into: base)
            copy = (url, base)
            opened = (messageId, info.index)
            if FileType.isWeb(name: info.fileName, mime: info.mime) {
                shareTitle = info.fileName.flatMap(FileName.clean) ?? url.lastPathComponent
                shareSymbol = FileBubble.symbol(info: info, local: nil)
                share = url
            } else {
                preview = url
            }
        } catch {
            failed = (messageId, info.index)
            Self.log.error("file open failed: \((error as NSError).code, privacy: .public)")
        }
    }

    /// Quick Look or the share sheet went from `url`: its copy goes. Only
    /// when `url` is still the copy shown: a binding's late `onChange` for
    /// a file another `open` already replaced leaves the new one alone.
    /// Called again when `closeIfGone` cleared the binding, it does nothing
    /// more.
    func closed(_ url: URL) {
        guard copy?.url == url else { return }
        closeCopy()
    }

    /// The copy shown goes, whichever it is.
    private func closeCopy() {
        if let copy { FileExport.remove(copy.url, root: copy.root) }
        copy = nil
        opened = nil
    }

    /// Closes the file shown once its message is not among `items`, or
    /// its file is no longer here (an ephemeral erased, an expired file).
    func closeIfGone(_ items: [ConversationModel.Item]) {
        guard let opened else { return }
        let attachment = items.first { $0.id == opened.messageId }?.attachments.first { $0.index == opened.index }
        guard attachment?.path == nil else { return }
        preview = nil
        share = nil
        closeCopy()
    }

    /// `closeIfGone` on `model`'s items for as long as a file is shown.
    /// The model is observed, not the view: Quick Look and the share sheet
    /// cover it, and a covered view's `onChange` may run only once they
    /// are gone (as `VideoPlayback.closeWhenGone`). Ids and paths are
    /// watched: an erased file can leave its row.
    func closeWhenGone(in model: ConversationModel) {
        watch(generation, model)
    }

    private func watch(_ generation: Int, _ model: ConversationModel) {
        guard opened != nil, generation == self.generation else { return }
        withObservationTracking {
            _ = model.items.map { ($0.id, $0.attachments.map(\.path)) }
        } onChange: { [weak self, weak observed = model] in
            let opener = self
            let conversation = observed
            Task { @MainActor in opener?.rewatch(generation, conversation) }
        }
        closeIfGone(model.items)
    }

    private func rewatch(_ generation: Int, _ model: ConversationModel?) {
        guard let model else {
            // Defensive: the model was freed between its change and this
            // task. The conversation view holds it and this opener alike,
            // so in the app this does not happen; if it ever does, nothing
            // watches the file any more, so it closes.
            if generation == self.generation, opened != nil {
                preview = nil
                share = nil
                closeCopy()
            }
            return
        }
        watch(generation, model)
    }
}

extension View {
    /// Quick Look bound to `opener.preview` and the share sheet to
    /// `opener.share`; when either goes back to nil, the copy goes.
    func fileOpener(_ opener: FileOpener) -> some View {
        modifier(FileOpenerPresentations(opener: opener))
    }
}

private struct FileOpenerPresentations: ViewModifier {
    @Bindable var opener: FileOpener

    func body(content: Content) -> some View {
        content
            .quickLookPreview($opener.preview)
            .onChange(of: opener.preview) { old, new in if new == nil, let old { opener.closed(old) } }
            .onChange(of: opener.share) { old, new in if new == nil, let old { opener.closed(old) } }
            .background {
                ShareSheetHost(opener: opener, share: opener.share, title: opener.shareTitle,
                               symbol: opener.shareSymbol)
                    .frame(width: 0, height: 0)
                    .accessibilityHidden(true)
            }
    }
}

/// Presents the share sheet through UIKit, from the top screen: in a
/// SwiftUI sheet, an activity's end would leave a blank sheet behind
/// (pre-flight P16). Zero-sized; it only watches `share`.
private struct ShareSheetHost: UIViewControllerRepresentable {
    let opener: FileOpener
    let share: URL?
    let title: String
    let symbol: String

    @MainActor
    final class Coordinator {
        weak var sheet: UIActivityViewController?
        /// The screen it was presented from, which dismisses it.
        weak var presenter: UIViewController?
        /// The copy it offers.
        var item: URL?
    }

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIViewController(context: Context) -> UIViewController { UIViewController() }

    func updateUIViewController(_ host: UIViewController, context: Context) {
        let coordinator = context.coordinator
        guard let share else {
            // Closed from here (`closeIfGone`): the sheet goes too.
            if coordinator.sheet != nil {
                coordinator.sheet = nil
                Self.dismiss(from: coordinator.presenter)
            }
            coordinator.item = nil
            return
        }
        if coordinator.sheet != nil, coordinator.item == share { return }
        if coordinator.sheet != nil {
            // Another file: the one offered goes first.
            coordinator.sheet = nil
            Self.dismiss(from: coordinator.presenter)
        }
        coordinator.item = share
        let sheet = UIActivityViewController(
            activityItems: [FileShareItem(url: share, title: title, symbol: symbol)], applicationActivities: nil)
        let opener = self.opener
        // Saved, copied, cancelled or swiped away: the copy goes. The sheet
        // is held weakly: it holds this handler.
        sheet.completionWithItemsHandler = { [weak offered = sheet] _, _, _, _ in
            MainActor.assumeIsolated {
                guard let offered, coordinator.sheet === offered else { return }
                coordinator.sheet = nil
                opener.share = nil
            }
        }
        coordinator.sheet = sheet
        // Out of SwiftUI's update. Closed before it was up, it goes as soon
        // as it is; with no screen to present from, the binding goes back
        // to nil, and the copy with it.
        Task { @MainActor in
            guard coordinator.sheet === sheet else { return }
            guard let top = Self.topmost(from: host) else {
                coordinator.sheet = nil
                opener.share = nil
                return
            }
            if let popover = sheet.popoverPresentationController {
                popover.sourceView = top.view
                popover.sourceRect = CGRect(x: top.view.bounds.midX, y: top.view.bounds.midY, width: 0, height: 0)
                popover.permittedArrowDirections = []
            }
            coordinator.presenter = top
            top.present(sheet, animated: !UITestFlags.noAnimations) {
                if coordinator.sheet !== sheet { Self.dismiss(from: top) }
            }
            // Refused (the screen was presenting or leaving meanwhile):
            // nothing shows and no completion will come, so the binding
            // goes back to nil, and the copy with it.
            if top.presentedViewController !== sheet {
                coordinator.sheet = nil
                coordinator.presenter = nil
                opener.share = nil
            }
        }
    }

    /// Dismisses what `presenter` presents.
    private static func dismiss(from presenter: UIViewController?) {
        guard let presenter, let shown = presenter.presentedViewController, !shown.isBeingDismissed else { return }
        presenter.dismiss(animated: !UITestFlags.noAnimations)
    }

    /// The screen on top of `host`'s window, which presents.
    private static func topmost(from host: UIViewController) -> UIViewController? {
        guard var top = host.view.window?.rootViewController
            ?? UIApplication.shared.connectedScenes.compactMap({ $0 as? UIWindowScene })
                .flatMap(\.windows).first(where: \.isKeyWindow)?.rootViewController
        else { return nil }
        while let next = top.presentedViewController, !next.isBeingDismissed { top = next }
        return top.isBeingDismissed ? nil : top
    }
}

/// The file the share sheet offers, with its own header: the cleaned name
/// and the type's symbol, given here so the sheet never reads the file to
/// draw one (no page rendered, nothing fetched; open question 2).
private final class FileShareItem: NSObject, UIActivityItemSource {
    private let url: URL
    private let title: String
    private let symbol: String

    init(url: URL, title: String, symbol: String) {
        self.url = url
        self.title = title
        self.symbol = symbol
    }

    func activityViewControllerPlaceholderItem(_ activityViewController: UIActivityViewController) -> Any { url }

    func activityViewController(_ activityViewController: UIActivityViewController,
                                itemForActivityType activityType: UIActivity.ActivityType?) -> Any? { url }

    func activityViewControllerLinkMetadata(_ activityViewController: UIActivityViewController) -> LPLinkMetadata? {
        let metadata = LPLinkMetadata()
        metadata.title = title
        if let icon = Self.icon(symbol) { metadata.iconProvider = NSItemProvider(object: icon) }
        return metadata
    }

    /// The symbol drawn into a bitmap: given as a symbol, the header left
    /// its square empty.
    private static func icon(_ symbol: String) -> UIImage? {
        let configuration = UIImage.SymbolConfiguration(pointSize: 40, weight: .semibold)
        guard let glyph = UIImage(systemName: symbol, withConfiguration: configuration)?
            .withTintColor(.secondaryLabel, renderingMode: .alwaysOriginal) else { return nil }
        let side: CGFloat = 80
        return UIGraphicsImageRenderer(size: CGSize(width: side, height: side)).image { _ in
            glyph.draw(at: CGPoint(x: (side - glyph.size.width) / 2, y: (side - glyph.size.height) / 2))
        }
    }
}
