import BarkingKit
import SwiftUI

/// What the album's controls ask of the conversation (plan, Decisions
/// "album actions").
enum AlbumAction: Equatable {
    case download, cancel, retry, askAgain
}

/// An album in the conversation (spec partie H, "Bulles"): the grid of
/// `AlbumLayout` edge to edge in the bubble, each cell its BlurHash then its
/// photo or its video's poster, one transfer overlay for the whole album,
/// the caption under it. The bubble takes its final size from the items'
/// width and height before anything loads, so nothing in the thread moves
/// when a photo or a poster arrives.
/// VoiceOver reads it from the conversation's row (`AlbumPhase.spoken`):
/// the grid, its overlay and the caption are hidden here.
struct AlbumBubble: View {
    let items: [AttachmentInfo]
    /// My album while its items are prepared: their sizes, BlurHash and,
    /// for a video, its duration and compression.
    let preparing: [LocalItem]?
    let caption: String
    let outgoing: Bool
    let phase: AlbumPhase
    var quote: QuoteLine?
    var highlighted = false
    /// What the last "Ask again" got.
    var askOutcome: AskOutcome?
    var onQuote: () -> Void = {}
    /// A cell showing its photo was tapped: its position in `items`.
    let onOpen: (Int) -> Void
    /// A video cell that can play was tapped: its position in `items`.
    let onPlay: (Int) -> Void
    let onAction: (AlbumAction) -> Void

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize

    var body: some View {
        let shape = Bubble.shape(outgoing: outgoing)
        let cells = Self.cells(items: items, preparing: preparing, phase: phase)
        AlbumColumn(ratios: cells.map(\.ratio)) {
            if let quote {
                quoteView(quote).padding(8)
            }
            grid(cells)
                .layoutValue(key: AlbumGridKey.self, value: true)
            if !caption.isEmpty {
                // `body-large`, the chat text's role, as a text bubble.
                Text(caption).font(.bBodyLarge)
                    .padding(.horizontal, 12).padding(.vertical, 8)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityHidden(true)
            }
        }
        .foregroundStyle(outgoing ? Color.white : Color.fg)
        .background(outgoing ? Color.accentFill : Color.surfaceCard, in: shape)
        .clipShape(shape)
        .overlay(shape.stroke(outgoing ? Color.clear : Color.border, lineWidth: 1))
        .overlay {
            shape.stroke(outgoing ? Color.fg : Color.accent, lineWidth: 3).opacity(highlighted ? 1 : 0)
                .animation(highlighted ? nil : Motion.gated(Motion.highlight, reduceMotion: reduceMotion),
                           value: highlighted)
                .allowsHitTesting(false)
        }
        .contentShape(.contextMenuPreview, shape)
    }

    private func quoteView(_ quote: QuoteLine) -> some View {
        Group {
            if quote.available {
                QuoteView(line: quote, outgoing: outgoing).onTapGesture(perform: onQuote)
            } else {
                QuoteView(line: quote, outgoing: outgoing)
            }
        }
    }

    /// The cells (four at most, the fourth with "+N"), then the album's one
    /// overlay centred on them. A video's play button shows only when no
    /// transfer overlay does.
    private func grid(_ cells: [AlbumCellContent]) -> some View {
        let count = cells.count
        let overflow = Self.overflow(cells)
        let tapAction = Self.tapAction(phase, askOutcome: askOutcome)
        return AlbumGrid(ratios: cells.map(\.ratio)) {
            ForEach(Array(Self.shown(cells).enumerated()), id: \.offset) { index, cell in
                AlbumCell(content: cell, corners: AlbumLayout.cornerRadii(for: index, count: count),
                          overflow: index == 3 ? overflow : 0, phase: phase) {
                    if cell.plays {
                        onPlay(index)
                    } else if cell.opens {
                        onOpen(index)
                    } else if let tapAction {
                        onAction(tapAction)
                    }
                }
            }
        }
        // Photos are edge to edge: the 2 pt gaps show the bubble's own fill
        // (H-V16), so the photos read as laid in the bubble.
        .background(Self.gapFill(outgoing: outgoing))
        .overlay {
            // One plane under the centred overlay (H-V5): the gaps fade.
            if Self.veils(phase, cells: count) {
                Color.scrimSoft.allowsHitTesting(false)
            }
        }
        // The videos' durations over the veil, each in its cell's corner.
        .overlay { badges(cells, overflow: overflow) }
        .overlay {
            AlbumOverlay(phase: phase, askOutcome: askOutcome, queued: AlbumPhase.queued(items), onAction: onAction)
                .padding(8)
        }
        .accessibilityHidden(true)
    }

    /// Each video's duration at its cell's bottom trailing corner, and the
    /// fourth cell's "+N" at its centre, laid out as the cells are, above
    /// the grid's veil so they stay as readable as any text on a photo.
    private func badges(_ cells: [AlbumCellContent], overflow: Int) -> some View {
        AlbumGrid(ratios: cells.map(\.ratio)) {
            ForEach(Array(Self.shown(cells).enumerated()), id: \.offset) { index, cell in
                Color.clear.overlay {
                    if index == 3, overflow > 0 {
                        Text(verbatim: "+\(overflow)")
                            .font(BarkingFont.mono(.title2, size: 22, weight: .semibold))
                            .foregroundStyle(Color.onMedia)
                    }
                }
                .overlay(alignment: .bottomTrailing) {
                    if Self.showsBadge(cell, overflow: index == 3 ? overflow : 0, phase: phase,
                                       accessibilitySize: dynamicTypeSize.isAccessibilitySize),
                       let ms = cell.durationMs {
                        DurationBadge(ms: ms, inset: 8)
                    }
                }
            }
        }
        .allowsHitTesting(false)
    }
}

extension AlbumBubble {
    /// What one cell shows.
    struct CellContent: Equatable {
        /// nil: a kind this version does not know.
        let kind: AttachmentKind?
        let width: UInt16
        let height: UInt16
        let blurhash: String?
        /// The file: a ready photo or video, or my own sent one while kept.
        let path: String?
        /// Where a video's poster is drawn from: its file, else, until it
        /// is Ready, its head (a downloading video whose first chunk is on
        /// disk; a picture only, never played).
        let posterPath: String?
        let mime: String
        /// A video's length; nil hides its badge.
        let durationMs: UInt32?
        let animated: Bool
        /// Unavailable among others: dimmed, with "No longer available".
        let dimmed: Bool
        /// The longest side its picture is decoded at, whatever the cell's
        /// size: a shared item's source before the app prepares it.
        var maxPixel: Int?

        var ratio: CGFloat { AlbumLayout.ratio(width: width, height: height) }
        /// Its file is complete here.
        var ready: Bool { path != nil }
        /// A tap opens it: a photo or a video whose file is here.
        var opens: Bool { (kind == .photo || kind == .video) && path != nil && !dimmed }
        /// A tap plays it: a video that opens.
        var plays: Bool { kind == .video && opens }

        /// What its picture loads from, at `pixels`. Readiness is part of
        /// it: a poster that failed on the head is tried again on the file.
        func load(pixels: Int) -> Load {
            Load(path: posterPath ?? path, pixels: capped(pixels), animated: animated, ready: ready)
        }

        /// `pixels` within `maxPixel`.
        func capped(_ pixels: Int) -> Int { maxPixel.map { min($0, pixels) } ?? pixels }
    }

    /// A cell's picture load (its task's identity).
    struct Load: Equatable {
        let path: String?
        let pixels: Int
        let animated: Bool
        let ready: Bool
    }

    /// The cells of an album: the items being prepared, or the items.
    static func cells(items: [AttachmentInfo], preparing: [LocalItem]?, phase: AlbumPhase) -> [CellContent] {
        if let preparing {
            return preparing.map {
                CellContent(kind: $0.kind, width: $0.width, height: $0.height, blurhash: $0.blurhash, path: nil,
                            posterPath: nil, mime: "", durationMs: $0.durationMs, animated: false, dimmed: false)
            }
        }
        return items.map { info in
            if info.phase == .preparing {
                // Shared, not prepared yet (partie G): a small picture of
                // its source (a photo's, a video's first frame), never
                // opened; the source is not what will be sent.
                return CellContent(kind: info.kind, width: info.width, height: info.height, blurhash: nil, path: nil,
                                   posterPath: info.path, mime: info.mime, durationMs: info.durationMs,
                                   animated: false, dimmed: false, maxPixel: preparingPixels)
            }
            let dimmed = AlbumPhase.cellDimmed(info, in: phase)
            let gone = info.phase == .unavailable
            return CellContent(kind: info.kind, width: info.width, height: info.height, blurhash: info.blurhash,
                               path: gone ? nil : info.path,
                               posterPath: info.kind == .video && !gone ? info.path ?? info.headPath : nil,
                               mime: info.mime, durationMs: info.durationMs,
                               animated: info.mime == "image/gif", dimmed: dimmed)
        }
    }

    /// The cells shown: four at most.
    static func shown(_ cells: [CellContent]) -> [CellContent] { Array(cells.prefix(4)) }

    /// The "+N" over the fourth cell; 0 for none.
    static func overflow(_ cells: [CellContent]) -> Int { max(0, cells.count - 4) }

    /// A video cell shows its duration whenever it is known, in every state
    /// (H-V3: a recipient sees the length before downloading it), in its
    /// corner away from the centred overlay; not under "+N", on a dimmed
    /// cell, or on an album no longer available. From AX1 the overlay's
    /// ring and two lines fill a one-row grid (a landscape video, two
    /// cells) down to its corner: the badge shows on a ready album only,
    /// as before H-V3 (C-D-T9); VoiceOver says the duration in every state.
    static func showsBadge(_ cell: CellContent, overflow: Int, phase: AlbumPhase,
                           accessibilitySize: Bool = false) -> Bool {
        cell.kind == .video && cell.durationMs != nil && overflow == 0 && !cell.dimmed && phase != .unavailable
            && (phase == .ready || !accessibilitySize)
    }

    /// The soft veil over the whole grid under the overlay (H-V5): while
    /// the album is prepared, sent, offered or downloaded, a grid of two
    /// cells or more reads as one plane and the overlay never sits on a gap.
    static func veils(_ phase: AlbumPhase, cells: Int) -> Bool {
        guard cells > 1 else { return false }
        return switch phase {
        case .preparing, .uploading, .downloading, .toDownload: true
        case .failed, .expired, .ready, .unavailable: false
        }
    }

    /// What the 2 pt gaps between cells show (H-V16): the bubble's fill.
    static func gapFill(outgoing: Bool) -> Color {
        outgoing ? .accentFill : .surfaceCard
    }

    /// What a tap on a cell without its photo does: the overlay's action,
    /// never a cancel (that one has its own button).
    static func tapAction(_ phase: AlbumPhase, askOutcome: AskOutcome?) -> AlbumAction? {
        switch phase {
        case .toDownload: .download
        case .failed: .retry
        case .expired(let asksLeft) where canAsk(asksLeft: asksLeft, outcome: askOutcome): .askAgain
        default: nil
        }
    }

    /// "Ask again" is offered: asks are left and none was made here yet.
    static func canAsk(asksLeft: UInt8, outcome: AskOutcome?) -> Bool {
        asksLeft > 0 && outcome == nil
    }

    /// What VoiceOver's double-tap does on the bubble, and its hint (pre-
    /// flight F20): a ready album opens its first photo, or plays its first
    /// video when that comes first; an album to download, retry or ask
    /// again does it. Never a cancel: a running transfer or compression is
    /// stopped only by its named action.
    enum DoubleTap: Equatable {
        case open(Int)
        case play(Int)
        case download, retry, askAgain

        var hint: LocalizedStringKey {
            switch self {
            case .open: "Double-tap to open the photo"
            case .play: "Double-tap to play the video"
            case .download: "Double-tap to download"
            case .retry: "Double-tap to retry"
            case .askAgain: "Double-tap to ask again"
            }
        }

        /// The album action it runs; nil for opening a photo or playing.
        var action: AlbumAction? {
            switch self {
            case .open, .play: nil
            case .download: .download
            case .retry: .retry
            case .askAgain: .askAgain
            }
        }
    }

    static func doubleTap(items: [AttachmentInfo], preparing: [LocalItem]?, phase: AlbumPhase,
                          askOutcome: AskOutcome?) -> DoubleTap? {
        if phase == .ready {
            let all = cells(items: items, preparing: preparing, phase: phase)
            return all.firstIndex(where: \.opens).map { all[$0].plays ? .play($0) : .open($0) }
        }
        return switch tapAction(phase, askOutcome: askOutcome) {
        case .download?: .download
        case .retry?: .retry
        case .askAgain?: .askAgain
        case .cancel?, nil: nil
        }
    }

    /// An animated GIF's frames in one cell, at most: several cells stay
    /// well within the images' cache (the viewer has the full budget).
    static let cellAnimatedBytes = 16 << 20

    /// A shared item's picture before the app prepares it (partie G): its
    /// source downsampled to this long side, never more.
    static let preparingPixels = 240

    /// Pixels of the photo's long side for it to fill a cell of `cell`
    /// points sharply, within the prepared photo's 2048; 0 before layout.
    static func cellPixels(ratio: CGFloat, cell: CGSize, scale: CGFloat) -> Int {
        guard cell.width > 0, cell.height > 0, ratio > 0, ratio.isFinite else { return 0 }
        // The photo as `ratio x 1`, scaled to cover the cell.
        let cover = max(cell.width / ratio, cell.height)
        let long = cover * max(ratio, 1) * scale
        return min(Int(long.rounded(.up)), PhotoPreparer.maxSide)
    }

    /// The actions VoiceOver offers on the bubble, as the phase allows.
    /// `queued`: a shared album not prepared yet (`AlbumPhase.queued`).
    static func actions(_ phase: AlbumPhase, askOutcome: AskOutcome?, queued: Bool = false) -> [AlbumAction] {
        switch phase {
        case .uploading, .downloading: [.cancel]
        // A video's compression can be cancelled, and a shared album not
        // prepared yet; my photos alone cannot.
        case .preparing(let progress): progress == nil && !queued ? [] : [.cancel]
        case .toDownload: [.download]
        case .failed: [.retry]
        case .expired(let asksLeft): canAsk(asksLeft: asksLeft, outcome: askOutcome) ? [.askAgain] : []
        case .ready, .unavailable: []
        }
    }

    /// The bubble's state for UI tests (`albumBubble.<name>`).
    static func identifier(_ phase: AlbumPhase) -> String {
        let name = switch phase {
        case .preparing: "preparing"
        case .uploading: "uploading"
        case .downloading: "downloading"
        case .failed: "failed"
        case .toDownload: "toDownload"
        case .expired: "expired"
        case .ready: "ready"
        case .unavailable: "unavailable"
        }
        return "albumBubble.\(name)"
    }
}

typealias AlbumCellContent = AlbumBubble.CellContent

// MARK: Layout

/// Marks the grid among the bubble's parts.
private struct AlbumGridKey: LayoutValueKey {
    static let defaultValue = false
}

/// The bubble's parts stacked at the grid's width: the quote and the
/// caption wrap within it, so the bubble is exactly as wide as its photos
/// (for 2 or more, a point narrower than offered on an odd width).
private struct AlbumColumn: Layout {
    let ratios: [CGFloat]

    private func grid(_ width: CGFloat?) -> AlbumLayout {
        AlbumLayout.make(ratios: ratios, width: min(width ?? AlbumLayout.maxWidth, AlbumLayout.maxWidth))
    }

    private func heights(_ subviews: Subviews, grid: AlbumLayout) -> [CGFloat] {
        subviews.map {
            $0[AlbumGridKey.self] ? grid.size.height
                : $0.sizeThatFits(ProposedViewSize(width: grid.size.width, height: nil)).height
        }
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let layout = grid(proposal.width)
        return CGSize(width: layout.size.width, height: heights(subviews, grid: layout).reduce(0, +))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        // The grid's own width gives the same grid again.
        let layout = grid(bounds.width)
        var y = bounds.minY
        for (subview, height) in zip(subviews, heights(subviews, grid: layout)) {
            subview.place(at: CGPoint(x: bounds.minX, y: y), anchor: .topLeading,
                          proposal: ProposedViewSize(width: layout.size.width, height: height))
            y += height
        }
    }
}

/// The cells at `AlbumLayout`'s frames.
private struct AlbumGrid: Layout {
    let ratios: [CGFloat]

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        AlbumLayout.make(ratios: ratios, width: min(proposal.width ?? AlbumLayout.maxWidth, AlbumLayout.maxWidth)).size
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let layout = AlbumLayout.make(ratios: ratios, width: bounds.width)
        for (index, subview) in subviews.enumerated() {
            guard index < layout.frames.count else {
                subview.place(at: bounds.origin, proposal: .zero)
                continue
            }
            let frame = layout.frames[index]
            subview.place(at: CGPoint(x: bounds.minX + frame.minX, y: bounds.minY + frame.minY), anchor: .topLeading,
                          proposal: ProposedViewSize(frame.size))
        }
    }
}

// MARK: A cell

/// One cell: its BlurHash, then its photo or its video's poster
/// crossfading in once the file (or a video's head) is here (an animated
/// GIF moves unless Reduce Motion or animated images are off). A video
/// that can play carries a play button; its duration is drawn over the
/// grid (`AlbumBubble.badges`). A voice message or file shows a neutral tile until
/// their parts (plan, Decisions "other kinds before D-F").
private struct AlbumCell: View {
    let content: AlbumCellContent
    let corners: RectangleCornerRadii
    /// "+N" over this cell, 0 for none.
    let overflow: Int
    /// The album's state.
    let phase: AlbumPhase
    let tap: () -> Void

    /// The whole album is unavailable: its blur shows at half.
    private var faded: Bool { phase == .unavailable }
    /// No transfer overlay covers the album: a video that plays shows its
    /// play button.
    private var showsPlay: Bool { phase == .ready }

    @Environment(\.displayScale) private var displayScale
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityPlayAnimatedImages) private var playAnimatedImages
    @Environment(\.locale) private var locale
    @State private var size: CGSize = .zero
    @State private var blur: CGImage?
    /// The photo, or the video's poster.
    @State private var still: CGImage?
    @State private var animation: AnimatedImage?
    /// A still GIF started by its play button.
    @State private var playing = false

    private var media: Bool { content.kind == .photo || content.kind == .video }

    var body: some View {
        let shape = UnevenRoundedRectangle(cornerRadii: corners)
        Group {
            if media {
                mediaLayers
            } else {
                tile
            }
        }
        // Its "+N" is drawn by the album, above the grid's veil (M3).
        .overlay {
            if overflow > 0 { Color.scrim }
        }
        .clipShape(shape)
        .contentShape(shape)
        .onTapGesture(perform: tap)
        .onGeometryChange(for: CGSize.self, of: { $0.size }) { size = $0 }
        .task(id: content.blurhash) {
            guard let hash = content.blurhash else { blur = nil; return }
            let image = await AttachmentImages.shared.blur(hash)
            if !Task.isCancelled { blur = image }
        }
        .task(id: content.load(pixels: pixels)) {
            await load()
        }
        // Off screen, its frames go (the cache may keep them); its task
        // loads them again when it comes back.
        .onDisappear {
            playing = false
            animation = nil
        }
    }

    private var loaded: Bool { still != nil || animation != nil }

    private var pixels: Int {
        content.capped(AlbumBubble.cellPixels(ratio: content.ratio, cell: size, scale: displayScale))
    }

    private var mediaLayers: some View {
        Color.surfaceAlt
            .overlay {
                if let blur {
                    Image(decorative: blur, scale: 1).resizable().interpolation(.medium).scaledToFill()
                        .opacity(faded || content.dimmed ? 0.5 : 1)
                }
            }
            .overlay {
                if let animation {
                    AnimatedImageView(image: animation, play: moving, contentMode: .fill)
                        .transition(.opacity)
                } else if let still {
                    Image(decorative: still, scale: 1).resizable().interpolation(.medium).scaledToFill()
                        .transition(.opacity)
                }
            }
            .barkingAnimation(Motion.feedback, value: loaded)
            .overlay {
                if let animation, animation.frames.count > 1, !moving {
                    Button { playing = true } label: { PlayButton(diameter: 44) }
                        .buttonStyle(.plain)
                        .accessibilityLabel(Text("Play"))
                } else if content.plays, showsPlay, overflow == 0 {
                    // The cell's own tap plays it; the bubble's "Play"
                    // action is VoiceOver's way.
                    PlayButton(diameter: 44)
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                }
            }
            .overlay {
                if content.dimmed {
                    Text("No longer available").font(BarkingFont.sans(.footnote, size: 13))
                        .foregroundStyle(Color.onMedia)
                        .dynamicTypeSize(...DynamicTypeSize.accessibility2)
                        .lineLimit(2).multilineTextAlignment(.center)
                        // A small cell at the largest sizes: smaller rather than cut.
                        .minimumScaleFactor(0.7)
                        .padding(.horizontal, 8).padding(.vertical, 4)
                        .background(Color.scrim, in: RoundedRectangle(cornerRadius: Radius.chip))
                        .padding(4)
                }
            }
    }

    /// Moving now: on its own, or from its play button.
    private var moving: Bool { (!reduceMotion && playAnimatedImages) || playing }

    /// A kind this part does not show yet: its symbol and its name.
    private var tile: some View {
        let kind = content.kind ?? .file
        let symbol = switch kind {
        case .video: "video"
        case .voice: "waveform"
        case .photo, .file: "doc"
        }
        let name = kind.oneItemName(locale: locale)
        return Color.surfaceAlt
            .overlay {
                VStack(spacing: Space.s1) {
                    Image(systemName: symbol).font(.bSymbol(17, weight: .semibold, maximum: 26))
                    Text(verbatim: name).font(.bBodySmall)
                        .dynamicTypeSize(...DynamicTypeSize.accessibility2)
                        .lineLimit(2).multilineTextAlignment(.center)
                }
                .foregroundStyle(Color.fgMuted)
                .padding(8)
            }
    }

    private func load() async {
        guard let path = content.posterPath ?? content.path, media else {
            still = nil
            animation = nil
            return
        }
        let pixels = pixels
        // Not laid out yet: no size to decode for.
        guard pixels > 0 else { return }
        if content.kind == .video {
            // A poster that cannot be made yet (a head too short) keeps
            // what shows; the file's readiness tries again.
            guard let poster = await AttachmentImages.shared.poster(path: path, mime: content.mime, maxPixel: pixels),
                  !Task.isCancelled else { return }
            still = poster
        } else if content.animated, let gif = await AttachmentImages.shared.animated(path: path, maxPixel: pixels,
                                                                              maxBytes: AlbumBubble.cellAnimatedBytes) {
            guard !Task.isCancelled else { return }
            animation = gif
            still = nil
        } else if let image = await AttachmentImages.shared.image(path: path, maxPixel: pixels) {
            guard !Task.isCancelled else { return }
            still = image
            animation = nil
        }
    }
}

// MARK: The overlay

/// The album's one state, centred on the grid: a ring with its cancel and
/// the amounts, or a capsule saying what to do. Text and controls on a
/// photo sit in white on the media scrim.
struct AlbumOverlay: View {
    let phase: AlbumPhase
    let askOutcome: AskOutcome?
    /// A shared album not prepared yet (`AlbumPhase.queued`): its
    /// "Preparing" carries the cancel.
    var queued = false
    let onAction: (AlbumAction) -> Void

    @Environment(\.locale) private var locale

    private static let circle: CGFloat = 48

    /// Which overlay shows: a change of it fades, a change of the amounts
    /// does not.
    private var step: Int {
        switch phase {
        case .preparing: 0
        case .uploading: 1
        case .downloading: 2
        case .failed: 3
        case .toDownload: 4
        case .expired: 5
        case .ready: 6
        case .unavailable: 7
        }
    }

    var body: some View {
        ZStack {
            content
                .id(step)
                .transition(.opacity)
        }
        .barkingAnimation(Motion.feedback, value: step)
    }

    @ViewBuilder private var content: some View {
        let strings = Bundle.strings(for: locale)
        switch phase {
        case .preparing(let progress?):
            // A video compresses: its ring, its cancel, how far it is.
            VStack(spacing: Space.s2) {
                Ring(fraction: progress) {
                    circleButton("xmark", label: "Cancel") { onAction(.cancel) }
                }
                onScrim(Self.preparing(progress, bundle: strings, locale: locale))
            }
        case .preparing(nil) where queued:
            // Shared, not prepared yet (partie G): the album's cancel, in
            // the short ring once 300 ms have passed (C#14).
            VStack(spacing: Space.s2) {
                PreparingRing(diameter: Self.circle) {
                    circleButton("xmark", label: "Cancel") { onAction(.cancel) }
                }
                onScrim(Text("Preparing").font(Self.words))
            }
        case .preparing(nil):
            VStack(spacing: Space.s2) {
                PreparingRing(diameter: Self.circle)
                onScrim(Text("Preparing").font(Self.words))
            }
        case .uploading(let done, let total), .downloading(let done, let total):
            VStack(spacing: Space.s2) {
                Ring(fraction: total > 0 ? min(1, Double(done) / Double(total)) : 0) {
                    circleButton("xmark", label: "Cancel") { onAction(.cancel) }
                }
                onScrim(Text(verbatim: ByteText.progress(done: done, total: total, bundle: strings, locale: locale))
                    .font(.bMeta))
            }
        case .toDownload:
            VStack(spacing: Space.s2) {
                circleButton("arrow.down", label: "Download") { onAction(.download) }
                    .frame(width: Self.circle, height: Self.circle)
                    .background(Color.scrim, in: .circle)
                onScrim(Self.tapToDownload(phase, bundle: strings, locale: locale))
            }
        case .failed:
            Button { onAction(.retry) } label: {
                HStack(spacing: Space.s1) {
                    Image(systemName: "arrow.clockwise")
                    Text("Retry")
                }
                .font(Self.words)
                .foregroundStyle(Color.warnFg)
                .capsuleText()
                .frame(minHeight: 44)
                .padding(.horizontal, 8)
                .background(Color.warnBg, in: RoundedRectangle(cornerRadius: Radius.chip))
                .overlay(RoundedRectangle(cornerRadius: Radius.chip).stroke(Color.warnBorder, lineWidth: 1))
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
        case .expired(let asksLeft):
            VStack(spacing: 0) {
                Text("Expired").font(Self.words).foregroundStyle(Color.fgMuted)
                if AlbumBubble.canAsk(asksLeft: asksLeft, outcome: askOutcome) {
                    Button { onAction(.askAgain) } label: {
                        Text("Ask again").font(BarkingFont.sans(.footnote, size: 13, weight: .semibold))
                            .foregroundStyle(Color.accent)
                            .frame(minHeight: 44)
                            .contentShape(.rect)
                    }
                    .buttonStyle(.plain)
                } else {
                    Text(Self.asked(askOutcome, asksLeft: asksLeft)).font(Self.words).foregroundStyle(Color.fgMuted)
                }
            }
            .capsuleText()
            .padding(.horizontal, 8).padding(.vertical, 4)
            .background(Color.surfaceCard, in: RoundedRectangle(cornerRadius: Radius.chip))
        case .unavailable:
            Text("No longer available").font(Self.words).foregroundStyle(Color.fgMuted)
                .capsuleText()
                .padding(.horizontal, 8).padding(.vertical, 4)
                .background(Color.surfaceCard, in: RoundedRectangle(cornerRadius: Radius.chip))
                // Not a button: a tap goes through to the cell.
                .allowsHitTesting(false)
        case .ready:
            EmptyView()
        }
    }

    /// Words on a capsule (not data: those are in Fira).
    private static var words: Font { .attachmentWords }

    /// Why "Ask again" is not offered: asked already (today, or 3 times).
    static func asked(_ outcome: AskOutcome?, asksLeft: UInt8) -> LocalizedStringKey {
        if outcome == .noAsksLeft || asksLeft == 0 { return "Asked 3 times already" }
        return "Already asked today"
    }

    /// A text in white on the scrim, in its capsule. Not a button: a tap
    /// goes through to the cell under it.
    private func onScrim(_ text: some View) -> some View {
        text.onScrim()
    }

    /// The overlay carries a cancel button: a transfer's ring, a video's
    /// compression, or a shared album not prepared yet.
    static func cancels(_ phase: AlbumPhase, queued: Bool) -> Bool {
        switch phase {
        case .uploading, .downloading: true
        case .preparing(let progress): progress != nil || queued
        case .toDownload, .failed, .expired, .ready, .unavailable: false
        }
    }

    /// "Tap to download · 48 MB": the words in the words' font, the size in
    /// Fira (data), each set from its own part of the label (#134).
    static func tapToDownload(_ phase: AlbumPhase, bundle: Bundle, locale: Locale) -> Text {
        guard case .toDownload(let total) = phase else { return Text(verbatim: "") }
        let size = Text(verbatim: ByteText.size(total, bundle: bundle, locale: locale)).font(.bMeta)
        return Text("Tap to download · \(size)", bundle: bundle).font(words)
    }

    /// "Preparing · 42%": the word in the words' font, the percent in Fira.
    static func preparing(_ progress: Double, bundle: Bundle, locale: Locale) -> Text {
        let percent = Text(verbatim: DurationText.percent(progress, locale: locale)).font(.bMeta)
        return Text("Preparing · \(percent)", bundle: bundle).font(words)
    }

    /// A 44 pt `onMedia` symbol button, for the 48 pt circle.
    private func circleButton(_ symbol: String, label: LocalizedStringKey, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol).font(.bSymbol(17, weight: .semibold, maximum: 26))
                .foregroundStyle(Color.onMedia)
                .frame(width: 44, height: 44)
                .contentShape(.circle)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text(label))
    }
}

/// The play glyph on a video or a GIF: `play.fill` in `onMedia` on the
/// scrim's circle, `diameter` wide (44 on a cell, 64 on the viewer's
/// page). The one play button (F13); the caller makes it a button or not.
struct PlayButton: View {
    let diameter: CGFloat

    /// The glyph's size and its cap (C#8): 18 up to 26 in the 44 pt circle,
    /// 26 up to 34 in the viewer's 64 pt one; semibold, as the controls.
    static func symbol(diameter: CGFloat) -> (size: CGFloat, maximum: CGFloat) {
        diameter >= 64 ? (26, 34) : (18, 26)
    }

    var body: some View {
        let symbol = Self.symbol(diameter: diameter)
        Image(systemName: "play.fill").font(.bSymbol(symbol.size, weight: .semibold, maximum: symbol.maximum))
            .foregroundStyle(Color.onMedia)
            .frame(width: diameter, height: diameter)
            .background(Color.scrim, in: .circle)
    }
}

/// How a ring is drawn (H-V6): on a picture, or on a card bubble that has
/// none (a voice message, a file).
enum RingStyle: Equatable {
    /// On a photo or a video: the scrim's disc, `onMedia` marks.
    case media
    /// On a voice or file bubble: incoming, `surfaceAlt` with an `accent`
    /// progress; outgoing, a light disc on `accentFill` with `onMedia` marks.
    case neutral(outgoing: Bool)

    var fill: Color {
        switch self {
        case .media: .scrim
        case .neutral(outgoing: false): .surfaceAlt
        case .neutral(outgoing: true): Color.onMedia.opacity(0.2)
        }
    }

    var track: Color {
        switch self {
        case .media, .neutral(outgoing: true): Color.onMedia.opacity(0.35)
        case .neutral(outgoing: false): .borderStrong
        }
    }

    var progress: Color {
        switch self {
        case .media, .neutral(outgoing: true): .onMedia
        case .neutral(outgoing: false): .accent
        }
    }

    /// The glyph in the middle (a cancel).
    var glyph: Color {
        switch self {
        case .media, .neutral(outgoing: true): .onMedia
        case .neutral(outgoing: false): .fg
        }
    }
}

/// The determinate ring (spec partie H): a 2 pt progress over its track,
/// on its disc, around its button (none in the preview sheet). Its
/// progress moves with `Motion.feedback`, not under Reduce Motion. The one
/// ring of the bubbles and the preview (F13); `style` says what it sits on.
struct Ring<Center: View>: View {
    let fraction: Double
    /// 48 on a photo; a voice bubble's 44 pt control slot takes 44.
    var diameter: CGFloat = 48
    var style: RingStyle = .media
    @ViewBuilder let center: () -> Center

    var body: some View {
        ZStack {
            Circle().fill(style.fill)
            Circle().inset(by: 1).stroke(style.track, lineWidth: 2)
            Circle().inset(by: 1).trim(from: 0, to: fraction)
                .stroke(style.progress, style: StrokeStyle(lineWidth: 2, lineCap: .round))
                .rotationEffect(.degrees(-90))
                .barkingAnimation(Motion.feedback, value: fraction)
            center().foregroundStyle(style.glyph)
        }
        .frame(width: diameter, height: diameter)
    }
}

extension Ring where Center == EmptyView {
    /// A ring around nothing: a progress that cannot be cancelled there.
    init(fraction: Double, diameter: CGFloat = 48, style: RingStyle = .media) {
        self.init(fraction: fraction, diameter: diameter, style: style) { EmptyView() }
    }
}

/// The short indeterminate ring of « Préparation » (spec partie H, C's
/// short ring): `Ring`'s disc and track, and a quarter of progress turning
/// on it. It shows after 300 ms only (no flash); a centre (a cancel) shows
/// at once, on its disc. Under Reduce Motion (and with tests' motion off)
/// the quarter stays still at the top, the same in every screenshot.
struct PreparingRing<Center: View>: View {
    var diameter: CGFloat = 48
    var style: RingStyle = .media
    /// Its disc drawn. Not around a glyph it must leave visible (the
    /// file's type, in its square).
    var filled = true
    /// No centre: nothing at all shows before the 300 ms.
    var waits = false
    @ViewBuilder let center: () -> Center

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var shown = false

    /// One turn a second, from the time alone: no animation curve.
    static func angle(at date: Date) -> Double {
        date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: 1) * 360
    }

    var body: some View {
        ZStack {
            if filled {
                Circle().fill(style.fill)
            }
            if shown {
                let still = reduceMotion || Motion.testsOff
                Circle().inset(by: 1).stroke(style.track, lineWidth: 2)
                // 30 frames a second are enough for one turn a second.
                TimelineView(.animation(minimumInterval: 1.0 / 30, paused: still)) { context in
                    Circle().inset(by: 1).trim(from: 0, to: 0.25)
                        .stroke(style.progress, style: StrokeStyle(lineWidth: 2, lineCap: .round))
                        .rotationEffect(.degrees(still ? -90 : Self.angle(at: context.date)))
                }
            }
            center().foregroundStyle(style.glyph)
        }
        .frame(width: diameter, height: diameter)
        .opacity(waits && !shown ? 0 : 1)
        .task {
            try? await Task.sleep(for: .milliseconds(300))
            if !Task.isCancelled { shown = true }
        }
    }
}

extension PreparingRing where Center == EmptyView {
    /// The ring alone: a preparation that cannot be cancelled there.
    init(diameter: CGFloat = 48, style: RingStyle = .media, filled: Bool = true) {
        self.init(diameter: diameter, style: style, filled: filled, waits: true) { EmptyView() }
    }
}

extension Font {
    /// Words on an attachment's overlay or beside its data (sans footnote,
    /// 13): never Fira, which is for the data (C-T10 M6, C-D-T8).
    static var attachmentWords: Font { BarkingFont.sans(.footnote, size: 13) }
}

extension View {
    /// An overlay label on a photo: two lines at most, centred, its text
    /// size capped at `accessibility2`.
    func capsuleText() -> some View {
        dynamicTypeSize(...DynamicTypeSize.accessibility2)
            .lineLimit(2)
            .multilineTextAlignment(.center)
    }

    /// A text on a picture: `onMedia` on the scrim, in its capsule.
    /// Not a button: a tap goes through to what is under it.
    func onScrim() -> some View {
        foregroundStyle(Color.onMedia)
            .capsuleText()
            .padding(.horizontal, 8).padding(.vertical, 4)
            .background(Color.scrim, in: RoundedRectangle(cornerRadius: Radius.chip))
            .allowsHitTesting(false)
    }
}

#if DEBUG
/// Generated photos for the previews: no core, no network.
enum AlbumPreviewPhotos {
    /// `count` JPEGs of distinct flat colours with a diagonal, written to
    /// the temporary directory, as `phase` items.
    static func items(_ count: Int, phase: AttachmentPhase, size: UInt64 = 2_411_725,
                      done: UInt64 = 0) -> [AttachmentInfo] {
        (0..<count).map { index in
            let (w, h): (Int, Int) = index % 3 == 0 ? (1600, 1200) : (index % 3 == 1 ? (1080, 1440) : (1200, 1200))
            let path = write(index, width: w / 4, height: h / 4)
            let hash = path == nil ? nil : BlurHash.encode(image(index, width: 64, height: 64 * h / w))
            let hasFile = phase == .ready || phase == .sent || phase == .uploading
            return AttachmentInfo(index: UInt8(index), kind: .photo, rawKind: 1, phase: phase, size: size,
                                  doneBytes: done, mime: "image/jpeg", width: UInt16(w), height: UInt16(h),
                                  durationMs: nil, waveform: nil, fileName: nil, blurhash: hash,
                                  path: hasFile ? path : nil, holders: 3, expiresAt: 0, erasedAt: nil,
                                  originalBytes: nil, stripped: 0, auto: false, asksLeft: 3)
        }
    }

    /// A 62 s video in `phase` at `path` (its file once here, its head while
    /// it downloads), between `items`' photos.
    static func video(_ index: Int, phase: AttachmentPhase, path: String?, size: UInt64 = 9_800_000,
                      done: UInt64 = 0) -> AttachmentInfo {
        let hasFile = phase == .ready || phase == .sent || phase == .uploading
        var info = AttachmentInfo(index: UInt8(index), kind: .video, rawKind: 2, phase: phase, size: size,
                                  doneBytes: done, mime: "video/mp4", width: 1280, height: 720, durationMs: 62_000,
                                  waveform: nil, fileName: nil,
                                  blurhash: BlurHash.encode(image(index + 3, width: 64, height: 36)),
                                  path: hasFile ? path : nil, holders: 3, expiresAt: 0, erasedAt: nil,
                                  originalBytes: nil, stripped: 0, auto: false, asksLeft: 3)
        if phase == .downloading { info.headPath = path }
        return info
    }

    /// `count` items, a video every other one from the first.
    static func mixed(_ count: Int, phase: AttachmentPhase, video path: String?, size: UInt64 = 2_411_725,
                      done: UInt64 = 0) -> [AttachmentInfo] {
        items(count, phase: phase, size: size, done: done).enumerated().map { index, photo in
            index % 2 == 0 ? video(index, phase: phase, path: path, size: size, done: done) : photo
        }
    }

    private static func image(_ index: Int, width: Int, height: Int) -> CGImage {
        let hues: [CGFloat] = [0.02, 0.58, 0.33, 0.12, 0.75, 0.9, 0.45]
        let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                                space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)!
        let hue = hues[index % hues.count]
        context.setFillColor(UIColor(hue: hue, saturation: 0.55, brightness: 0.85, alpha: 1).cgColor)
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        context.setFillColor(UIColor(hue: hue, saturation: 0.7, brightness: 0.45, alpha: 1).cgColor)
        context.move(to: .zero)
        context.addLine(to: CGPoint(x: width, y: 0))
        context.addLine(to: CGPoint(x: 0, y: height))
        context.fillPath()
        return context.makeImage()!
    }

    private static func write(_ index: Int, width: Int, height: Int) -> String? {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("album-preview-\(index).jpg")
        guard let data = UIImage(cgImage: image(index, width: width, height: height)).jpegData(compressionQuality: 0.8),
              (try? data.write(to: url)) != nil else { return nil }
        return url.path
    }
}

private struct AlbumPreviewRow: View {
    let items: [AttachmentInfo]
    var outgoing = false
    var caption = ""
    var askOutcome: AskOutcome?

    var body: some View {
        AlbumBubble(items: items, preparing: nil, caption: caption, outgoing: outgoing,
                    phase: .of(items, preparing: false), askOutcome: askOutcome, onOpen: { _ in }, onPlay: { _ in },
                    onAction: { _ in })
            .bubbleRow(outgoing: outgoing)
    }
}

#Preview("Album sizes") {
    PreviewMatrix {
        AlbumPreviewRow(items: AlbumPreviewPhotos.items(1, phase: .ready))
        AlbumPreviewRow(items: AlbumPreviewPhotos.items(3, phase: .sent), outgoing: true, caption: "Plage")
        AlbumPreviewRow(items: AlbumPreviewPhotos.items(7, phase: .ready), caption: "Sept photos de la plage")
    }
}

#if BARKING_DEV
/// The previews' sample video, written once (3 s, 1280 x 720, MP4).
private struct AlbumPreviewVideo<Content: View>: View {
    @ViewBuilder let content: (String?) -> Content
    @State private var path: String?

    var body: some View {
        content(path).task {
            let url = FileManager.default.temporaryDirectory.appendingPathComponent("album-preview.mp4")
            if !FileManager.default.fileExists(atPath: url.path) {
                var options = SampleVideo.Options()
                options.fileType = .mp4
                options.faststart = true
                try? await SampleVideo.write(options, to: url)
            }
            path = url.path
        }
    }
}

#Preview("Album videos") {
    AlbumPreviewVideo { path in
        PreviewMatrix {
            AlbumPreviewRow(items: [AlbumPreviewPhotos.video(0, phase: .ready, path: path)])
            AlbumPreviewRow(items: [AlbumPreviewPhotos.video(0, phase: .sent, path: path)], outgoing: true,
                            caption: "Plage")
            AlbumPreviewRow(items: [AlbumPreviewPhotos.video(0, phase: .downloading, path: path, done: 3_000_000)])
            AlbumPreviewRow(items: [AlbumPreviewPhotos.video(0, phase: .toDownload, path: path)])
            AlbumPreviewRow(items: [AlbumPreviewPhotos.video(0, phase: .uploading, path: path, done: 4_000_000)],
                            outgoing: true)
            AlbumBubble(items: [], preparing: [LocalItem(id: UUID(), kind: .video, width: 1280, height: 720,
                                                         blurhash: nil, durationMs: 62_000, progress: 0.42),
                                               LocalItem(id: UUID(), kind: .photo, width: 1200, height: 1600,
                                                         blurhash: nil, durationMs: nil, progress: nil)],
                        caption: "", outgoing: true, phase: .preparing(progress: 0.42), onOpen: { _ in },
                        onPlay: { _ in }, onAction: { _ in })
                .bubbleRow(outgoing: true)
            AlbumPreviewRow(items: AlbumPreviewPhotos.mixed(3, phase: .ready, video: path))
            AlbumPreviewRow(items: AlbumPreviewPhotos.mixed(3, phase: .failed, video: path), outgoing: true)
            AlbumPreviewRow(items: AlbumPreviewPhotos.mixed(3, phase: .expired, video: path))
            AlbumPreviewRow(items: AlbumPreviewPhotos.mixed(7, phase: .ready, video: path), caption: "Sept")
            AlbumPreviewRow(items: AlbumPreviewPhotos.mixed(7, phase: .toDownload, video: path, size: 7 << 20))
            AlbumPreviewRow(items: AlbumPreviewPhotos.mixed(2, phase: .ready, video: path)
                            + [AlbumPreviewPhotos.video(2, phase: .unavailable, path: path)])
        }
    }
}
#endif

#Preview("Album states") {
    PreviewMatrix {
        AlbumBubble(items: [], preparing: [LocalItem(id: UUID(), kind: .photo, width: 1600, height: 1200, blurhash: nil,
                                                     durationMs: nil, progress: nil)],
                    caption: "", outgoing: true, phase: .preparing(progress: nil), onOpen: { _ in }, onPlay: { _ in },
                    onAction: { _ in })
            .bubbleRow(outgoing: true)
        AlbumPreviewRow(items: AlbumPreviewPhotos.items(3, phase: .uploading, size: 48 << 20, done: 12 << 20),
                        outgoing: true)
        AlbumPreviewRow(items: AlbumPreviewPhotos.items(1, phase: .downloading, size: 48 << 20, done: 30 << 20))
        AlbumPreviewRow(items: AlbumPreviewPhotos.items(7, phase: .toDownload, size: 7 << 20))
        AlbumPreviewRow(items: AlbumPreviewPhotos.items(3, phase: .failed), outgoing: true)
        AlbumPreviewRow(items: AlbumPreviewPhotos.items(3, phase: .expired))
        AlbumPreviewRow(items: AlbumPreviewPhotos.items(3, phase: .expired), askOutcome: .tooSoon)
        AlbumPreviewRow(items: AlbumPreviewPhotos.items(1, phase: .unavailable))
        AlbumPreviewRow(items: AlbumPreviewPhotos.items(2, phase: .ready) + AlbumPreviewPhotos.items(1, phase: .unavailable))
    }
}
#endif
