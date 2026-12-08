import BarkingKit
import SwiftUI

/// An album's photos and videos full screen (spec partie H "Plein écran",
/// plan Decisions "viewer zoom"): on black, one item per page, paged
/// sideways within the album, a photo zoomed by pinch or double tap, a
/// video's poster with its play button (never zoomed), closed by a swipe
/// down at 1x. The top bar (close, sender, date, count, details) and the bottom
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
    /// Share hands the system share sheet a temporary copy of the photo or
    /// video; Save answers how the library took it.
    let share: ((PhotoViewerModel.Page) -> ExportedPhoto)?
    let onSave: ((PhotoViewerModel.Page) async -> PhotoSaver.Outcome)?
    let onReply: (() -> Void)?
    /// A video page's play button: the video full screen (`VideoPlayback`).
    let onPlay: ((PhotoViewerModel.Page) -> Void)?
    /// The message sheet, from "Details".
    let details: () -> Details

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    @Environment(\.locale) private var locale
    @Environment(\.openURL) private var openURL
    /// The current page is zoomed in: no paging, no swipe down.
    @State private var zoomed = false
    /// The photo is being pinched: a drag then is never a pull.
    @State private var pinching = false
    /// The drag in progress, for the screen: its kind and how far the
    /// photo is pulled down. Reset however the drag goes, cancelled too
    /// (a pinch, a zoom), springing back.
    @GestureState(resetTransaction: Transaction(animation: Motion.gated(Motion.feedback, reduceMotion: false)))
    private var pull = Pull()
    /// The same drag's kind, for its release, keyed by where it started:
    /// a cancelled drag never gets an end, and its kind must not carry
    /// over to the next one.
    @State private var decided: (start: CGPoint, kind: PhotoViewerModel.Drag)?
    /// A pull released past the threshold: the photo stays there while
    /// the cover goes.
    @State private var released: CGFloat = 0
    @State private var shown: Bool
    @State private var showsDetails = false
    /// "Saved to Photos" shows for 2 s; the counter restarts it.
    @State private var savedLine = 0
    @State private var savedShown = false
    @State private var saving = false
    @State private var saveDenied = false
    @State private var saveFailed = false
    /// What the failed save was: the alert names it.
    @State private var failedKind: AttachmentKind = .photo

    init(model: PhotoViewerModel, fades: Bool, onClose: @escaping (_ animated: Bool) -> Void,
         share: ((PhotoViewerModel.Page) -> ExportedPhoto)? = nil,
         onSave: ((PhotoViewerModel.Page) async -> PhotoSaver.Outcome)? = nil,
         onReply: (() -> Void)? = nil, onPlay: ((PhotoViewerModel.Page) -> Void)? = nil,
         @ViewBuilder details: @escaping () -> Details) {
        self.model = model
        self.fades = fades
        self.onClose = onClose
        self.share = share
        self.onSave = onSave
        self.onReply = onReply
        self.onPlay = onPlay
        self.details = details
        _shown = State(initialValue: !fades)
    }

    var body: some View {
        // Under Reduce Motion the photo stays put; the pull still counts.
        let follow = reduceMotion ? 0 : max(pull.offset, released)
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
        .alert(Text("Barking can’t add to Photos. Allow it in Settings."), isPresented: $saveDenied) {
            Button("Open Settings") {
                if let url = URL(string: UIApplication.openSettingsURLString) { openURL(url) }
            }
            Button("Cancel", role: .cancel) {}
        }
        .alert(failedKind == .video ? Text("Couldn’t save the video") : Text("Couldn’t save the photo"),
               isPresented: $saveFailed) {
            Button("OK", role: .cancel) {}
        }
        // The share sheet is over: its temporary copies go.
        .onDisappear { ExportedPhoto.removeCopies() }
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
                let play = page.kind == .video ? onPlay.map { hook in { hook(page) } } : nil
                Group {
                    if page.kind == .video {
                        VideoPage(page: page, near: model.isNear(index), onPlay: play) {
                            model.toggleBars(voiceOver: voiceOver)
                        }
                    } else {
                        ViewerPage(page: page, near: model.isNear(index), current: current,
                                   zoomed: current ? $zoomed : .constant(false),
                                   onPinch: { if current { pinching = $0 } }) {
                            model.toggleBars(voiceOver: voiceOver)
                        }
                    }
                }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(Text(verbatim: model.spokenLabel(page: index)))
                .accessibilityValue(Text(verbatim: page.durationMs.map {
                    DurationText.spoken(ms: $0, locale: model.language.locale)
                } ?? ""))
                .accessibilityAddTraits(page.kind == .video ? [] : .isImage)
                .modifier(PlaysOnActivation(play: play))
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
        // Zoomed, or pulled down: this drag does not page.
        .scrollDisabled(zoomed || pull.kind == .pull)
        .ignoresSafeArea()
        .simultaneousGesture(pullDown, isEnabled: !zoomed)
        // A page that stops being shown goes back to 1x (`ZoomableImage.current`).
        .onChange(of: model.current) {
            zoomed = false
            pinching = false
        }
        .onChange(of: zoomed) { _, now in if now { decided = nil } }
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

    /// A drag's kind and how far it pulls the photo down.
    private struct Pull: Equatable {
        var kind: PhotoViewerModel.Drag = .undecided
        var offset: CGFloat = 0
    }

    /// A swipe down: mostly vertical and downward at its first move, and
    /// not while the photo is zoomed or pinched (`PhotoViewerModel.drag`);
    /// anything else is the pager's or the photo's. Released short of the
    /// threshold, the photo springs back as the gesture state resets.
    private var pullDown: some Gesture {
        let blocked = zoomed || pinching
        // Measured on the screen: the pager it is attached to moves with the
        // pull, and its own space would take the offset off every move (the
        // photo jittering at half the finger, a release read short of the
        // threshold and too slow).
        return DragGesture(minimumDistance: 12, coordinateSpace: .global)
            .updating($pull) { value, state, _ in
                let kind = PhotoViewerModel.drag(state.kind, translation: value.translation, blocked: blocked)
                state = Pull(kind: kind, offset: kind == .pull ? max(0, value.translation.height) : 0)
            }
            .onChanged { value in
                let before = decided.flatMap { $0.start == value.startLocation ? $0.kind : nil } ?? .undecided
                decided = (value.startLocation,
                           PhotoViewerModel.drag(before, translation: value.translation, blocked: blocked))
            }
            .onEnded { value in
                let kind = decided.flatMap { $0.start == value.startLocation ? $0.kind : nil }
                decided = nil
                guard kind == .pull,
                      model.shouldDismiss(translation: value.translation.height, velocity: value.velocity.height,
                                          zoomed: zoomed)
                else { return }
                released = max(0, value.translation.height)
                close()
            }
    }

    // MARK: Bars

    private var bars: some View {
        let page = model.pages.indices.contains(model.current) ? model.pages[model.current] : nil
        return VStack(spacing: 0) {
            topBar
            Spacer(minLength: 0)
            if savedShown { savedNote }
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
            .lineLimit(2)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .combine)
            if !model.title.isEmpty {
                Text(verbatim: model.title).font(.bMeta)
                    .accessibilityIdentifier("viewer.title")
            }
            barButton("info.circle", label: "Details", identifier: "viewer.details") { showsDetails = true }
        }
        .padding(.horizontal, Space.s2).padding(.vertical, Space.s1)
        .background(Color.scrim.ignoresSafeArea(edges: .top))
    }

    /// The line above the bar after a save: it fades in, stays 2 s and goes.
    /// One element, which VoiceOver is told of once, by the save's
    /// announcement (#134).
    private var savedNote: some View {
        Text("Saved to Photos")
            .font(BarkingFont.sans(.footnote, size: 13, weight: .semibold))
            .lineLimit(2)
            .padding(.horizontal, Space.s2).padding(.vertical, Space.s1)
            .background(Color.scrim, in: .rect(cornerRadius: Radius.tag))
            .padding(.bottom, Space.s1)
            .transition(.opacity)
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("viewer.saved")
    }

    /// Saves the page, asking for add-only access at the first save.
    private func save(_ page: PhotoViewerModel.Page, _ onSave: (PhotoViewerModel.Page) async -> PhotoSaver.Outcome) async {
        guard !saving else { return }
        saving = true
        defer { saving = false }
        switch await onSave(page) {
        case .saved:
            savedLine += 1
            withAnimation(Motion.gated(Motion.feedback, reduceMotion: reduceMotion)) { savedShown = true }
            AccessibilityNotification.Announcement(
                String(localized: "Saved to Photos", bundle: model.language.bundle, locale: model.language.locale)).post()
            let line = savedLine
            try? await Task.sleep(for: .seconds(2))
            guard savedLine == line else { return }
            withAnimation(Motion.gated(Motion.feedback, reduceMotion: reduceMotion)) { savedShown = false }
        case .denied: saveDenied = true
        case .failed:
            failedKind = page.kind
            saveFailed = true
        }
    }

    @ViewBuilder private func bottomBar(_ page: PhotoViewerModel.Page) -> some View {
        let share = model.canShare ? share : nil
        let save = model.canSave ? onSave : nil
        if share != nil || save != nil || onReply != nil {
            HStack(spacing: 0) {
                if let share {
                    ShareButton(item: share(page), page: page)
                        .frame(maxWidth: .infinity)
                }
                if let save {
                    barButton("square.and.arrow.down", label: "Save to Photos", identifier: "viewer.save") {
                        Task { await self.save(page, save) }
                    }
                    .frame(maxWidth: .infinity)
                }
                if let onReply {
                    barButton("arrowshape.turn.up.left", label: "Reply", identifier: "viewer.reply", action: onReply)
                        .frame(maxWidth: .infinity)
                }
            }
            .padding(.horizontal, Space.s2).padding(.vertical, Space.s1)
            .background(Color.scrim.ignoresSafeArea(edges: .bottom))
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
    let onPinch: (Bool) -> Void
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
                    ZoomableImage(image: image, zoomed: $zoomed, current: current, onPinch: onPinch, onTap: onTap)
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

/// A video's page (plan Decisions "tap to play, never autoplay"): its
/// poster at the screen's size, whole, never zoomed, with the 64 pt play
/// button at its centre and the duration under it. The button plays it
/// full screen; a tap elsewhere hides the bars. Only the page shown and
/// its neighbours keep their poster.
private struct VideoPage: View {
    let page: PhotoViewerModel.Page
    let near: Bool
    let onPlay: (() -> Void)?
    let onTap: () -> Void

    @Environment(\.displayScale) private var displayScale
    @State private var size: CGSize = .zero
    @State private var poster: CGImage?

    private struct Load: Equatable {
        let near: Bool
        let pixels: Int
    }

    private static let diameter: CGFloat = 64

    var body: some View {
        Color.clear
            .contentShape(.rect)
            .onTapGesture(perform: onTap)
            .overlay {
                if let poster {
                    Image(decorative: poster, scale: 1).resizable().interpolation(.medium).scaledToFit()
                        .allowsHitTesting(false)
                }
            }
            .overlay { playButton.overlay(alignment: .top) { duration } }
            .onGeometryChange(for: CGSize.self, of: { $0.size }) { size = $0 }
            .task(id: Load(near: near, pixels: pixels)) { await load() }
    }

    @ViewBuilder private var playButton: some View {
        if let onPlay {
            Button(action: onPlay) { PlayButton(diameter: Self.diameter, symbol: 24) }
                .buttonStyle(.plain)
                .accessibilityLabel(Text("Play"))
                .accessibilityIdentifier("viewer.play")
        } else {
            PlayButton(diameter: Self.diameter, symbol: 24)
        }
    }

    /// Under the button, which stays at the centre; on the scrim, as text
    /// on a picture is.
    @ViewBuilder private var duration: some View {
        if let ms = page.durationMs {
            Text(verbatim: DurationText.clock(ms: ms))
                .font(.bMeta).monospacedDigit()
                .foregroundStyle(Color.white.opacity(0.85))
                .dynamicTypeSize(...DynamicTypeSize.accessibility2)
                .lineLimit(1)
                .padding(.horizontal, 6).padding(.vertical, 2)
                .background(Color.scrim, in: RoundedRectangle(cornerRadius: Radius.tag))
                .fixedSize()
                .offset(y: Self.diameter + Space.s2)
                .allowsHitTesting(false)
        }
    }

    /// The screen's long side in pixels, at most 2048.
    private var pixels: Int {
        guard size.width > 0, size.height > 0 else { return 0 }
        return min(Int((max(size.width, size.height) * displayScale).rounded(.up)), PhotoPreparer.maxSide)
    }

    private func load() async {
        guard near else {
            // Far from the page shown: its poster goes (the cache may keep it).
            poster = nil
            return
        }
        let pixels = pixels
        guard pixels > 0 else { return }
        let still = await AttachmentImages.shared.poster(path: page.path, mime: page.mime, maxPixel: pixels)
        guard !Task.isCancelled, let still else { return }
        poster = still
    }
}

/// VoiceOver's double-tap on a video's page plays it; a photo's page has
/// no default action.
private struct PlaysOnActivation: ViewModifier {
    let play: (() -> Void)?

    func body(content: Content) -> some View {
        if let play {
            content
                .accessibilityAction(.default, play)
                .accessibilityAddTraits(.startsMediaSession)
                .accessibilityHint(Text("Double-tap to play the video"))
        } else {
            content
        }
    }
}

/// The bar's Share: the system share sheet with a copy of the photo or
/// video, previewed by a small thumbnail (the video's poster).
private struct ShareButton: View {
    let item: ExportedPhoto
    let page: PhotoViewerModel.Page
    @Environment(\.locale) private var locale
    @State private var thumbnail: Image?

    private var preview: SharePreview<Image, Never> {
        let image = thumbnail ?? Image(systemName: page.kind == .video ? "video" : "photo")
        guard page.kind == .video else { return SharePreview(Text("Photo"), image: image) }
        // The kit's word, as the bubble and the notification say it.
        let video = NotificationContent.attachmentText(AttachmentPreview(kind: .video, count: 1, mixed: false),
                                                       caption: "", bundle: NotificationContent.strings(for: locale))
        return SharePreview(Text(verbatim: video), image: image)
    }

    var body: some View {
        ShareLink(item: item, preview: preview) {
            Image(systemName: "square.and.arrow.up").font(.bSymbol(17, weight: .semibold, maximum: 26))
                .frame(width: 44, height: 44)
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text("Share"))
        .accessibilityIdentifier("viewer.share")
        .task(id: page.path) {
            let still = page.kind == .video
                ? await AttachmentImages.shared.poster(path: page.path, mime: page.mime, maxPixel: 256)
                : await AttachmentImages.shared.image(path: page.path, maxPixel: 256)
            guard let still else { return }
            thumbnail = Image(decorative: still, scale: 1)
        }
    }
}
