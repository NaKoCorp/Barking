import BarkingKit
import SwiftUI

/// An album's photos full screen (spec partie H "Plein écran", plan
/// Decisions "viewer zoom"): on black, one photo per page, paged sideways
/// within the album, zoomed by pinch or double tap, closed by a swipe down
/// at 1x. The top bar (close, sender, date, count, details) and the bottom
/// bar hide with a tap, never under VoiceOver. The transfer line is in the
/// details, never on the photo. Under Reduce Motion it fades in and out,
/// and a swipe down no longer moves the photo.
struct PhotoViewer<Details: View>: View {
    @Bindable var model: PhotoViewerModel
    /// Opened under Reduce Motion: it fades in (the cover did not slide).
    let fades: Bool
    /// Closes the cover; `animated` false once the viewer has faded out.
    let onClose: (_ animated: Bool) -> Void
    /// Hooks of the bottom bar (Task 14): each button shows once its hook
    /// is given, Share and Save only when the model allows them.
    let onShare: ((PhotoViewerModel.Page) -> Void)?
    let onSave: ((PhotoViewerModel.Page) -> Void)?
    let onReply: (() -> Void)?
    /// The message sheet, from "Details".
    let details: () -> Details

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    @Environment(\.locale) private var locale
    /// The current page is zoomed in: no paging, no swipe down.
    @State private var zoomed = false
    /// How far the photo is pulled down.
    @State private var pull: CGFloat = 0
    @State private var pulling = false
    @State private var shown: Bool
    @State private var showsDetails = false

    init(model: PhotoViewerModel, fades: Bool, onClose: @escaping (_ animated: Bool) -> Void,
         onShare: ((PhotoViewerModel.Page) -> Void)? = nil, onSave: ((PhotoViewerModel.Page) -> Void)? = nil,
         onReply: (() -> Void)? = nil, @ViewBuilder details: @escaping () -> Details) {
        self.model = model
        self.fades = fades
        self.onClose = onClose
        self.onShare = onShare
        self.onSave = onSave
        self.onReply = onReply
        self.details = details
        _shown = State(initialValue: !fades)
    }

    var body: some View {
        // Under Reduce Motion the photo stays put; the pull still counts.
        let follow = reduceMotion ? 0 : pull
        ZStack {
            Color.black.opacity(model.dismissOpacity(translation: follow))
                .ignoresSafeArea()
            pager
                .offset(y: follow)
            bars
        }
        .opacity(shown ? 1 : 0)
        .presentationBackground(.clear)
        .statusBarHidden(!barsShown)
        .accessibilityAction(.escape) { close() }
        .sheet(isPresented: $showsDetails) { details() }
        .onChange(of: locale, initial: true) { _, new in model.language = (Bundle.strings(for: new), new) }
        .onAppear {
            guard !shown else { return }
            withAnimation(UITestFlags.noAnimations ? nil : Motion.feedback) { shown = true }
        }
    }

    /// The bars show unless a tap hid them; under VoiceOver always.
    private var barsShown: Bool { !model.barsHidden || voiceOver }

    /// Closes the viewer: the cover slides down, or under Reduce Motion
    /// the viewer fades out first and the cover goes without moving.
    private func close() {
        guard reduceMotion, !UITestFlags.noAnimations else {
            onClose(!reduceMotion)
            return
        }
        withAnimation(Motion.feedback) {
            shown = false
        } completion: {
            onClose(false)
        }
    }

    // MARK: Pages

    private var pager: some View {
        TabView(selection: $model.current) {
            ForEach(Array(model.pages.enumerated()), id: \.element.id) { index, page in
                let current = index == model.current
                ViewerPage(page: page, near: model.isNear(index), current: current,
                           zoomed: current ? $zoomed : .constant(false)) {
                    model.toggleBars(voiceOver: voiceOver)
                }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(Text(verbatim: model.spokenLabel(page: index)))
                .accessibilityAddTraits(.isImage)
                .accessibilityIdentifier("viewer.page.\(index)")
                .accessibilityScrollAction { edge in
                    switch edge {
                    case .trailing: turn(1)
                    case .leading: turn(-1)
                    default: break
                    }
                }
                .accessibilityActions {
                    if index < model.pages.count - 1 { Button("Next photo") { turn(1) } }
                    if index > 0 { Button("Previous photo") { turn(-1) } }
                }
                .tag(index)
            }
        }
        .tabViewStyle(.page(indexDisplayMode: .never))
        .scrollDisabled(zoomed)
        .ignoresSafeArea()
        .simultaneousGesture(pullDown, isEnabled: !zoomed)
        // A page left zoomed in cannot be: paging is off while zoomed.
        .onChange(of: model.current) { zoomed = false }
    }

    /// VoiceOver's pages: one sideways (sliding, or at once under Reduce
    /// Motion), then said.
    private func turn(_ step: Int) {
        let before = model.current
        withAnimation(Motion.gated(Motion.feedback, reduceMotion: reduceMotion)) {
            if step > 0 { model.next() } else { model.previous() }
        }
        guard model.current != before else { return }
        AccessibilityNotification.PageScrolled(AttributedString(model.spokenLabel(page: model.current))).post()
    }

    /// A swipe down: mostly vertical and downward, else the pager's.
    private var pullDown: some Gesture {
        DragGesture(minimumDistance: 12)
            .onChanged { value in
                let down = value.translation.height
                guard pulling || (down > 0 && abs(down) > abs(value.translation.width)) else { return }
                pulling = true
                pull = max(0, down)
            }
            .onEnded { value in
                guard pulling else { return }
                pulling = false
                if model.shouldDismiss(translation: value.translation.height, velocity: value.velocity.height,
                                       zoomed: zoomed) {
                    close()
                } else {
                    withAnimation(Motion.gated(Motion.feedback, reduceMotion: reduceMotion)) { pull = 0 }
                }
            }
    }

    // MARK: Bars

    private var bars: some View {
        let page = model.pages.indices.contains(model.current) ? model.pages[model.current] : nil
        return VStack(spacing: 0) {
            topBar
            Spacer(minLength: 0)
            if let page { bottomBar(page) }
        }
        .foregroundStyle(Color.white)
        .dynamicTypeSize(...DynamicTypeSize.accessibility2)
        .opacity(barsShown ? 1 : 0)
        .allowsHitTesting(barsShown)
        .accessibilityHidden(!barsShown)
        // A fade, Reduce Motion or not.
        .animation(UITestFlags.noAnimations ? nil : Motion.feedback, value: barsShown)
    }

    private var topBar: some View {
        HStack(spacing: Space.s2) {
            barButton("xmark", label: "Close", identifier: "viewer.close") { close() }
            VStack(alignment: .leading, spacing: 0) {
                Text(verbatim: model.sender)
                    .font(BarkingFont.sans(.subheadline, size: 15, weight: .semibold))
                Text(verbatim: MessageSheetModel.dayAndTime(model.date, bundle: model.language.bundle,
                                                            locale: model.language.locale))
                    .font(.bMeta).foregroundStyle(Color.white.opacity(0.85))
            }
            .lineLimit(1)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .combine)
            if !model.title.isEmpty {
                Text(verbatim: model.title).font(.bMeta)
                    .accessibilityIdentifier("viewer.title")
            }
            barButton("info.circle", label: "Details", identifier: "viewer.details") { showsDetails = true }
        }
        .padding(.horizontal, Space.s2).padding(.vertical, Space.s1)
        .background(Color.black.opacity(0.45).ignoresSafeArea(edges: .top))
    }

    @ViewBuilder private func bottomBar(_ page: PhotoViewerModel.Page) -> some View {
        let share = model.canShare ? onShare : nil
        let save = model.canSave ? onSave : nil
        if share != nil || save != nil || onReply != nil {
            HStack(spacing: 0) {
                if let share {
                    barButton("square.and.arrow.up", label: "Share", identifier: "viewer.share") { share(page) }
                        .frame(maxWidth: .infinity)
                }
                if let save {
                    barButton("square.and.arrow.down", label: "Save to Photos", identifier: "viewer.save") {
                        save(page)
                    }
                    .frame(maxWidth: .infinity)
                }
                if let onReply {
                    barButton("arrowshape.turn.up.left", label: "Reply", identifier: "viewer.reply", action: onReply)
                        .frame(maxWidth: .infinity)
                }
            }
            .padding(.horizontal, Space.s2).padding(.vertical, Space.s1)
            .background(Color.black.opacity(0.45).ignoresSafeArea(edges: .bottom))
        }
    }

    private func barButton(_ symbol: String, label: LocalizedStringKey, identifier: String,
                           action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol).font(.bSymbol(17, weight: .semibold, maximum: 26))
                .frame(width: 44, height: 44)
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text(label))
        .accessibilityIdentifier(identifier)
    }
}

/// One page: the photo at the screen's size, zoomable; an animated GIF
/// moving on the page shown (still under Reduce Motion, and zoomable
/// then). Only the page shown and its neighbours keep a decoded image;
/// zoomed in, the photo is decoded again at its full prepared size.
private struct ViewerPage: View {
    let page: PhotoViewerModel.Page
    let near: Bool
    let current: Bool
    @Binding var zoomed: Bool
    let onTap: () -> Void

    @Environment(\.displayScale) private var displayScale
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityPlayAnimatedImages) private var playAnimatedImages
    @State private var size: CGSize = .zero
    @State private var image: CGImage?
    @State private var animation: AnimatedImage?
    @State private var failed = false
    /// Shown only after 300 ms: a quick decode never flashes it.
    @State private var spinner = false

    private struct Load: Equatable {
        let near: Bool
        let pixels: Int
        let animates: Bool
    }

    var body: some View {
        Color.clear
            .overlay {
                if let animation {
                    AnimatedImageView(image: animation, play: true)
                        .contentShape(.rect)
                        .onTapGesture(perform: onTap)
                } else if let image {
                    ZoomableImage(image: image, zoomed: $zoomed, onTap: onTap)
                } else {
                    placeholder
                }
            }
            .onGeometryChange(for: CGSize.self, of: { $0.size }) { size = $0 }
            .task(id: Load(near: near, pixels: pixels, animates: animates)) { await load() }
    }

    private var placeholder: some View {
        Color.clear
            .contentShape(.rect)
            .onTapGesture(perform: onTap)
            .overlay {
                if failed {
                    Image(systemName: "photo").font(.bSymbol(28, weight: .semibold, maximum: 40))
                        .foregroundStyle(Color.white.opacity(0.6))
                } else if near {
                    ProgressView().tint(Color.white).opacity(spinner ? 1 : 0)
                        .task {
                            try? await Task.sleep(for: .milliseconds(300))
                            if !Task.isCancelled { spinner = true }
                        }
                }
            }
    }

    /// The GIF moves: on the page shown, unless Reduce Motion or animated
    /// images are off.
    private var animates: Bool { page.animated && current && !reduceMotion && playAnimatedImages }

    /// The screen's long side in pixels, or the full prepared size once
    /// zoomed; never above the prepared photo's 2048.
    private var pixels: Int {
        guard size.width > 0, size.height > 0 else { return 0 }
        if zoomed { return PhotoPreparer.maxSide }
        return min(Int((max(size.width, size.height) * displayScale).rounded(.up)), PhotoPreparer.maxSide)
    }

    private func load() async {
        guard near else {
            // Far from the page shown: its pixels go (the cache may keep them).
            image = nil
            animation = nil
            return
        }
        let pixels = pixels
        guard pixels > 0 else { return }
        if animates, let gif = await AttachmentImages.shared.animated(path: page.path, maxPixel: pixels) {
            guard !Task.isCancelled else { return }
            animation = gif
            return
        }
        // The sharper decode replaces the shown one only once ready.
        let still = await AttachmentImages.shared.image(path: page.path, maxPixel: pixels)
        guard !Task.isCancelled else { return }
        animation = nil
        if let still {
            image = still
        } else if image == nil {
            failed = true
        }
    }
}
