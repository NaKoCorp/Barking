import BarkingKit
import SwiftUI

/// The GIF picker (spec GIF §9.4): a medium sheet over the conversation,
/// "Search KLIPY" as Klipy requires, trending then search results in a grid
/// of muted MP4s, each fetched by the core. A tap shows the GIF larger with
/// what the provider says about it; "Send" there sends, with a light
/// haptic, and closes.
struct GifPickerView: View {
    /// The provider's name, as the core gives it.
    let providerName: String
    @State private var model: GifPickerModel
    @Environment(\.dismiss) private var dismiss
    @FocusState private var searching: Bool
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// The result shown before sending; nil: the grid.
    @State private var selected: MediaResultInfo?
    /// The grid's first visible cell, kept so "Back" returns to it.
    @State private var scrolledTo: Int?
    /// The sheet's height: a chosen GIF opens it fully, so its title and
    /// tags show above "Send" without scrolling.
    @State private var detent: PresentationDetent = .medium

    private let columns = [GridItem(.adaptive(minimum: 104, maximum: 200), spacing: Space.s1)]

    init(core: CoreService, providerName: String, send: @escaping @MainActor (MediaInfo) async -> Bool) {
        self.providerName = providerName
        _model = State(initialValue: GifPickerModel(core: core, send: send))
    }

    var body: some View {
        Group {
            if let selected {
                preview(selected)
                    .transition(.opacity)
            } else {
                VStack(spacing: Space.s2) {
                    header
                    content.frame(maxWidth: .infinity, maxHeight: .infinity)
                }
                .transition(.opacity)
            }
        }
        .animation(Motion.gated(Motion.feedback, reduceMotion: reduceMotion), value: selected?.media.id)
        .padding(.top, Space.s4)
        .background(Color.surface)
        // A container: its controls keep their own identifiers.
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("gifPicker")
        .presentationDetents([.medium, .large], selection: $detent)
        .onChange(of: selected?.media.id) { _, id in if id != nil { detent = .large } }
        .presentationBackground(Color.surface)
        .task { await model.load() }
        .onChange(of: model.done) { _, done in if done { dismiss() } }
        .onDisappear { model.stop() }
    }

    private var header: some View {
        VStack(alignment: .trailing, spacing: Space.s1) {
            HStack(spacing: Space.s2) {
                Image(systemName: "magnifyingglass").font(.bSymbol(15, weight: .semibold, maximum: 22))
                    .foregroundStyle(Color.fgMuted)
                    .accessibilityHidden(true)
                // Klipy's own wording, required by its terms.
                TextField("Search KLIPY", text: $model.query)
                    .focused($searching)
                    .submitLabel(.search)
                    .autocorrectionDisabled()
                    .onSubmit { Task { await model.retry() } }
            }
            .padding(.horizontal, Space.s4).padding(.vertical, Space.s3)
            .background(Color.surfaceAlt, in: .capsule)
            brand
        }
        .padding(.horizontal, Space.gutter)
    }

    /// The provider's mark, in the app's grey (not its colours).
    private var brand: some View {
        Text(verbatim: providerName.uppercased())
            .font(BarkingFont.mono(.caption2, size: 11, weight: .semibold))
            .foregroundStyle(Color.fgMuted)
            .accessibilityLabel(Text(verbatim: providerName))
            .accessibilityIdentifier("gifPicker.brand")
    }

    /// One result before it is sent: the GIF at the sheet's width (its
    /// preview, already fetched for the grid: nothing more is asked), what
    /// the provider says about it, and "Send". "Back" returns to the grid
    /// where it was.
    private func preview(_ result: MediaResultInfo) -> some View {
        let details = MediaDetails(title: result.title, tags: result.tags)
        return VStack(spacing: 0) {
            HStack {
                Button { selected = nil } label: {
                    Label("Back", systemImage: "chevron.left").font(.bButton)
                        .foregroundStyle(Color.accent)
                        .frame(minHeight: 44)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("gifPicker.back")
                Spacer(minLength: Space.s4)
                brand
            }
            .padding(.horizontal, Space.gutter)
            ScrollView {
                VStack(alignment: .leading, spacing: Space.s4) {
                    GifPreviewCell(url: result.previewUrl, ratio: Self.ratio(result.media), model: model,
                                   radius: Radius.card)
                        .frame(maxWidth: .infinity)
                        .accessibilityElement(children: .ignore)
                        .accessibilityLabel(details.title.isEmpty ? Text("GIF") : Text("GIF: \(details.title)"))
                        .accessibilityIdentifier("gifPicker.preview")
                    if !details.isEmpty { MediaDetailsCard(details: details) }
                }
                .padding(.horizontal, Space.gutter)
                .padding(.vertical, Space.s2)
            }
            PrimaryButton("Send", identifier: "gifPicker.send") {
                Haptic.send.play()
                Task { await model.send(result) }
            }
            .padding(.horizontal, Space.gutter)
            .padding(.top, Space.s2)
            .padding(.bottom, Space.s4)
        }
    }

    @ViewBuilder private var content: some View {
        switch model.state {
        case .loading:
            ProgressView().controlSize(.regular)
        case .results(let results):
            ScrollView {
                LazyVGrid(columns: columns, spacing: Space.s1) {
                    ForEach(Array(results.enumerated()), id: \.offset) { i, result in
                        cell(result, index: i).id(i)
                    }
                }
                .scrollTargetLayout()
                .padding(.horizontal, Space.gutter)
                .padding(.bottom, Space.s4)
            }
            .scrollPosition(id: $scrolledTo, anchor: .top)
            .scrollDismissesKeyboard(.immediately)
        case .empty(let query) where query.isEmpty:
            message(Text("No GIFs"))
        case .empty(let query):
            message(Text("No GIFs for “\(query)”"))
        case .offline:
            message(Text("You're offline"))
        case .unreachable:
            Button { Task { await model.retry() } } label: {
                Text("\(providerName) is unreachable · Retry").font(.bBody.weight(.semibold))
                    .foregroundStyle(Color.accent)
                    .frame(minHeight: 44)
                    .padding(.horizontal, Space.gutter)
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("gifPicker.retry")
        case .rateLimited:
            message(Text("\(providerName) is busy · Try again in a minute"))
        case .notConfigured:
            message(Text("GIFs are unavailable in this version"))
        }
    }

    private func message(_ text: Text) -> some View {
        text.font(.bBody).foregroundStyle(Color.fgMuted)
            .multilineTextAlignment(.center)
            .padding(.horizontal, Space.gutter)
            .accessibilityIdentifier("gifPicker.state")
    }

    private func cell(_ result: MediaResultInfo, index: Int) -> some View {
        Button {
            searching = false
            selected = result
        } label: {
            GifPreviewCell(url: result.previewUrl, ratio: Self.ratio(result.media), model: model)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(result.title.isEmpty ? Text("GIF") : Text(verbatim: result.title))
        .accessibilityHint(Text("Shows this GIF before sending."))
        .accessibilityIdentifier("gifPicker.result.\(index)")
    }

    /// The cell keeps the GIF's shape, within reason, before it loads.
    static func ratio(_ gif: MediaInfo) -> CGFloat {
        guard gif.width > 0, gif.height > 0 else { return 1 }
        return min(max(CGFloat(gif.width) / CGFloat(gif.height), 0.75), 1.78)
    }
}

/// One result: a neutral slot of the reserved size, then the preview.
private struct GifPreviewCell: View {
    let url: String
    let ratio: CGFloat
    let model: GifPickerModel
    var radius: CGFloat = Radius.tile
    @State private var data: Data?

    var body: some View {
        Color.surfaceAlt
            .aspectRatio(ratio, contentMode: .fit)
            .frame(minWidth: 44, minHeight: 44)
            .overlay {
                if let data { MediaPlayer(data: data) }
            }
            .clipShape(.rect(cornerRadius: radius))
            .contentShape(.rect)
            // Cancelled when the cell leaves: its preview is then not kept.
            .task(id: url) {
                let d = await model.preview(url)
                if !Task.isCancelled { data = d }
            }
            // Off screen, the decoder goes: many at once fail.
            .onDisappear { data = nil }
    }
}
