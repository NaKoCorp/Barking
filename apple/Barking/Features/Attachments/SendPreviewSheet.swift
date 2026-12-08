import BarkingKit
import PhotosUI
import SwiftUI

/// The preview before an album is sent (spec partie H "Écran d'aperçu avant
/// envoi"), full screen on `surface`: the item shown large (a video's
/// poster, its compression and its meta line under it), the row of
/// thumbnails (remove one, add up to 10), then the caption field and the
/// send button where the composer has them, with its banners.
struct SendPreviewSheet: View {
    @Bindable var preview: SendPreviewModel
    @Bindable var model: ConversationModel
    let onClose: () -> Void
    let onSend: () -> Void

    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var dynamicType
    @State private var picking = false
    @State private var picked: [PhotosPickerItem] = []

    private static let tile: CGFloat = 56

    var body: some View {
        let items = preview.items
        VStack(spacing: 0) {
            topBar(count: items.count)
            large(items)
            if items.contains(where: { $0.kind == .video }) { metaLine(items) }
            if preview.someNotLoaded {
                Text("Some photos couldn’t be loaded").font(BarkingFont.sans(.footnote, size: 13))
                    .foregroundStyle(Color.warnFg)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, Space.s4).padding(.top, Space.s2)
            }
            thumbnails(items)
            composer
        }
        .background(Color.surface)
        .photosPicker(isPresented: $picking, selection: $picked, maxSelectionCount: max(preview.remaining, 1),
                      selectionBehavior: .ordered, matching: .any(of: [.images, .videos]),
                      preferredItemEncoding: .current)
        .onChange(of: picked) { _, chosen in
            guard !chosen.isEmpty else { return }
            picked = []
            Task {
                let (files, failed) = await PickedMedia.load(chosen)
                preview.add(files)
                if failed > 0 { preview.someNotLoaded = true }
            }
        }
    }

    // MARK: Top bar

    private func topBar(count: Int) -> some View {
        ZStack {
            Text(verbatim: "\(count) / \(SendPreviewModel.maxItems)")
                .font(.bMeta).foregroundStyle(Color.fgMuted)
            HStack {
                Button(action: onClose) {
                    Image(systemName: "xmark").font(.bSymbol(17, weight: .semibold, maximum: 26))
                        .foregroundStyle(Color.fg)
                        .frame(width: 44, height: 44)
                        .contentShape(.rect)
                }
                .accessibilityLabel(Text("Close"))
                .accessibilityIdentifier("preview.close")
                Spacer()
            }
        }
        .padding(.horizontal, Space.s2)
    }

    // MARK: The item shown

    /// The current item, aspect fit; a sideways swipe shows the next one
    /// (a tap on a thumbnail does too).
    private func large(_ items: [PreviewItem]) -> some View {
        let strings = Bundle.strings(for: locale)
        return TabView(selection: $preview.current) {
            ForEach(Array(items.enumerated()), id: \.element.id) { index, item in
                PreviewLarge(item: item, meta: preview.meta(of: item, bundle: strings, locale: locale))
                    .padding(.horizontal, Space.s4)
                    .tag(index)
            }
        }
        .tabViewStyle(.page(indexDisplayMode: .never))
        .frame(maxHeight: .infinity)
    }

    /// Under the item shown, while the album holds a video: its duration and
    /// size, 8 pt below it. Its two lines are kept, for a photo too, so
    /// that the item shown never resizes; VoiceOver hears it from the item.
    private func metaLine(_ items: [PreviewItem]) -> some View {
        let meta = items.indices.contains(preview.current)
            ? preview.videoMeta(of: items[preview.current], bundle: Bundle.strings(for: locale), locale: locale)
            : nil
        return Text(meta?.styled ?? AttributedString("0:00"))
            .foregroundStyle(Color.fgMuted)
            .multilineTextAlignment(.center).lineLimit(2, reservesSpace: true)
            .opacity(meta == nil ? 0 : 1)
            .frame(maxWidth: .infinity)
            .padding(.horizontal, Space.s4).padding(.top, Space.s2)
            .accessibilityHidden(true)
    }

    // MARK: Thumbnails

    private func thumbnails(_ items: [PreviewItem]) -> some View {
        ScrollViewReader { proxy in
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: Space.s2) {
                    ForEach(Array(items.enumerated()), id: \.element.id) { index, item in
                        thumbnail(item, index: index, count: items.count).id(item.id)
                    }
                    if preview.canAdd { addTile }
                }
                // Room for the remove targets, which reach past the tiles.
                .padding(.leading, Space.s4).padding(.trailing, Space.gutter)
                .padding(.top, Space.gutter).padding(.bottom, Space.s3)
            }
            .onChange(of: preview.current) { _, current in
                guard items.indices.contains(current) else { return }
                proxy.scrollTo(items[current].id)
            }
        }
    }

    private func thumbnail(_ item: PreviewItem, index: Int, count: Int) -> some View {
        let selected = index == preview.current
        return Button { preview.current = index } label: {
            PreviewThumbnail(item: item, side: Self.tile)
                .overlay {
                    RoundedRectangle(cornerRadius: Radius.tile)
                        .strokeBorder(Color.accentFill, lineWidth: 2)
                        .opacity(selected ? 1 : 0)
                }
        }
        .buttonStyle(.plain)
        .accessibilityLabel(item.kind == .video ? Text("Video \(index + 1) of \(count)")
                                                : Text("Photo \(index + 1) of \(count)"))
        .accessibilityValue(Text(verbatim: item.spokenState(bundle: Bundle.strings(for: locale), locale: locale) ?? ""))
        .accessibilityAddTraits(selected ? .isSelected : [])
        .contextMenu {
            Button(role: .destructive) { preview.remove(item.id) } label: {
                Label("Remove", systemImage: "xmark")
            }
        }
        .overlay(alignment: .topTrailing) {
            // Centred on the tile's corner and reaching outward, into the
            // row's padding and the gap: the tile's centre still selects.
            // The next tile, drawn above it, keeps its own corner.
            Button { preview.remove(item.id) } label: {
                Image(systemName: "xmark.circle.fill").font(.bSymbol(24, maximum: 24))
                    .foregroundStyle(Color.fgMuted, Color.surfaceCard)
                    .frame(width: RemoveTarget.side, height: RemoveTarget.side)
                    .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .offset(RemoveTarget.offset)
            .accessibilityLabel(item.kind == .video ? Text("Remove video \(index + 1)")
                                                    : Text("Remove photo \(index + 1)"))
        }
    }

    private var addTile: some View {
        Button { picking = true } label: {
            Image(systemName: "plus").font(.bSymbol(17, weight: .semibold, maximum: 26))
                .foregroundStyle(Color.fgMuted)
                .frame(width: Self.tile, height: Self.tile)
                .background(Color.surfaceAlt, in: RoundedRectangle(cornerRadius: Radius.tile))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text("Add photos or videos"))
        .accessibilityIdentifier("preview.add")
    }

    // MARK: Caption and send

    /// The composer's place and look: its banners, the counter, the field
    /// in its capsule and the send circle.
    private var composer: some View {
        VStack(alignment: .trailing, spacing: 4) {
            ComposerBanners(model: model)
            if preview.showsCounter {
                Text(verbatim: "\(preview.captionBytes) / \(ConversationModel.maxBytes)")
                    .font(BarkingFont.mono(.caption2, size: 11))
                    .foregroundStyle(preview.captionBytes > ConversationModel.maxBytes ? Color.danger : Color.fgSoft)
            }
            HStack(alignment: .bottom, spacing: 8) {
                TextField("Add a caption", text: $preview.caption, axis: .vertical)
                    .lineLimit(1...5)
                    .padding(.horizontal, 16).padding(.vertical, 12)
                    .background(Color.surfaceAlt, in: .capsule)
                    .accessibilityIdentifier("preview.caption")
                ComposerTrailingControl(mode: .send, canSend: preview.canSend && !model.removed, onSend: onSend)
                    .padding(.bottom, sideLift)
                    .accessibilityIdentifier("preview.send")
            }
        }
        .padding(.horizontal, 16).padding(.vertical, 8)
        .background(Color.surfaceCard)
        .overlay(alignment: .top) { Rectangle().fill(Color.border).frame(height: 1) }
    }

    /// As the composer: the 44 pt circle centred on the field's last line.
    private var sideLift: CGFloat {
        _ = dynamicType
        let line = UIFont.preferredFont(forTextStyle: .body).lineHeight
        return max(0, 12 + line / 2 - 22)
    }
}

/// What a preview tile draws (F12), for a load keyed on it and never on a
/// progress: a ready item's file; a video's source while it compresses (its
/// copy is removed once it is done or failed); the BlurHash under it,
/// which is all a failed video still has.
struct PreviewPicture: Equatable {
    let url: URL?
    /// A video's MIME, as its poster is read; nil for a photo.
    let mime: String?
    let blurhash: String?

    init(_ item: PreviewItem) {
        switch item.state {
        case .ready(.photo(let photo)): (url, mime, blurhash) = (photo.url, nil, photo.blurhash)
        case .ready(.video(let video)): (url, mime, blurhash) = (video.url, video.mime, video.blurhash)
        // Never in the sheet: a voice has no picture.
        case .ready(.voice): (url, mime, blurhash) = (nil, nil, nil)
        case .preparing where item.kind == .video:
            (url, mime, blurhash) = (item.source, item.source.map(VideoPreparer.mime(of:)), item.probe?.blurhash)
        case .preparing, .failed:
            (url, mime, blurhash) = (nil, nil, item.probe?.blurhash)
        }
    }

    /// The photo, or the video's poster frame, its long side at most
    /// `maxPixel` pixels; nil when there is no file to draw or it cannot
    /// be read.
    func image(maxPixel: Int) async -> CGImage? {
        guard let url, maxPixel > 0 else { return nil }
        if let mime { return await AttachmentImages.shared.poster(path: url.path, mime: mime, maxPixel: maxPixel) }
        return await AttachmentImages.shared.image(path: url.path, maxPixel: min(maxPixel, PhotoPreparer.maxSide))
    }
}

extension PreviewItem {
    /// What VoiceOver says of its state: a video's compression ("preparing,
    /// 42%"), why it cannot be sent, nothing otherwise.
    func spokenState(bundle: Bundle = .main, locale: Locale = .current) -> String? {
        switch state {
        case .failed(let reason): reason.message(bundle: bundle, locale: locale)
        case .preparing(let progress?) where kind == .video:
            String(localized: "preparing, \(DurationText.percent(progress, locale: locale))", bundle: bundle,
                   locale: locale)
        case .preparing, .ready: nil
        }
    }
}

/// The item shown large: the photo or the video's poster over its
/// BlurHash, aspect fit; a photo's spinner (after 300 ms) while it is
/// prepared; a video's ring and percent while it compresses; why it cannot
/// be sent.
private struct PreviewLarge: View {
    let item: PreviewItem
    /// The video's meta line, said with it.
    let meta: String?
    @State private var image: CGImage?
    @State private var blur: CGImage?
    @State private var spinner = false
    @Environment(\.displayScale) private var displayScale
    @Environment(\.locale) private var locale

    var body: some View {
        GeometryReader { geometry in
            let side = max(geometry.size.width, geometry.size.height)
            content
                .frame(width: geometry.size.width, height: geometry.size.height)
                .task(id: Key(id: item.id, picture: PreviewPicture(item), side: side)) { await load(side: side) }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(item.kind == .video ? Text("Video, selected") : Text("Photo, selected"))
        .accessibilityValue(Text(verbatim: spoken))
        .accessibilityAddTraits(.isImage)
    }

    private struct Key: Equatable {
        let id: UUID
        let picture: PreviewPicture
        let side: CGFloat
    }

    /// The meta line, then the state.
    private var spoken: String {
        [meta, item.spokenState(bundle: Bundle.strings(for: locale), locale: locale)]
            .compactMap { $0 }.joined(separator: ", ")
    }

    @ViewBuilder private var content: some View {
        switch item.state {
        case .failed(let reason):
            ZStack {
                picture
                failure(reason)
            }
        case .preparing(let progress?) where item.kind == .video:
            ZStack {
                picture
                VStack(spacing: Space.s2) {
                    Ring(fraction: progress)
                    Text(verbatim: DurationText.percent(progress, locale: locale)).font(.bMeta).onScrim()
                }
            }
        case .preparing:
            ProgressView().opacity(spinner ? 1 : 0)
                .task {
                    try? await Task.sleep(for: .milliseconds(300))
                    if !Task.isCancelled { spinner = true }
                }
        case .ready:
            picture
        }
    }

    /// The file over its BlurHash, both aspect fit in the item's ratio.
    private var picture: some View {
        ZStack {
            if let blur {
                Image(decorative: blur, scale: 1).resizable().interpolation(.medium)
                    .aspectRatio(ratio, contentMode: .fit)
            }
            if let image {
                Image(decorative: image, scale: 1).resizable().interpolation(.medium)
                    .aspectRatio(contentMode: .fit)
            }
        }
    }

    /// C's warning symbol and the reason, on a card when a picture is under
    /// them.
    private func failure(_ reason: PreparationFailure) -> some View {
        VStack(spacing: Space.s2) {
            Image(systemName: "exclamationmark.triangle").font(.bSymbol(28, weight: .semibold, maximum: 40))
                .foregroundStyle(Color.warnFg)
            Text(reason.message(bundle: Bundle.strings(for: locale), locale: locale))
                .font(.bBodySmall).foregroundStyle(Color.fgMuted)
                .multilineTextAlignment(.center)
        }
        .padding(Space.s4)
        .background(blur == nil ? Color.clear : Color.surfaceCard, in: RoundedRectangle(cornerRadius: Radius.card))
        .padding(Space.s4)
    }

    private var ratio: CGFloat {
        guard item.size.width > 0, item.size.height > 0 else { return 1 }
        return item.size.width / item.size.height
    }

    private func load(side: CGFloat) async {
        let picture = PreviewPicture(item)
        if let hash = picture.blurhash { blur = await AttachmentImages.shared.blur(hash) }
        // A video's poster stays up until the next one is drawn, and once
        // it failed (its source is gone, its BlurHash is under it).
        guard picture.url != nil else { return }
        if let still = await picture.image(maxPixel: Int((side * displayScale).rounded(.up))) { image = still }
    }
}

/// A thumbnail of the row: the photo or the video's poster over its
/// BlurHash, a video's duration; a slot while a photo is prepared; a failed
/// one shows the warning symbol.
private struct PreviewThumbnail: View {
    let item: PreviewItem
    let side: CGFloat
    @State private var image: CGImage?
    @Environment(\.displayScale) private var displayScale

    var body: some View {
        Color.surfaceAlt
            .overlay {
                if let image {
                    Image(decorative: image, scale: 1).resizable().interpolation(.medium).scaledToFill()
                }
            }
            .overlay(alignment: .bottomTrailing) {
                if let ms = durationMs { DurationBadge(ms: ms, inset: Space.s1) }
            }
            .overlay {
                if item.state.isFailed {
                    Image(systemName: "exclamationmark.triangle").font(.bSymbol(17, weight: .semibold, maximum: 26))
                        .foregroundStyle(image == nil ? Color.warnFg : Color.white)
                        .frame(width: 32, height: 32)
                        .background(image == nil ? Color.clear : Color.scrim, in: .circle)
                }
            }
            .frame(width: side, height: side)
            .clipShape(RoundedRectangle(cornerRadius: Radius.tile))
            .task(id: Key(id: item.id, picture: PreviewPicture(item))) { await load() }
    }

    private struct Key: Equatable {
        let id: UUID
        let picture: PreviewPicture
    }

    private var durationMs: UInt32? {
        guard item.kind == .video else { return nil }
        if case .ready(.video(let video)) = item.state { return video.durationMs }
        return item.probe?.durationMs
    }

    private func load() async {
        let picture = PreviewPicture(item)
        if picture.url == nil && picture.blurhash == nil {
            image = nil
            return
        }
        if image == nil, let hash = picture.blurhash { image = await AttachmentImages.shared.blur(hash) }
        if let still = await picture.image(maxPixel: Int((side * displayScale).rounded(.up))) { image = still }
    }
}

/// Where a thumbnail's remove control sits: a 44 pt target centred near the
/// tile's top-trailing corner (4 pt in), aligned top-trailing then shifted
/// out, so that it never covers the tile's centre, and its 24 pt glyph
/// stops at the next tile, 8 pt on (#134).
enum RemoveTarget {
    static let side: CGFloat = 44
    static let offset = CGSize(width: side / 2 - 4, height: -(side / 2 - 4))

    /// The target's frame over a tile of `tile` points at the origin.
    static func frame(tile: CGFloat) -> CGRect {
        CGRect(x: tile - side + offset.width, y: offset.height, width: side, height: side)
    }
}
