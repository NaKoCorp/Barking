import BarkingKit
import SwiftUI

extension MediaKind {
    /// The tab's identifier for UI tests (`mediaPicker.tab.<slug>`), the
    /// same in every language.
    var slug: String {
        switch self {
        case .gif: "gif"
        case .sticker: "sticker"
        case .clip: "clip"
        case .meme: "meme"
        }
    }

    /// The tab's name (spec §9.2).
    var tabLabel: LocalizedStringKey {
        switch self {
        case .gif: "GIFs"
        case .sticker: "Stickers"
        case .clip: "Clips"
        case .meme: "Memes"
        }
    }

    /// "No stickers": a trending page without entries.
    var noneLabel: LocalizedStringKey {
        switch self {
        case .gif: "No GIFs"
        case .sticker: "No stickers"
        case .clip: "No clips"
        case .meme: "No memes"
        }
    }

    /// "No stickers for “chat”".
    func noneLabel(for query: String) -> LocalizedStringKey {
        switch self {
        case .gif: "No GIFs for “\(query)”"
        case .sticker: "No stickers for “\(query)”"
        case .clip: "No clips for “\(query)”"
        case .meme: "No memes for “\(query)”"
        }
    }

    /// This build has no usable key for the kind's provider.
    var notConfiguredLabel: LocalizedStringKey {
        switch self {
        case .gif: "GIFs are unavailable in this version"
        case .sticker: "Stickers are unavailable in this version"
        case .clip: "Clips are unavailable in this version"
        case .meme: "Memes are unavailable in this version"
        }
    }

    /// The hint of a grid cell.
    var cellHint: LocalizedStringKey {
        switch self {
        case .gif: "Shows this GIF before sending."
        case .sticker: "Shows this sticker before sending."
        case .clip: "Shows this clip before sending."
        case .meme: "Shows this meme before sending."
        }
    }
}

/// The media sheet (spec §9.2, §9.3): a medium sheet over the conversation,
/// one segmented tab per kind, one search field ("Search KLIPY", as
/// Klipy requires) shared by the tabs, the provider's grey mark, then the
/// open tab's grid of muted previews, each fetched by the core. A tap shows
/// the media larger with what the provider says about it (a clip with its
/// sound); "Send" there sends, with a light haptic, and closes. A tab whose
/// provider is off shows that provider's warning in place of its grid.
struct MediaPickerView: View {
    @State private var model: MediaPickerModel
    /// My other devices, named by the warning of a tab whose provider is off.
    let linkedDevices: Int
    /// That warning changed since the version accepted ("Updated").
    let updated: Bool
    @Environment(\.dismiss) private var dismiss
    @FocusState private var searching: Bool
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.locale) private var locale
    /// The result shown before sending; nil: the grid.
    @State private var selected: MediaResultInfo?
    /// The grid's first visible cell, kept so "Back" returns to it.
    @State private var scrolledTo: Int?
    /// The sheet's height: a chosen media opens it fully, so its title and
    /// tags show above "Send" without scrolling.
    @State private var detent: PresentationDetent = .medium

    private let columns = [GridItem(.adaptive(minimum: 104, maximum: 200), spacing: Space.s1)]
    /// Stickers: four square columns, transparency shown.
    private let stickerColumns = Array(repeating: GridItem(.flexible(), spacing: Space.s1), count: 4)

    init(core: CoreService, linkedDevices: Int = 0, updated: Bool = false,
         send: @escaping @MainActor (MediaInfo) async -> Bool) {
        self.linkedDevices = linkedDevices
        self.updated = updated
        _model = State(initialValue: MediaPickerModel(core: core, send: send))
    }

    var body: some View {
        Group {
            if let selected {
                detail(selected)
                    .transition(.opacity)
            } else {
                VStack(spacing: Space.s2) {
                    tabs
                    if case .consent(let provider) = model.state {
                        consent(provider)
                    } else {
                        header
                        content.frame(maxWidth: .infinity, maxHeight: .infinity)
                    }
                }
                .transition(.opacity)
            }
        }
        .animation(Motion.gated(Motion.feedback, reduceMotion: reduceMotion), value: selected?.media.id)
        .padding(.top, Space.s4)
        .background(Color.surface)
        // A container: its controls keep their own identifiers.
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("mediaPicker")
        .presentationDetents([.medium, .large], selection: $detent)
        .onChange(of: selected?.media.id) { _, id in if id != nil { detent = .large } }
        .presentationBackground(Color.surface)
        .task { await model.load() }
        .onChange(of: model.done) { _, done in if done { dismiss() } }
        .onDisappear { model.stop() }
    }

    /// The app's segmented control (the one segmented look, B2; a menu at
    /// accessibility sizes); a tap only (no swipe between tabs: it would
    /// fight the grid's scroll and the back gesture).
    private var tabs: some View {
        BarkingSegmented("Kind", selection: Binding(get: { model.tab }, set: { kind in
            scrolledTo = nil
            model.tab = kind
            Task { await model.select(kind) }
        }), options: MediaKind.allCases.map { ($0, $0.tabLabel) }, identifier: "mediaPicker.tabs",
           optionID: { "mediaPicker.tab.\($0.slug)" })
        .padding(.horizontal, Space.gutter)
    }

    private var header: some View {
        VStack(alignment: .trailing, spacing: Space.s1) {
            HStack(spacing: Space.s2) {
                Image(systemName: "magnifyingglass").font(.bSymbol(15, weight: .semibold, maximum: 22))
                    .foregroundStyle(Color.fgMuted)
                    .accessibilityHidden(true)
                // "Search KLIPY": the provider's own wording, required by its terms.
                TextField(searchPrompt, text: $model.query)
                    .focused($searching)
                    .submitLabel(.search)
                    .autocorrectionDisabled()
                    .onSubmit { Task { await model.retry() } }
                    .accessibilityIdentifier("mediaPicker.search")
            }
            .padding(.horizontal, Space.s4).padding(.vertical, Space.s3)
            .background(Color.surfaceAlt, in: .capsule)
            brand
        }
        .padding(.horizontal, Space.gutter)
    }

    /// "Search KLIPY": the brand of the open tab's provider.
    private var searchPrompt: LocalizedStringKey {
        if let name = model.provider?.name { "Search \(name.uppercased())" } else { "Search" }
    }

    /// The provider's mark, in the app's grey (not its colours).
    @ViewBuilder private var brand: some View {
        if let name = model.provider?.name {
            Text(verbatim: name.uppercased())
                .font(BarkingFont.mono(.caption2, size: 11, weight: .semibold))
                .foregroundStyle(Color.fgMuted)
                .accessibilityLabel(Text(verbatim: name))
                .accessibilityIdentifier("mediaPicker.brand")
        }
    }

    /// The tab's provider is off (spec §9.3): its warning, "Not now"
    /// closes the sheet, "Use {provider}" turns it on and every tab it
    /// serves shows its grid.
    private func consent(_ provider: MediaProviderInfo) -> some View {
        ProviderWarningContent(provider: provider, linkedDevices: linkedDevices, updated: updated)
            .ctaBar {
                if model.enableFailed {
                    Text("Not saved. Try again.").font(.bBodySmall).foregroundStyle(Color.fgMuted)
                        .accessibilityIdentifier("mediaPicker.notSaved")
                }
                PrimaryButton("Not now", identifier: "mediaPicker.notNow") { dismiss() }
                SecondaryButton("Use \(provider.name)") {
                    Task { await model.enable() }
                }
                .accessibilityIdentifier("mediaPicker.use")
            }
    }

    /// One result before it is sent: the media at the sheet's width (its
    /// preview, already fetched for the grid: nothing more is asked), what
    /// the provider says about it, and "Send". A clip plays with its sound:
    /// opening it was the choice; its speaker button cuts it. "Back"
    /// returns to the grid where it was.
    private func detail(_ result: MediaResultInfo) -> some View {
        let details = MediaDetails(title: result.title, tags: result.tags)
        let kind = MediaKind(info: result.media) ?? model.tab
        return VStack(spacing: 0) {
            HStack {
                Button { selected = nil } label: {
                    Label("Back", systemImage: "chevron.left").font(.bButton)
                        .foregroundStyle(Color.accent)
                        .frame(minHeight: 44)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("mediaPicker.back")
                Spacer(minLength: Space.s4)
                brand
            }
            .padding(.horizontal, Space.gutter)
            ScrollView {
                VStack(alignment: .leading, spacing: Space.s4) {
                    Group {
                        if kind == .clip, result.previewFormat == .mp4 {
                            DetailClip(result: result, kind: kind, model: model)
                        } else {
                            MediaPreviewCell(url: result.previewUrl, kind: kind, format: result.previewFormat,
                                             ratio: Self.ratio(result.media), model: model, radius: Radius.card)
                                .frame(maxWidth: kind == .sticker ? 240 : .infinity)
                                .accessibilityElement(children: .ignore)
                                .accessibilityLabel(Text(verbatim: MediaBubble.spokenLabel(kind: kind, title: result.title, bundle: .strings(for: locale), locale: locale)))
                        }
                    }
                    .frame(maxWidth: .infinity)
                    .accessibilityIdentifier("mediaPicker.preview")
                    if !details.isEmpty { MediaDetailsCard(details: details) }
                }
                .padding(.horizontal, Space.gutter)
                .padding(.vertical, Space.s2)
            }
            PrimaryButton("Send", identifier: "mediaPicker.send") {
                Haptic.send.play()
                Task { await model.send(result) }
            }
            .padding(.horizontal, Space.gutter)
            .padding(.top, Space.s2)
            .padding(.bottom, Space.s4)
        }
    }

    @ViewBuilder private var content: some View {
        let kind = model.tab
        switch model.state {
        case .loading:
            ProgressView().controlSize(.regular)
        case .results(let slots):
            ScrollView {
                LazyVGrid(columns: kind == .sticker ? stickerColumns : columns, spacing: Space.s1) {
                    ForEach(Array(slots.enumerated()), id: \.offset) { i, slot in
                        cell(slot, index: i, kind: kind).id(i)
                    }
                }
                .scrollTargetLayout()
                .padding(.horizontal, Space.gutter)
                .padding(.bottom, Space.s4)
            }
            // Each tab its own grid: another tab starts at its top.
            .id(kind)
            .scrollPosition(id: $scrolledTo, anchor: .top)
            .scrollDismissesKeyboard(.immediately)
        case .empty(let query) where query.isEmpty:
            message(Text(kind.noneLabel))
        case .empty(let query):
            message(Text(kind.noneLabel(for: query)))
        case .offline:
            message(Text("You're offline"))
        case .unreachable:
            Button { Task { await model.retry() } } label: {
                Text("\(model.provider?.name ?? "") is unreachable · Retry").font(.bBody.weight(.semibold))
                    .foregroundStyle(Color.accent)
                    .frame(minHeight: 44)
                    .padding(.horizontal, Space.gutter)
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("mediaPicker.retry")
        case .rateLimited:
            message(Text("\(model.provider?.name ?? "") is busy · Try again in a minute"))
        case .notConfigured:
            message(Text(kind.notConfiguredLabel))
        case .consent:
            // Shown in place of the header and the grid (`body`).
            EmptyView()
        }
    }

    private func message(_ text: Text) -> some View {
        text.font(.bBody).foregroundStyle(Color.fgMuted)
            .multilineTextAlignment(.center)
            .padding(.horizontal, Space.gutter)
            .accessibilityIdentifier("mediaPicker.state")
    }

    /// An entry of the grid: a result to tap, or an unavailable one in its
    /// place (spec §10), neutral and not selectable.
    @ViewBuilder private func cell(_ slot: MediaSlotInfo, index: Int, kind: MediaKind) -> some View {
        if let result = model.result(at: index) {
            Button {
                searching = false
                selected = result
            } label: {
                MediaPreviewCell(url: result.previewUrl, kind: kind, format: result.previewFormat,
                                 ratio: kind == .sticker ? 1 : Self.ratio(result.media), model: model)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(Text(verbatim: MediaBubble.spokenLabel(kind: kind, title: result.title, bundle: .strings(for: locale), locale: locale)))
            .accessibilityValue(kind == .clip ? Text("With sound") : Text(verbatim: ""))
            .accessibilityHint(Text(kind.cellHint))
            .accessibilityIdentifier("mediaPicker.cell.\(index)")
        } else if case .unavailable(let width, let height) = slot {
            UnavailableCell(ratio: kind == .sticker ? 1 : Self.ratio(width: width, height: height))
                .accessibilityIdentifier("mediaPicker.cell.\(index)")
        }
    }

    /// The cell keeps the media's shape, within reason, before it loads.
    static func ratio(_ media: MediaInfo) -> CGFloat { ratio(width: media.width, height: media.height) }

    /// Square when the provider gave no size.
    static func ratio(width: UInt16, height: UInt16) -> CGFloat {
        guard width > 0, height > 0 else { return 1 }
        return min(max(CGFloat(width) / CGFloat(height), 0.75), 1.78)
    }
}

/// An entry the provider gave that cannot be shown: a neutral slot of its
/// size, in its place, never chosen.
private struct UnavailableCell: View {
    let ratio: CGFloat

    var body: some View {
        Color.surfaceAlt
            .aspectRatio(ratio, contentMode: .fit)
            .frame(minWidth: 44, minHeight: 44)
            .overlay {
                Text("Unavailable").font(.bBodySmall).foregroundStyle(Color.fgMuted)
                    .lineLimit(1).minimumScaleFactor(0.7)
                    .padding(Space.s1)
            }
            .clipShape(.rect(cornerRadius: Radius.tile))
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text("Unavailable"))
    }
}

/// One result: a slot of the reserved size (neutral, or clear for a
/// sticker so its transparency shows), then the preview: an MP4 in the
/// player, anything else decoded by ImageIO; still under Reduce Motion. A
/// clip stays muted here, a small speaker in its corner says it has sound.
private struct MediaPreviewCell: View {
    let url: String
    let kind: MediaKind
    let format: MediaFormatInfo
    let ratio: CGFloat
    let model: MediaPickerModel
    var radius: CGFloat = Radius.tile
    @State private var data: Data?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityPlayAnimatedImages) private var playAnimatedImages

    var body: some View {
        (kind == .sticker ? Color.clear : Color.surfaceAlt)
            .aspectRatio(ratio, contentMode: .fit)
            .frame(minWidth: 44, minHeight: 44)
            .overlay {
                if let data {
                    if format == .mp4 {
                        MediaPlayer(data: data)
                    } else {
                        AnimatedImageView(data: data, play: !(reduceMotion || !playAnimatedImages))
                    }
                }
            }
            .clipShape(.rect(cornerRadius: radius))
            .overlay(alignment: .bottomTrailing) {
                if kind == .clip {
                    Image(systemName: "speaker.wave.2").font(.bSymbol(15, weight: .semibold, maximum: 22))
                        .foregroundStyle(Color.white)
                        .padding(Space.s1)
                        .background(Color.black.opacity(0.45), in: .circle)
                        .padding(Space.s1)
                        .accessibilityHidden(true)
                }
            }
            .contentShape(.rect)
            // Cancelled when the cell leaves: its preview is then not kept.
            .task(id: url) {
                let d = await model.preview(url, kind: kind)
                if !Task.isCancelled { data = d }
            }
            // Off screen, the decoder goes: many at once fail.
            .onDisappear { data = nil }
    }
}

/// A clip chosen in the sheet: its preview (the clip itself, already
/// fetched for the grid), played with its sound and the speaker button.
private struct DetailClip: View {
    let result: MediaResultInfo
    let kind: MediaKind
    let model: MediaPickerModel
    @State private var data: Data?

    var body: some View {
        Group {
            if let data {
                SheetClip(bytes: data, title: result.title, ratio: MediaPickerView.ratio(result.media),
                          startsWithSound: true)
            } else {
                Color.surfaceAlt
                    .aspectRatio(MediaPickerView.ratio(result.media), contentMode: .fit)
                    .clipShape(.rect(cornerRadius: Radius.card))
            }
        }
        .task(id: result.previewUrl) {
            let d = await model.preview(result.previewUrl, kind: kind)
            if !Task.isCancelled { data = d }
        }
    }
}
