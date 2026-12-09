import BarkingKit
import SwiftUI

/// What a file bubble shows (plan partie F, Decisions "file bubble"): the
/// transfer phases win, and a file opens only once it is `Ready` (or
/// `Sent`, mine) with its file here (Open question 6: my uploading file
/// shows the ring and cancel, and does not open).
enum FileBubbleContent: Equatable {
    /// The type square; a tap opens the file.
    case open
    /// Uploading, downloading or to download.
    case transfer(AlbumPhase)
    case failed
    case expired(asksLeft: UInt8)
    case unavailable
    /// Mine, before the core has it.
    case preparing
    /// Shared, not prepared by the app yet (partie G): "Preparing", with the
    /// album's cancel (C-T10), which erases its message.
    case queued
}

/// A message whose only attachment, or only local item, is a file (spec
/// partie H "Fichier"): `[44 pt type square] 8 pt [name, two lines,
/// truncated in the middle / EXT · size in mono]` in the usual bubble, the
/// caption under it. The name is fixed for the message's life and, below
/// AX1, the meta line has a fixed height per text size, so nothing moves
/// between phases; "Couldn’t open this file" takes the meta line's slot
/// (C#3). From AX1 the meta wraps: a transfer line or the error may grow
/// this one bubble (controller ruling (c)). A file inside a
/// mixed album keeps `AlbumBubble`'s `doc` tile.
/// VoiceOver reads it as one element from the conversation's row: this
/// view gives the label (`FileBubble.spoken`), the row its value, hint and
/// actions.
struct FileBubble: View {
    let info: AttachmentInfo?
    let local: LocalItem?
    let outgoing: Bool
    let phase: AlbumPhase
    let caption: String
    var quote: QuoteLine?
    var highlighted = false
    /// What the last "Ask again" got.
    var askOutcome: AskOutcome?
    /// The opener could not open this file (P12): said in the meta slot.
    var openFailed = false
    var onQuote: () -> Void = {}
    /// A tap on an openable file: Quick Look, or the share sheet for web
    /// content (Task 7's `FileOpener`).
    var onOpen: () -> Void = {}
    let onAction: (AlbumAction) -> Void

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.locale) private var locale
    /// One line of meta at this text size below AX1: the same in every phase.
    @ScaledMetric(relativeTo: .caption) private var metaHeight: CGFloat = 18

    /// The square, 8 pt, then the name and its line.
    static let maxContentWidth: CGFloat = 44 + 8 + 212

    /// The meta line's widest: under the name below AX1, under the square
    /// (the bubble's whole width) from AX1.
    static func metaWidth(wraps: Bool) -> CGFloat {
        wraps ? maxContentWidth : maxContentWidth - square - 8
    }
    private static let square: CGFloat = 44

    var body: some View {
        let shape = Bubble.shape(outgoing: outgoing)
        VStack(alignment: .leading, spacing: 8) {
            if let quote {
                if quote.available {
                    QuoteView(line: quote, outgoing: outgoing).onTapGesture(perform: onQuote)
                } else {
                    QuoteView(line: quote, outgoing: outgoing)
                }
            }
            row
            if !caption.isEmpty {
                // `body-large`, the chat text's role; the row's value says it.
                Text(caption).font(.bBodyLarge)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityHidden(true)
            }
        }
        .frame(maxWidth: Self.maxContentWidth, alignment: .leading)
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .foregroundStyle(outgoing ? Color.onMedia : Color.fg)
        .background(outgoing ? Color.accentFill : Color.surfaceCard, in: shape)
        .overlay(shape.stroke(outgoing ? Color.clear : Color.border, lineWidth: 1))
        .overlay {
            shape.stroke(outgoing ? Color.fg : Color.accent, lineWidth: 3).opacity(highlighted ? 1 : 0)
                .animation(highlighted ? nil : Motion.gated(Motion.highlight, reduceMotion: reduceMotion),
                           value: highlighted)
                .allowsHitTesting(false)
        }
        .contentShape(.contextMenuPreview, shape)
    }

    // MARK: The row

    private var content: FileBubbleContent { Self.content(info: info, local: local, phase: phase) }

    /// From `accessibility1`, the meta line wraps under the name.
    private var wraps: Bool { dynamicTypeSize >= .accessibility1 }

    private var row: some View {
        let content = content
        let strings = Bundle.strings(for: locale)
        let spoken = Self.spoken(content: content, name: Self.name(info: info, local: local),
                                 bytes: Self.bytes(info: info, local: local), outgoing: outgoing,
                                 webContent: Self.webContent(info: info, local: local), askOutcome: askOutcome,
                                 bundle: strings, locale: locale)
        // The name never changes during a message's life and, below AX1,
        // the meta slot (`rows`: a failed open takes it) is one line of
        // fixed height under the name: the phases do not move the bubble.
        // From AX1 the slot goes under the square, the bubble's whole width
        // (`metaWidth`), and takes the lines it needs: a transfer line or a
        // failed open may grow this one bubble (controller ruling (c)).
        return VStack(alignment: .leading, spacing: 2) {
            HStack(alignment: .top, spacing: 8) {
                ZStack {
                    control(content)
                        .id(Self.identifier(content))
                        .transition(.opacity)
                }
                .frame(width: Self.square, height: Self.square)
                .barkingAnimation(Motion.feedback, value: Self.identifier(content))
                // One element: the row's actions stand for these controls.
                .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: Self.displayName(info: info, local: local, locale: locale))
                        .font(.bBody)
                        .lineLimit(2)
                        .truncationMode(.middle)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if !wraps { metaSlot(content, strings: strings) }
                }
                .accessibilityHidden(true)
            }
            if wraps {
                metaSlot(content, strings: strings).accessibilityHidden(true)
            }
        }
        .opacity(content == .unavailable ? 0.5 : 1)
        .contentShape(.rect)
        .onTapGesture { tapped(content) }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(verbatim: spoken.label))
    }

    /// The meta line, or the failed open in its place, in `MetaLine`.
    private func metaSlot(_ content: FileBubbleContent, strings: Bundle) -> some View {
        Group {
            if Self.rows(content, openFailed: openFailed).contains(.meta(.error)) {
                Text(verbatim: Self.errorText(bundle: strings, locale: locale)).font(.attachmentWords)
                    .foregroundStyle(outgoing ? Color.onMedia : Color.warnFg)
                    .frame(maxWidth: .infinity, alignment: .leading)
            } else {
                meta(content, strings: strings)
            }
        }
        .modifier(MetaLine(wraps: wraps, height: metaHeight))
    }

    /// A tap on the bubble: open it, or its transfer's action; never a
    /// cancel (that one has its own button).
    private func tapped(_ content: FileBubbleContent) {
        switch Self.defaultAction(content, askOutcome: askOutcome) {
        case .open?: onOpen()
        case .album(let action)?: onAction(action)
        case nil: break
        }
    }

    // MARK: The control slot

    /// The slot is the type square in every state (H-V6): a ring sits
    /// inside it, never replacing it with a circle.
    @ViewBuilder private func control(_ content: FileBubbleContent) -> some View {
        let symbol = Self.symbol(info: info, local: local)
        let slot = Self.slot(content)
        Group {
            switch slot {
            case .type(let dimmed):
                // Expired or unavailable: nothing to open; the type stays,
                // dimmed, where it always is.
                glyph(symbol).opacity(dimmed ? 0.4 : 1)
            case .download:
                Button { onAction(.download) } label: { glyph("arrow.down").contentShape(.rect) }
                    .buttonStyle(.plain)
                    .accessibilityLabel(Text("Download"))
            case .ring:
                let fraction: Double = switch content {
                case .transfer(.uploading(let done, let total)), .transfer(.downloading(let done, let total)):
                    total > 0 ? min(1, Double(done) / Double(total)) : 0
                default: 0
                }
                cancel { Ring(fraction: fraction, diameter: Self.ring, style: Self.ringStyle) { cross } }
            case .shortRing(cancel: true):
                cancel { PreparingRing(diameter: Self.ring, style: Self.ringStyle) { cross } }
            case .shortRing(cancel: false):
                // No disc: the ring turns around the type's glyph, which
                // stays in view.
                ZStack {
                    glyph(symbol)
                    PreparingRing(diameter: Self.ring, style: Self.ringStyle, filled: false)
                }
            case .retry:
                Button { onAction(.retry) } label: {
                    Image(systemName: "arrow.clockwise").font(.bSymbol(17, weight: .semibold, maximum: 26))
                        .foregroundStyle(Color.warnFg)
                        .frame(width: Self.square, height: Self.square)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Text("Retry"))
            }
        }
        .frame(width: Self.square, height: Self.square)
        .background {
            switch Self.ground(slot) {
            case .square(let radius): RoundedRectangle(cornerRadius: radius).fill(Color.surfaceAlt)
            case .warn(let radius):
                RoundedRectangle(cornerRadius: radius).fill(Color.warnBg)
                    .overlay(RoundedRectangle(cornerRadius: radius).stroke(Color.warnBorder, lineWidth: 1))
            }
        }
    }

    /// The ring inside the square, 4 pt from its edges.
    private static let ring: CGFloat = 36
    /// The ring sits on the `surfaceAlt` square, never on the bubble's
    /// fill: the incoming neutral style, in either direction.
    private static let ringStyle = RingStyle.neutral(outgoing: false)

    /// The cancel in the ring: a 17 pt `xmark`, the ring's glyph colour.
    private var cross: some View {
        Image(systemName: "xmark").font(.bSymbol(17, weight: .semibold, maximum: 26))
    }

    /// The whole 44 pt square cancels.
    private func cancel(@ViewBuilder _ label: () -> some View) -> some View {
        Button { onAction(.cancel) } label: {
            label().frame(width: Self.square, height: Self.square).contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text("Cancel"))
    }

    /// A 17 pt symbol in `fgMuted`, on the slot's square.
    private func glyph(_ symbol: String) -> some View {
        Image(systemName: symbol).font(.bSymbol(17, weight: .semibold, maximum: 26))
            .foregroundStyle(Color.fgMuted)
            .frame(width: Self.square, height: Self.square)
    }

    // MARK: The meta line

    @ViewBuilder private func meta(_ content: FileBubbleContent, strings: Bundle) -> some View {
        let muted = outgoing ? Color.onMedia : Color.fgMuted
        // From `accessibility1` the pieces stack: side by side, "Expired"
        // broke as "Ex-/pired" beside "Ask again" (AX3). Every other state
        // is one piece, wrapped by `MetaLine`.
        let line = wraps ? AnyLayout(VStackLayout(alignment: .leading, spacing: 2))
                         : AnyLayout(HStackLayout(spacing: 6))
        line {
            switch content {
            case .open:
                let meta = Self.meta(info: info, local: local, bundle: strings, locale: locale)
                Text(VideoMeta(text: meta.text, figures: meta.figures).styled)
            case .transfer(.uploading(let done, let total)), .transfer(.downloading(let done, let total)):
                // The progress takes the size's place.
                let progress = ByteText.progress(done: done, total: total, bundle: strings, locale: locale)
                let figures = [FileType.extensionLabel(Self.name(info: info, local: local)), progress].compactMap { $0 }
                Text(VideoMeta(text: figures.joined(separator: " · "), figures: figures).styled).monospacedDigit()
            case .transfer(let transfer):
                AlbumOverlay.tapToDownload(transfer, bundle: strings, locale: locale)
            case .preparing, .queued:
                Text("Preparing").font(.attachmentWords)
            case .failed:
                Text("Retry").font(.attachmentWords).foregroundStyle(outgoing ? Color.onMedia : Color.warnFg)
            case .expired(let asksLeft):
                Text("Expired").font(.attachmentWords)
                if AlbumBubble.canAsk(asksLeft: asksLeft, outcome: askOutcome) {
                    Button { onAction(.askAgain) } label: {
                        Text("Ask again").font(BarkingFont.sans(.footnote, size: 13, weight: .semibold))
                            .foregroundStyle(outgoing ? Color.onMedia : Color.accent)
                            .frame(minHeight: 44)
                            .contentShape(.rect)
                    }
                    .buttonStyle(.plain)
                    // A 44 pt target that does not make the line taller.
                    .padding(.vertical, -13)
                } else {
                    Text(AlbumOverlay.asked(askOutcome, asksLeft: asksLeft)).font(.attachmentWords)
                }
            case .unavailable:
                Text("No longer available").font(.attachmentWords)
            }
        }
        .foregroundStyle(muted)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// What the meta slot of a file or voice bubble says: its state's line, or
/// the error that takes its place (C#2, C#3).
enum MetaSlot: Equatable {
    case state
    case error
}

/// The meta line of a file or voice bubble: one line of fixed height, or,
/// from `accessibility1`, as many lines as it needs (C#7).
struct MetaLine: ViewModifier {
    let wraps: Bool
    let height: CGFloat

    func body(content: Content) -> some View {
        if wraps {
            content.lineLimit(nil).fixedSize(horizontal: false, vertical: true)
        } else {
            content.lineLimit(1).minimumScaleFactor(0.7).frame(height: height)
        }
    }
}

// MARK: The model (pure; tests read it)

extension FileBubble {
    /// The message's lone file: its local item while it is prepared, else
    /// its one attachment. Nil when it is not a file alone.
    static func lone(attachments: [AttachmentInfo], preparing: [LocalItem]?)
        -> (info: AttachmentInfo?, local: LocalItem?)? {
        if let preparing {
            guard preparing.count == 1, let only = preparing.first, only.kind == .file else { return nil }
            return (nil, only)
        }
        guard attachments.count == 1, let only = attachments.first, only.kind == .file else { return nil }
        return (only, nil)
    }

    /// Transfer phases win; `.open` iff the album is ready (Ready, or Sent
    /// for mine) and its file is here. Ready without a file is unavailable.
    static func content(info: AttachmentInfo?, local: LocalItem?, phase: AlbumPhase) -> FileBubbleContent {
        if local != nil { return .preparing }
        if info?.phase == .preparing { return .queued }
        switch phase {
        case .preparing: return .preparing
        case .uploading, .downloading, .toDownload: return .transfer(phase)
        case .failed: return .failed
        case .expired(let asksLeft): return .expired(asksLeft: asksLeft)
        case .unavailable: return .unavailable
        case .ready: return info?.path != nil ? .open : .unavailable
        }
    }

    /// The file's name, cleaned again here (defence in depth); nil when it
    /// has none or nothing is left of it.
    static func name(info: AttachmentInfo?, local: LocalItem?) -> String? {
        (info?.fileName ?? local?.fileName).flatMap(FileName.clean)
    }

    /// The received MIME (untrusted), or, for mine before the core has it,
    /// the one its name gives.
    static func mime(info: AttachmentInfo?, local: LocalItem?) -> String {
        info?.mime ?? FilePreparer.mime(forName: local?.fileName)
    }

    /// The file's size: the reference's, or my copy's once known.
    static func bytes(info: AttachmentInfo?, local: LocalItem?) -> UInt64? {
        info?.size ?? local?.bytes
    }

    /// The name the bubble shows: the cleaned name, else the kit's "File"
    /// (the kit's word in `locale`; no app bundle is read).
    static func displayName(info: AttachmentInfo?, local: LocalItem?, locale: Locale = .current) -> String {
        name(info: info, local: local) ?? AttachmentKind.file.oneItemName(locale: locale)
    }

    /// "PDF · 2.3 MB": the extension and the size, both figures (Fira);
    /// either alone when the other is missing.
    static func meta(info: AttachmentInfo?, local: LocalItem?, bundle: Bundle = .main,
                     locale: Locale = .current) -> (text: String, figures: [String]) {
        let figures = [FileType.extensionLabel(name(info: info, local: local)),
                       bytes(info: info, local: local).map { ByteText.size($0, bundle: bundle, locale: locale) }]
            .compactMap { $0 }
        return (figures.joined(separator: " · "), figures)
    }

    /// Web content (its export extension or its MIME): a tap shares it.
    static func webContent(info: AttachmentInfo?, local: LocalItem?) -> Bool {
        FileType.isWeb(name: info?.fileName ?? local?.fileName, mime: mime(info: info, local: local))
    }

    /// The type square's symbol; web content always shows the code symbol,
    /// so the icon says what a tap does.
    static func symbol(info: AttachmentInfo?, local: LocalItem?) -> String {
        if webContent(info: info, local: local) { return "chevron.left.forwardslash.chevron.right" }
        return FileType.symbol(name: name(info: info, local: local), mime: mime(info: info, local: local))
    }

    /// A row of the column beside the type square.
    enum Row: Equatable {
        case name
        case meta(MetaSlot)
    }

    /// The column beside the square: the name and the meta slot in every
    /// phase. A failed open (only an openable file has one) takes the meta
    /// slot; no row is added, so below AX1 the bubble keeps its height (C#3).
    static func rows(_ content: FileBubbleContent, openFailed: Bool) -> [Row] {
        [.name, .meta(content == .open && openFailed ? .error : .state)]
    }

    /// "Couldn’t open this file", in the meta slot.
    static func errorText(bundle: Bundle, locale: Locale) -> String {
        String(localized: "Couldn’t open this file", bundle: bundle, locale: locale)
    }

    /// What VoiceOver offers on the bubble.
    enum Action: Hashable {
        /// Quick Look, or the share sheet for web content.
        case open
        case album(AlbumAction)
    }

    /// The named actions: "Open" on an openable file; else the album's
    /// transfer actions (cancel a named action only, C-T10).
    static func actions(_ content: FileBubbleContent, askOutcome: AskOutcome?) -> [Action] {
        switch content {
        case .open: [.open]
        case .transfer(let phase): AlbumBubble.actions(phase, askOutcome: askOutcome).map { .album($0) }
        case .failed: [.album(.retry)]
        case .expired(let asksLeft):
            AlbumBubble.actions(.expired(asksLeft: asksLeft), askOutcome: askOutcome).map { .album($0) }
        case .queued: [.album(.cancel)]
        case .unavailable, .preparing: []
        }
    }

    /// The bubble's tap and VoiceOver's double-tap: open, else download,
    /// retry or ask again. Never a cancel.
    static func defaultAction(_ content: FileBubbleContent, askOutcome: AskOutcome?) -> Action? {
        switch content {
        case .open: .open
        case .transfer(let phase): AlbumBubble.tapAction(phase, askOutcome: askOutcome).map { .album($0) }
        case .failed: .album(.retry)
        case .expired(let asksLeft):
            AlbumBubble.tapAction(.expired(asksLeft: asksLeft), askOutcome: askOutcome).map { .album($0) }
        case .unavailable, .preparing, .queued: nil
        }
    }

    /// An action's name, as VoiceOver says it.
    static func actionName(_ action: Action, bundle: Bundle, locale: Locale) -> String {
        switch action {
        case .open: String(localized: "Open", bundle: bundle, locale: locale)
        case .album(.download): String(localized: "Download", bundle: bundle, locale: locale)
        case .album(.cancel): String(localized: "Cancel", bundle: bundle, locale: locale)
        case .album(.retry): String(localized: "Retry", bundle: bundle, locale: locale)
        case .album(.askAgain): String(localized: "Ask again", bundle: bundle, locale: locale)
        }
    }

    /// What VoiceOver says of the bubble (plan Decisions "VoiceOver").
    /// Label: "Fichier, Rapport final.pdf, 2,3 mégaoctets". Value: the state,
    /// agreed with « fichier » in French ("téléchargé", "envoyé", "expiré").
    /// Hint: what a double-tap does ("…partager le fichier" for web
    /// content); nil when it does nothing. Actions: in the row's order.
    static func spoken(content: FileBubbleContent, name: String?, bytes: UInt64?, outgoing: Bool,
                       webContent: Bool, askOutcome: AskOutcome? = nil, bundle: Bundle,
                       locale: Locale) -> (label: String, value: String, hint: String?, actions: [Action]) {
        let kind = name.map { String(localized: "File, \($0)", bundle: bundle, locale: locale) }
            ?? AttachmentKind.file.oneItemName(locale: locale)
        let label = [kind, bytes.map { ByteText.spoken($0, bundle: bundle, locale: locale) }]
            .compactMap { $0 }.joined(separator: ", ")
        let value: String = switch content {
        case .open: outgoing ? String(localized: "file.state.sent", bundle: bundle, locale: locale)
            : String(localized: "file.state.downloaded", bundle: bundle, locale: locale)
        case .transfer(let phase): state(phase, outgoing: outgoing, bundle: bundle, locale: locale)
        case .failed: state(.failed, outgoing: outgoing, bundle: bundle, locale: locale)
        case .expired: String(localized: "file.state.expired", bundle: bundle, locale: locale)
        case .unavailable: state(.unavailable, outgoing: outgoing, bundle: bundle, locale: locale)
        case .preparing, .queued: state(.preparing(progress: nil), outgoing: outgoing, bundle: bundle, locale: locale)
        }
        let hint: String? = switch defaultAction(content, askOutcome: askOutcome) {
        case .open?: webContent ? String(localized: "Double-tap to share the file", bundle: bundle, locale: locale)
            : String(localized: "Double-tap to open the file", bundle: bundle, locale: locale)
        case .album(.download)?: String(localized: "Double-tap to download", bundle: bundle, locale: locale)
        case .album(.retry)?: String(localized: "Double-tap to retry", bundle: bundle, locale: locale)
        case .album(.askAgain)?: String(localized: "Double-tap to ask again", bundle: bundle, locale: locale)
        // `defaultAction` never returns a cancel; the case only keeps the
        // switch exhaustive over `Action`.
        case .album(.cancel)?, nil: nil
        }
        return (label, value, hint, actions(content, askOutcome: askOutcome))
    }

    private static func state(_ phase: AlbumPhase, outgoing: Bool, bundle: Bundle, locale: Locale) -> String {
        AlbumPhase.state(phase, count: 1, mixed: false, outgoing: outgoing, bundle: bundle, locale: locale)
    }

    /// What the type square holds.
    enum Slot: Equatable {
        /// The type's symbol; dimmed when nothing opens.
        case type(dimmed: Bool)
        case download
        /// The determinate ring around a cancel.
        case ring
        /// The short indeterminate ring of « Préparation », around a cancel
        /// for a shared file not prepared yet (C#14).
        case shortRing(cancel: Bool)
        case retry
    }

    /// What the square is drawn on: `surfaceAlt`, or the warning's ground.
    enum Ground: Equatable {
        case square(radius: CGFloat)
        case warn(radius: CGFloat)
    }

    static func slot(_ content: FileBubbleContent) -> Slot {
        switch content {
        case .open: .type(dimmed: false)
        case .expired, .unavailable: .type(dimmed: true)
        case .transfer(.uploading), .transfer(.downloading): .ring
        case .transfer: .download
        case .preparing: .shortRing(cancel: false)
        case .queued: .shortRing(cancel: true)
        case .failed: .retry
        }
    }

    /// A `Radius.chip` square in every state (H-V6).
    static func ground(_ slot: Slot) -> Ground {
        slot == .retry ? .warn(radius: Radius.chip) : .square(radius: Radius.chip)
    }

    /// The bubble's state for UI tests (`fileBubble.<name>`).
    static func identifier(_ content: FileBubbleContent) -> String {
        let name = switch content {
        case .open: "open"
        case .transfer(.uploading): "uploading"
        case .transfer(.downloading): "downloading"
        case .transfer: "toDownload"
        case .failed: "failed"
        case .expired: "expired"
        case .unavailable: "unavailable"
        case .preparing: "preparing"
        case .queued: "queued"
        }
        return "fileBubble.\(name)"
    }
}

#if DEBUG
/// Files for the previews: no core, no file.
enum FilePreviewItems {
    static let long = "Compte rendu de la réunion du conseil d’administration du 14 décembre 2026, version finale.pdf"
    /// What a modified client might send; the bubble cleans it again.
    static let hostile = "Facture\u{202E}fdp.exe"

    static func info(_ phase: AttachmentPhase, name: String? = "Rapport final.pdf", mime: String = "application/pdf",
                     size: UInt64 = 2_411_725, done: UInt64 = 0, asksLeft: UInt8 = 3) -> AttachmentInfo {
        let hasFile = phase == .ready || phase == .sent || phase == .uploading
        return AttachmentInfo(index: 0, kind: .file, rawKind: 8, phase: phase, size: size, doneBytes: done,
                              mime: mime, width: 0, height: 0, durationMs: nil, waveform: nil, fileName: name,
                              blurhash: nil, path: hasFile ? "/tmp/preview-file" : nil, holders: 3, expiresAt: 0,
                              erasedAt: nil, originalBytes: size, stripped: 0, auto: false, asksLeft: asksLeft)
    }
}

private struct FilePreviewRow: View {
    let info: AttachmentInfo?
    var local: LocalItem?
    var outgoing = false
    var caption = ""
    var openFailed = false

    var body: some View {
        FileBubble(info: info, local: local, outgoing: outgoing,
                   phase: local != nil ? .preparing(progress: nil) : .of(info.map { [$0] } ?? [], preparing: false),
                   caption: caption, openFailed: openFailed, onAction: { _ in })
            .bubbleRow(outgoing: outgoing)
    }
}

#Preview("File, incoming") {
    PreviewMatrix {
        FilePreviewRow(info: FilePreviewItems.info(.ready))
        FilePreviewRow(info: FilePreviewItems.info(.ready, name: FilePreviewItems.long), caption: "Pour demain")
        FilePreviewRow(info: FilePreviewItems.info(.ready, name: FilePreviewItems.hostile,
                                                    mime: "application/octet-stream"))
        FilePreviewRow(info: FilePreviewItems.info(.ready, name: "page.html", mime: "text/html"))
        FilePreviewRow(info: FilePreviewItems.info(.toDownload, size: 12 << 20))
        FilePreviewRow(info: FilePreviewItems.info(.downloading, size: 48 << 20, done: 12 << 20))
        FilePreviewRow(info: FilePreviewItems.info(.failed))
        FilePreviewRow(info: FilePreviewItems.info(.expired))
        FilePreviewRow(info: FilePreviewItems.info(.unavailable))
    }
}

#Preview("File, outgoing") {
    PreviewMatrix {
        FilePreviewRow(info: nil, local: LocalItem(id: UUID(), kind: .file, width: 0, height: 0, blurhash: nil,
                                                   durationMs: nil, progress: nil, fileName: "Rapport final.pdf",
                                                   bytes: 2_411_725), outgoing: true)
        FilePreviewRow(info: FilePreviewItems.info(.uploading, size: 48 << 20, done: 12 << 20), outgoing: true)
        FilePreviewRow(info: FilePreviewItems.info(.sent, name: FilePreviewItems.long), outgoing: true)
        FilePreviewRow(info: FilePreviewItems.info(.sent, name: nil), outgoing: true)
        FilePreviewRow(info: FilePreviewItems.info(.failed), outgoing: true)
    }
}

#Preview("File, short name and couldn’t open") {
    PreviewMatrix {
        // One line of name, no blank space under the meta.
        FilePreviewRow(info: FilePreviewItems.info(.ready, name: "a.pdf", size: 18_000))
        FilePreviewRow(info: FilePreviewItems.info(.ready, name: "a.pdf", size: 18_000), openFailed: true)
        FilePreviewRow(info: FilePreviewItems.info(.ready), openFailed: true)
        FilePreviewRow(info: FilePreviewItems.info(.sent), outgoing: true, openFailed: true)
    }
}
#endif
