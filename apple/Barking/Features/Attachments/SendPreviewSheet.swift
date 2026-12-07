import BarkingKit
import PhotosUI
import SwiftUI

/// The preview before an album is sent (spec partie H "Écran d'aperçu avant
/// envoi"), full screen on `surface`: the photo shown large, the row of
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
        // However it goes (closed, sent, the conversation left): what was
        // not handed to the sender is given up, and a pick still loading
        // finds the model closed.
        .onDisappear { preview.discardAll() }
        .photosPicker(isPresented: $picking, selection: $picked, maxSelectionCount: max(preview.remaining, 1),
                      selectionBehavior: .ordered, matching: .images, preferredItemEncoding: .current)
        .onChange(of: picked) { _, chosen in
            guard !chosen.isEmpty else { return }
            picked = []
            Task {
                let (files, failed) = await PickedImage.load(chosen)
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

    // MARK: The photo shown

    /// The current photo, aspect fit; a sideways swipe shows the next one
    /// (a tap on a thumbnail does too).
    private func large(_ items: [PreviewItem]) -> some View {
        TabView(selection: $preview.current) {
            ForEach(Array(items.enumerated()), id: \.element.id) { index, item in
                PreviewLarge(item: item)
                    .padding(.horizontal, Space.s4)
                    .tag(index)
            }
        }
        .tabViewStyle(.page(indexDisplayMode: .never))
        .frame(maxHeight: .infinity)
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
        .accessibilityLabel(Text("Photo \(index + 1) of \(count)"))
        .accessibilityValue(item.state == .failed ? Text("Couldn’t prepare this photo") : Text(verbatim: ""))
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
            .accessibilityLabel(Text("Remove photo \(index + 1)"))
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
        .accessibilityLabel(Text("Add photos"))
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

/// The photo shown large: the prepared photo over its BlurHash, a spinner
/// (after 300 ms) while it is prepared, or why it cannot be sent.
private struct PreviewLarge: View {
    let item: PreviewItem
    @State private var image: CGImage?
    @State private var blur: CGImage?
    @State private var spinner = false
    @Environment(\.displayScale) private var displayScale

    var body: some View {
        GeometryReader { geometry in
            content
                .frame(width: geometry.size.width, height: geometry.size.height)
                .task(id: Key(state: item.state, side: max(geometry.size.width, geometry.size.height))) {
                    await load(side: max(geometry.size.width, geometry.size.height))
                }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text("Photo, selected"))
        .accessibilityValue(item.state == .failed ? Text("Couldn’t prepare this photo") : Text(verbatim: ""))
        .accessibilityAddTraits(.isImage)
    }

    private struct Key: Equatable {
        let state: PreviewItem.State
        let side: CGFloat
    }

    @ViewBuilder private var content: some View {
        switch item.state {
        case .failed:
            VStack(spacing: Space.s2) {
                Image(systemName: "exclamationmark.triangle").font(.bSymbol(28, weight: .semibold, maximum: 40))
                    .foregroundStyle(Color.warnFg)
                Text("Couldn’t prepare this photo").font(.bBodySmall).foregroundStyle(Color.fgMuted)
                    .multilineTextAlignment(.center)
            }
            .padding(Space.s4)
        case .preparing:
            ProgressView().opacity(spinner ? 1 : 0)
                .task {
                    try? await Task.sleep(for: .milliseconds(300))
                    if !Task.isCancelled { spinner = true }
                }
        case .ready:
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
    }

    private var ratio: CGFloat {
        guard item.size.width > 0, item.size.height > 0 else { return 1 }
        return item.size.width / item.size.height
    }

    private func load(side: CGFloat) async {
        guard case .ready(let photo) = item.state else {
            image = nil
            return
        }
        if let hash = photo.blurhash { blur = await AttachmentImages.shared.blur(hash) }
        let pixels = Int((side * displayScale).rounded(.up))
        guard pixels > 0 else { return }
        image = await AttachmentImages.shared.image(path: photo.url.path, maxPixel: min(pixels, PhotoPreparer.maxSide))
    }
}

/// A thumbnail of the row: the photo, its BlurHash, or a slot while it is
/// prepared; a failed one shows the warning symbol.
private struct PreviewThumbnail: View {
    let item: PreviewItem
    let side: CGFloat
    @State private var image: CGImage?
    @Environment(\.displayScale) private var displayScale

    var body: some View {
        Color.surfaceAlt
            .overlay {
                switch item.state {
                case .failed:
                    Image(systemName: "exclamationmark.triangle").font(.bSymbol(17, weight: .semibold, maximum: 26))
                        .foregroundStyle(Color.warnFg)
                case .preparing:
                    EmptyView()
                case .ready:
                    if let image {
                        Image(decorative: image, scale: 1).resizable().interpolation(.medium).scaledToFill()
                    }
                }
            }
            .frame(width: side, height: side)
            .clipShape(RoundedRectangle(cornerRadius: Radius.tile))
            .task(id: item.state) { await load() }
    }

    private func load() async {
        guard case .ready(let photo) = item.state else {
            image = nil
            return
        }
        if let hash = photo.blurhash, image == nil { image = await AttachmentImages.shared.blur(hash) }
        let pixels = Int((side * displayScale).rounded(.up))
        if let still = await AttachmentImages.shared.image(path: photo.url.path, maxPixel: pixels) { image = still }
    }
}

/// Where a thumbnail's remove control sits: a 44 pt target centred near the
/// tile's top-trailing corner (2 pt in), aligned top-trailing then shifted
/// out, so that it never covers the tile's centre.
enum RemoveTarget {
    static let side: CGFloat = 44
    static let offset = CGSize(width: side / 2 - 2, height: -(side / 2 - 2))

    /// The target's frame over a tile of `tile` points at the origin.
    static func frame(tile: CGFloat) -> CGRect {
        CGRect(x: tile - side + offset.width, y: offset.height, width: side, height: side)
    }
}
