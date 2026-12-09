import BarkingKit
import PhotosUI
import SwiftUI

/// The preview before an album is sent (spec partie H "Écran d'aperçu avant
/// envoi"), full screen on `surface`: the item shown large (a video's
/// poster, its compression and its meta line under it), the row of
/// thumbnails (remove one, add up to 10), then the caption field and the
/// send button where the composer has them, with its banners. In file mode,
/// the file's card takes the large item's place, "The file is sent as is"
/// sits above the caption, and there is no row of thumbnails.
struct SendPreviewSheet: View {
    @Bindable var preview: SendPreviewModel
    @Bindable var model: ConversationModel
    let onClose: () -> Void
    /// Hands the album to the sender; true once it has it.
    let onSend: () -> Bool
    /// The album was sent: the cover goes, without giving anything up.
    let onSent: () -> Void

    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var dynamicType
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var picking = false
    @State private var picked: [PhotosPickerItem] = []
    /// Under Reduce Motion the cover does not slide (`Motion.cover`): the
    /// sheet fades in, and out when closed, as the viewer does (C#18).
    @State private var faded = false
    /// Closed or sent, fading out: nothing more is taken (no second send).
    @State private var leaving = false

    var body: some View {
        let items = preview.items
        VStack(spacing: 0) {
            topBar(count: items.count)
            if preview.holdsFile, let file = items.first {
                FilePreviewCard(item: file)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .padding(.horizontal, Space.s4)
                Text("The file is sent as is").font(.attachmentWords)
                    .foregroundStyle(Color.fgMuted)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: .infinity)
                    .padding(.horizontal, Space.s4).padding(.bottom, Space.s3)
                    .accessibilityIdentifier("preview.asIs")
            } else {
                large(items)
                if items.contains(where: { $0.kind == .video }) { metaLine(items) }
                if preview.someNotLoaded {
                    Text("Some photos couldn’t be loaded").font(BarkingFont.sans(.footnote, size: 13))
                        .foregroundStyle(Color.warnFg)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, Space.s4).padding(.top, Space.s2)
                }
                thumbnails(items)
            }
            composer
        }
        .background(Color.surface)
        .opacity(reduceMotion && !faded ? 0 : 1)
        .allowsHitTesting(!leaving)
        // Clear only while it may fade: the cover's own ground would show.
        .presentationBackground(reduceMotion ? Color.clear : Color.surface)
        .onAppear { withAnimation(Motion.fade) { faded = true } }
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

    /// The close button, in the conversation's back-button shape (H-V17),
    /// and the count of items, as a limit (H-V7), but in file mode (P9).
    private func topBar(count: Int) -> some View {
        ZStack {
            if !preview.holdsFile {
                Text(verbatim: SelectionCount.text(count, of: SendPreviewModel.maxItems,
                                                   bundle: Bundle.strings(for: locale), locale: locale))
                    .font(.bMeta).foregroundStyle(Color.fgMuted)
            }
            HStack {
                Button(action: close) {
                    Image(systemName: "xmark").font(.bSymbol(17, weight: .semibold, maximum: 26))
                        .foregroundStyle(Color.fg)
                        .frame(width: 44, height: 44)
                        .background(Color.surfaceAlt, in: .circle)
                        .contentShape(.circle)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Text("Close"))
                .accessibilityIdentifier("preview.close")
                Spacer()
            }
        }
        // The back button's inset: the close button sits where it does.
        .padding(.horizontal, Space.s4)
    }

    /// Closed: at once, or under Reduce Motion once the sheet has faded out.
    private func close() {
        leave(then: onClose)
    }

    /// Sent: the album is handed over at once, and the sheet goes at once
    /// too, without a fade even under Reduce Motion: handing it over empties
    /// the preview, so a fade would show an empty sheet (« 0 sur 10 max »).
    /// The cover itself goes without a slide there (`Motion.cover`).
    private func send() {
        guard !leaving, onSend() else { return }
        leave(fading: false, then: onSent)
    }

    private func leave(fading: Bool = true, then done: @escaping () -> Void) {
        guard !leaving else { return }
        leaving = true
        guard fading, reduceMotion, Motion.fade != nil else { return done() }
        withAnimation(Motion.fade) { faded = false } completion: { done() }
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
            PreviewThumbnail(item: item, side: Thumb.preview)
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
            let strings = Bundle.strings(for: locale)
            RemoveBadge(label: item.kind == .video
                            ? String(localized: "Remove video \(index + 1)", bundle: strings, locale: locale)
                            : String(localized: "Remove photo \(index + 1)", bundle: strings, locale: locale)) {
                preview.remove(item.id)
            }
            .offset(RemoveTarget.offset)
        }
    }

    private var addTile: some View {
        Button { picking = true } label: {
            Image(systemName: "plus").font(.bSymbol(17, weight: .semibold, maximum: 26))
                .foregroundStyle(Color.fgMuted)
                .frame(width: Thumb.preview, height: Thumb.preview)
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
                // The composer's "+" place (C#19): the field starts where
                // the conversation's does. Not at accessibility sizes: there
                // the field takes the whole width, and its placeholder is the
                // short « Légende », as « Ajouter une légende » is cut even
                // at the whole width (a placeholder never wraps).
                let accessibility = dynamicType.isAccessibilitySize
                if !accessibility {
                    Color.clear.frame(width: 44, height: 1).accessibilityHidden(true)
                }
                let prompt: LocalizedStringKey = accessibility ? "Caption" : "Add a caption"
                TextField(prompt, text: $preview.caption, axis: .vertical)
                    .lineLimit(1...5)
                    .padding(.horizontal, 16).padding(.vertical, 12)
                    .background(Color.surfaceAlt, in: .capsule)
                    .accessibilityIdentifier("preview.caption")
                ComposerTrailingControl(mode: .send, canSend: preview.canSend && !model.removed, onSend: send)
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
        // Never in the sheet: a voice and a file have no picture.
        case .ready(.voice), .ready(.file): (url, mime, blurhash) = (nil, nil, nil)
        case .preparing where item.kind == .video:
            (url, mime, blurhash) = (item.source, item.source.map { VideoPreparer.mime(of: $0) }, item.probe?.blurhash)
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
            // As in file mode (H-V20): the reason in `warnFg`, as its symbol.
            Text(reason.message(bundle: Bundle.strings(for: locale), locale: locale))
                .font(.bBodySmall).foregroundStyle(Color.warnFg)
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
                        .foregroundStyle(image == nil ? Color.warnFg : Color.onMedia)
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

/// A file in the place of the large item (plan partie F, Decisions "preview
/// sheet, file mode"): its type's symbol in a 72 pt `surfaceAlt` square,
/// its name on three lines at most, cut in the middle, then its extension
/// and size in Fira. While it is copied, C's short ring takes the square
/// (after 300 ms, no flash); a failure says why in `warnFg`.
struct FilePreviewCard: View {
    let item: PreviewItem
    @State private var spinner = false
    @Environment(\.locale) private var locale

    static let square: CGFloat = 72

    var body: some View {
        let strings = Bundle.strings(for: locale)
        let name = SendPreviewModel.fileName(of: item)
        let meta = SendPreviewModel.fileMeta(of: item, bundle: strings, locale: locale)
        VStack(spacing: Space.s3) {
            typeSquare(name: name)
            Text(verbatim: name ?? String(localized: "File", bundle: strings, locale: locale))
                .font(.bBodyLarge).foregroundStyle(Color.fg)
                .lineLimit(3).truncationMode(.middle)
                .multilineTextAlignment(.center)
            if let meta {
                Text(meta.styled).foregroundStyle(Color.fgMuted)
                    .multilineTextAlignment(.center)
            }
            if case .failed(let reason) = item.state {
                Text(reason.message(bundle: strings, locale: locale))
                    .font(.bBodySmall).foregroundStyle(Color.warnFg)
                    .multilineTextAlignment(.center)
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text("File, \(name ?? String(localized: "File", bundle: strings, locale: locale))"))
        .accessibilityValue(Text(verbatim: [meta?.text, item.spokenState(bundle: strings, locale: locale)]
            .compactMap { $0 }.joined(separator: ", ")))
        .accessibilityIdentifier("preview.file")
    }

    private func typeSquare(name: String?) -> some View {
        let preparing = if case .preparing = item.state { true } else { false }
        return ZStack {
            Image(systemName: FileType.symbol(name: name, mime: FilePreparer.mime(forName: name)))
                .font(.bSymbol(28, weight: .semibold, maximum: 40))
                .foregroundStyle(Color.fgMuted)
                .opacity(preparing && spinner ? 0 : 1)
            if preparing && spinner { ProgressView().tint(Color.fgMuted) }
        }
        .frame(width: Self.square, height: Self.square)
        .background(Color.surfaceAlt, in: RoundedRectangle(cornerRadius: Radius.card))
        .task(id: preparing) {
            guard preparing else {
                spinner = false
                return
            }
            try? await Task.sleep(for: .milliseconds(300))
            if !Task.isCancelled { spinner = true }
        }
    }
}

#if DEBUG
/// The file card in its three states, with the line under it.
private struct FilePreviewSample: View {
    let state: PreviewItem.State
    let bytes: UInt64

    var body: some View {
        VStack(spacing: Space.s3) {
            FilePreviewCard(item: PreviewItem(id: UUID(), kind: .file, size: .zero, source: nil, state: state,
                                              file: FilePeek(name: "Rapport annuel 2026, version finale relue.pdf",
                                                             bytes: bytes)))
            Text("The file is sent as is").font(.attachmentWords).foregroundStyle(Color.fgMuted)
        }
        .frame(maxWidth: .infinity)
    }
}

#Preview("File, preparing") {
    PreviewMatrix { FilePreviewSample(state: .preparing(progress: nil), bytes: 2_411_725) }
}

#Preview("File, ready") {
    PreviewMatrix {
        FilePreviewSample(state: .ready(.file(PreparedFile(url: URL(fileURLWithPath: "/tmp/x"),
                                                           fileName: "Rapport annuel 2026, version finale relue.pdf",
                                                           mime: "application/pdf", bytes: 2_411_725))),
                          bytes: 2_411_725)
    }
}

#Preview("File, too large") {
    PreviewMatrix { FilePreviewSample(state: .failed(.tooLarge(.file)), bytes: 314_572_800) }
}
#endif
