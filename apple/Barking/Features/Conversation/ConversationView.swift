import AVFoundation
import BarkingKit
import PhotosUI
import SwiftUI

/// Screen 4 of the mockup, without the "Send from" chooser. Each bubble
/// has its time and state line under it (spec Lot M §6.3); a bubble opens
/// the message sheet (§6.4), which tells each message's delivery.
struct ConversationView: View {
    let core: CoreService
    @State private var model: ConversationModel
    @Environment(\.scenePhase) private var phase
    /// Its cover hides the conversation: nothing is seen under it (nil in
    /// previews and renders).
    @Environment(LockController.self) private var lock: LockController?
    /// Told while this conversation is on screen: syncs every 15 s.
    @Environment(\.syncLoop) private var syncLoop
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// The app's language: notices and quotes follow it, not only the device's.
    @Environment(\.locale) private var locale
    /// Saves the draft once typing stops for 2 s; restarted by each change.
    @State private var draftSave: Task<Void, Never>?
    /// The message whose sheet is open.
    @State private var sheetOf: SheetTarget?
    /// The message the emoji picker is open for.
    @State private var reactingTo: SheetTarget?
    /// The message the delete confirmation is open for, as it was then.
    @State private var confirming: ConversationModel.Item?
    /// My linked devices when the confirmation opened: its title says "all your devices".
    @State private var confirmingDevices = 0
    /// The unverified banner's safety code, in a sheet: a
    /// `navigationDestination(isPresented:)` in the chats' path-bound stack
    /// looped SwiftUI's layout at 100 % CPU on the push.
    @State private var verifying = false
    /// My code, from the "card too large" notice.
    @State private var showsMyCode = false
    /// The screen's height under the bar, keyboard or not: the banners take
    /// half of it at most (0 until measured).
    @State private var contentHeight: CGFloat = 0
    /// The width `contentHeight` was measured at.
    @State private var contentWidth: CGFloat = 0
    /// The banners' height at their ideal size (`bannerArea`).
    @State private var bannersHeight: CGFloat = 0

    /// A message to bring into view once the conversation is loaded.
    let focus: Int64?
    @State private var scrollTarget: Int64?
    /// The last message is in view (within `bottomSlack`).
    @State private var atBottom = true
    private static let bottomSlack: CGFloat = 24
    /// The reader left the conversation at its last message: a shrink (the
    /// keyboard, banners above) keeps it in view. Set by their own scrolls,
    /// a focused message and a send that scrolls down, never by a shrink.
    @State private var pinned = true

    private struct SheetTarget: Identifiable { let id: Int64 }

    /// The "+" menu's sources (spec partie C, D): the picker and what was
    /// picked in it, the camera, the alerts when the camera was refused or
    /// is restricted.
    @State private var pickingPhotos = false
    @State private var pickedPhotos: [PhotosPickerItem] = []
    @State private var capturing = false
    @State private var cameraDenied = false
    @State private var cameraRestricted = false
    /// The document picker is up (spec partie F).
    @State private var pickingFile = false
    /// Prepares and sends the albums, app-wide; kept as state so that the
    /// view and its model share the one made in previews.
    @State private var sender: AttachmentSender
    /// The preview sheet open, with its photos.
    @State private var preview: SendPreviewModel?
    /// The album open full screen, at the photo tapped.
    @State private var viewing: PhotoViewerModel?
    /// The message whose video plays full screen, from this conversation.
    @State private var playing: Int64?

    /// GIFs as the core holds them (spec GIF §9.1): read again at each tap.
    @State private var gifs: MediaSettingsModel
    /// The GIF sheet open: the warning, or the picker. One sheet at a time.
    @State private var gifSheet: GifSheet?
    /// "Use Klipy" was tapped: once the warning has gone, the picker opens
    /// if the core stored the consent.
    @State private var enabling: Task<Bool, Never>?
    /// The GIF bubble whose tap opened the warning: it loads once GIFs are
    /// on, in place of the picker.
    @State private var warningFor: Int64?
    /// The media of this conversation: their state while shown, their requests.
    @State private var gifLoads: MediaLoads
    /// Which clip has sound, app-wide (spec §7.1).
    @Environment(ClipAudio.self) private var clipAudio: ClipAudio?
    /// The app's one audio owner: the recorder takes it (nil in previews,
    /// which then have no microphone).
    @Environment(AudioFocus.self) private var audioFocus: AudioFocus?
    /// Plays the voice bubbles, app-wide (nil in previews).
    @Environment(VoicePlayer.self) private var player: VoicePlayer?
    /// Opens a lone file: Quick Look, or the share sheet for web content
    /// (partie F); its `failed` puts the error under that bubble only.
    @State private var fileOpener = FileOpener()
    /// The voice recording of this conversation (partie E), made at the
    /// first appearance, once the audio owner can be read.
    @State private var recorder: VoiceRecorderModel?
    /// The voice drafts, the app's, shared by the recorder and the model.
    @State private var voiceDrafts: VoiceDraftStore

    private enum GifSheet: Identifiable {
        /// The warning, the picker, or Settings › Media (from
        /// "Load automatically ›", over the conversation).
        case warning, picker, settings
        var id: Self { self }
    }

    /// `sender` and `voiceDrafts` are the app's; without them (previews),
    /// ones of this screen only, whose sends stop when it goes.
    init(core: CoreService, contact: String, focus: Int64? = nil, sender: AttachmentSender? = nil,
         voiceDrafts: VoiceDraftStore? = nil) {
        self.core = core
        self.focus = focus
        let sender = sender ?? AttachmentSender(core: core)
        _sender = State(initialValue: sender)
        let drafts = voiceDrafts ?? VoiceDraftStore()
        _voiceDrafts = State(initialValue: drafts)
        _model = State(initialValue: ConversationModel(contact: contact, core: core, sender: sender,
                                                       voiceDrafts: drafts))
        _gifs = State(initialValue: MediaSettingsModel(core: core))
        _gifLoads = State(initialValue: MediaLoads(core: core))
    }

    // In parts: as one expression, `body` went past the type checker's
    // time limit on the CI runner.
    var body: some View {
        lifecycle(presentations(content))
    }

    private var content: some View {
        VStack(spacing: 0) {
            // At accessibility sizes only key changed and a notice stay
            // here; the others are the thread's first rows.
            bannerArea
            // A system line like the day separators, not a banner: the root
            // key did not change (§7.7).
            if let line = model.deviceChangedText {
                Text(verbatim: line)
                    .font(BarkingFont.mono(.caption2, size: 11)).foregroundStyle(Color.fgSoft)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity)
                    .padding(.horizontal, 16).padding(.top, 8)
                    .accessibilityIdentifier("conversation.deviceChanged")
            }
            messages
                .overlay {
                    // With the banners in the thread, it is under them there.
                    if model.loaded, model.items.isEmpty, !Self.bannersScroll(dynamicTypeSize) {
                        EmptyConversation(name: model.name)
                    }
                }
            if let e = model.sendError {
                Text(LocalizedStringKey(e)).font(.footnote).foregroundStyle(Color.danger).padding(.horizontal, 16)
            }
            if model.sendingClosed {
                // Nothing can go to, or from, an excluded identity
                // (anti-abuse spec §6.6): the thread stays readable, the
                // composer gives way.
                Text(model.identityExcluded ? "NakoCorp excluded your identity from Barking. You can no longer send messages."
                                            : "You can no longer send messages to this contact.")
                    .font(.footnote).foregroundStyle(Color.fgMuted)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: .infinity)
                    .padding(.horizontal, 16).padding(.vertical, 12)
                    // The composer's own ground and hairline: the bar stays in place.
                    .background(Color.surfaceCard)
                    .overlay(alignment: .top) { Rectangle().fill(Color.border).frame(height: 1) }
                    .accessibilityIdentifier("conversation.excludedComposer")
            } else {
                ComposerView(model: model, onMedia: { openMedia() }, onPhotos: { pickingPhotos = true },
                             onCamera: CameraAccess.hasCamera ? { openCamera() } : nil,
                             onFile: { pickingFile = true }, recorder: recorder)
            }
        }
        // The tallest seen at this width: a keyboard only takes height away,
        // so it never moves the banners' share; a rotation (a new width)
        // starts over.
        .onGeometryChange(for: CGSize.self, of: { $0.size }) { size in
            if size.width != contentWidth {
                contentWidth = size.width
                contentHeight = size.height
            } else {
                contentHeight = max(contentHeight, size.height)
            }
        }
        .background(Color.surface)
        .navigationBarTitleDisplayMode(.inline)
    }

    /// The banners scroll with the thread, as its first rows, rather than
    /// stay pinned above it (plan Decision "AX3 banners", H-V2): at AX3 two
    /// of them took two thirds of the screen, and an album with its cancel
    /// no longer fit in what was left. Below accessibility sizes they stay
    /// pinned (`bannerArea`).
    static func bannersScroll(_ size: DynamicTypeSize) -> Bool {
        size.isAccessibilitySize
    }

    /// The conversation's banners, for where each one goes.
    enum BannerKind: CaseIterable {
        case excluded, keyChanged, unverified, pendingInvite, noInvitation, notice
    }

    /// Only the persistent, non-urgent ones scroll with the thread at
    /// accessibility sizes (not verified, the invitation). A failure notice
    /// must be seen where the user is, at the bottom of the thread, and a
    /// key change is a security warning that can come mid-session: both
    /// stay pinned above the thread at every size, as does an exclusion,
    /// which explains why the composer is gone.
    static func scrollsWithThread(_ kind: BannerKind, at size: DynamicTypeSize) -> Bool {
        guard bannersScroll(size) else { return false }
        switch kind {
        case .unverified, .pendingInvite, .noInvitation: return true
        case .excluded, .keyChanged, .notice: return false
        }
    }

    /// Which banners a place shows: above the thread, or in it.
    private func shows(_ kind: BannerKind, inThread: Bool) -> Bool {
        Self.scrollsWithThread(kind, at: dynamicTypeSize) == inThread
    }

    /// The pinned banners whole (all of them below accessibility sizes): when they no longer fit half
    /// the screen (two or three stacked at accessibility sizes), they
    /// scroll in that half rather than cut their words, and every action
    /// stays within reach (invitations/rescue §11.1, AX5).
    ///
    /// The banners' own height is measured (a hidden copy at their ideal
    /// height) rather than left to `ViewThatFits`: on iOS 26 that one took
    /// the whole half it was offered, the banner centred in empty space. The
    /// half is of the screen without the keyboard (`contentHeight`), so a
    /// keyboard does not resize the banners too: the messages resize once
    /// and keep their last line in view.
    private var bannerArea: some View {
        let cap = contentHeight > 0 ? contentHeight / 2 : .infinity
        return Group {
            if bannersHeight <= cap {
                banners(inThread: false)
            } else {
                // Says it scrolls: the indicator stays and flashes on arrival,
                // and a hairline closes the half so a cut line reads as more.
                ScrollView { banners(inThread: false).padding(.bottom, 8) }
                    .scrollBounceBehavior(.basedOnSize)
                    .scrollIndicators(.visible)
                    .scrollIndicatorsFlash(onAppear: true)
                    .frame(height: cap)
                    .overlay(alignment: .bottom) { Rectangle().fill(Color.border).frame(height: 1) }
                    .accessibilityIdentifier("conversation.banners")
            }
        }
        .background(alignment: .top) {
            banners(inThread: false)
                .fixedSize(horizontal: false, vertical: true)
                .hidden()
                .accessibilityHidden(true)
                .onGeometryChange(for: CGFloat.self, of: { $0.size.height }) { bannersHeight = $0 }
        }
    }

    /// Held at the bottom: brought back to the last message, then again
    /// once a running animation (the keyboard's, a trait change's) is over,
    /// as a scroll asked during it may be dropped.
    private func repinIfPinned(_ proxy: ScrollViewProxy) {
        guard pinned, scrollTarget == nil, let last = model.items.last?.rowKey else { return }
        proxy.scrollTo(last, anchor: .bottom)
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.4) {
            guard scrollTarget == nil, model.items.last?.rowKey == last else { return }
            proxy.scrollTo(last, anchor: .bottom)
        }
    }

    /// An exclusion, then key changed or not verified, then the
    /// invitation, then a notice: those of one place (`scrollsWithThread`).
    private func banners(inThread: Bool) -> some View {
        VStack(spacing: 0) {
            if let title = model.excludedTitle(bundle: .strings(for: locale), locale: locale),
               shows(.excluded, inThread: inThread) {
                Banner(kind: .danger, verbatim: title,
                       message: "Its messages are no longer delivered, and yours can no longer reach it.")
                    .padding(.horizontal, 16).padding(.top, 8)
                    .accessibilityIdentifier("conversation.excluded")
            }
            if model.keyChanged {
                if shows(.keyChanged, inThread: inThread) {
                    Banner(kind: .danger, title: "\(model.name)'s key changed.",
                           message: "Compare your safety code again.")
                        .padding(.horizontal, 16).padding(.top, 8)
                }
            } else if model.showsUnverified, shows(.unverified, inThread: inThread) {
                Banner(kind: .warning, title: "\(model.name) is not verified.",
                       message: "Compare your safety code before sending anything sensitive.",
                       action: .init(label: "Verify now", hint: "Opens the safety code.") { verifying = true })
                    .padding(.horizontal, 16).padding(.top, 8)
                    .accessibilityIdentifier("conversation.unverified")
            }
            if model.showsPendingInvite {
                if shows(.pendingInvite, inThread: inThread) {
                    pendingInviteBanner.padding(.horizontal, 16).padding(.top, 8)
                }
            } else if model.showsNoInvitation, shows(.noInvitation, inThread: inThread) {
                noInvitationBanner.padding(.horizontal, 16).padding(.top, 8)
            }
            if let notice = model.notice, shows(.notice, inThread: inThread) {
                noticeBanner(notice).padding(.horizontal, 16).padding(.top, 8)
            }
        }
    }

    private var messages: some View {
        ScrollViewReader { proxy in
            ScrollView {
                let shown = ConversationModel.metaShown(model.items,
                                                        accessibilitySize: dynamicTypeSize.isAccessibilitySize)
                // One stack, no spacing of its own: from the last banner to
                // the first day label, the same gap as when pinned.
                VStack(spacing: 0) {
                    // The same banners and actions, above the oldest message: the
                    // thread opens at its bottom, and they scroll away with it.
                    if Self.bannersScroll(dynamicTypeSize) {
                        banners(inThread: true)
                        if model.loaded, model.items.isEmpty {
                            EmptyConversation(name: model.name).padding(.top, Space.section)
                        }
                    }
                    LazyVStack(spacing: 8) {
                        ForEach(groupedByDay, id: \.day) { group in
                            Text(verbatim: DayLabel.text(for: group.day))
                                .font(BarkingFont.mono(.caption2, size: 11)).foregroundStyle(Color.fgSoft)
                                .padding(.top, 8)
                            // By `rowKey`: my album's core row takes over its local
                            // row in place.
                            ForEach(group.items, id: \.rowKey) { item in
                                row(item, showsMeta: shown.contains(item.id))
                                    .id(item.rowKey)
                                    // A cancelled message leaves (§6.3); at once under Reduce Motion.
                                    .transition(.asymmetric(insertion: .identity,
                                                            removal: .opacity.combined(with: .scale(scale: 0.98, anchor: .trailing))))
                            }
                        }
                    }
                    .padding(16)
                    .animation(Motion.gated(Motion.enter, reduceMotion: reduceMotion), value: model.items.map(\.rowKey))
                }
            }
            .accessibilityIdentifier("conversation.thread")
            // Held at the bottom: it opens there, and the keyboard or a
            // new bubble keeps the last message in view without a jump.
            .defaultScrollAnchor(.bottom)
            .defaultScrollAnchor(.bottom, for: .sizeChanges)
            .onScrollGeometryChange(for: Bool.self) { g in
                g.visibleRect.maxY >= g.contentSize.height - Self.bottomSlack
            } action: { _, bottom in
                atBottom = bottom
            }
            // Held at the bottom or not, from the reader's own scrolls once
            // they come to rest. Not read at the shrink: on iOS 26 the
            // keyboard's first shrink already left the last message out of
            // view before any action ran, so "was it at the bottom" said no
            // and the last message stayed under the keyboard (ChatUITests).
            .onScrollPhaseChange { old, new, context in
                guard new == .idle, old == .interacting || old == .decelerating else { return }
                let g = context.geometry
                pinned = g.visibleRect.maxY >= g.contentSize.height - Self.bottomSlack
            }
            // The view shrinking (the keyboard, banners above) while held at
            // the bottom: brought back to the last message. On iOS 26 the
            // anchor alone left it under the keyboard once banners took room
            // above.
            .onScrollGeometryChange(for: CGFloat.self) { g in
                g.containerSize.height
            } action: { old, new in
                guard new < old else { return }
                repinIfPinned(proxy)
            }
            // Light ↔ dark or a text size change while held at the bottom:
            // the lazy stack measures its rows again and the anchor alone
            // left the last bubble under the composer.
            .onChange(of: colorScheme) { _, _ in repinIfPinned(proxy) }
            .onChange(of: dynamicTypeSize) { _, _ in repinIfPinned(proxy) }
            // A message I send while reading higher up: brought into
            // view. At the bottom the anchor already shows it, and a
            // received message never moves what I am reading.
            .onChange(of: model.items.last?.rowKey) { _, id in
                guard let id, scrollTarget == nil, !atBottom,
                      model.items.last?.outgoing == true else { return }
                pinned = true
                withAnimation(Motion.gated(Motion.enter, reduceMotion: reduceMotion)) {
                    proxy.scrollTo(id, anchor: .bottom)
                }
            }
            .onChange(of: scrollTarget) { _, id in
                guard let id else { return }
                pinned = model.items.last?.id == id
                proxy.scrollTo(model.rowKey(of: id), anchor: .center)
                // Done: new messages scroll into view again.
                scrollTarget = nil
            }
        }
    }

    /// The sheets, the delete confirmation and the toolbar.
    private func presentations(_ view: some View) -> some View {
        view
            .photoSources(picking: $pickingPhotos, selection: $pickedPhotos,
                          remaining: preview?.remaining ?? SendPreviewModel.maxItems,
                          capturing: $capturing, cameraDenied: $cameraDenied,
                          cameraRestricted: $cameraRestricted) { captured($0) }
            .fileSources(picking: $pickingFile) { url in Task { await picked(url) } }
            .fileOpener(fileOpener)
            // However it goes (closed, sent, swiped away): what was not
            // handed to the sender is given up, and a pick still loading
            // finds the model closed. Not on the sheet's own disappearance:
            // SwiftUI rebuilds the cover's content once as it presents it.
            .fullScreenCover(isPresented: previewShown, onDismiss: closePreview) {
                if let preview {
                    SendPreviewSheet(preview: preview, model: model, onClose: closePreview,
                                     onSend: { model.sendAlbum(preview) }) {
                        withTransaction(Motion.cover(reduceMotion: reduceMotion)) { self.preview = nil }
                    }
                }
            }
            .fullScreenCover(item: $viewing) { viewer in
                PhotoViewer(model: viewer, fades: reduceMotion, onClose: closeViewer,
                            share: { ExportedPhoto(source: URL(fileURLWithPath: $0.path), mime: $0.mime, date: viewer.date) },
                            onSave: { await PhotoSaver.save(fileAt: URL(fileURLWithPath: $0.path), mime: $0.mime) },
                            onReply: {
                                closeViewer(animated: !reduceMotion)
                                model.startReply(viewer.messageId)
                            },
                            onPlay: { play(path: $0.path, mime: $0.mime, messageId: $0.messageId) }) {
                    viewerDetails(viewer)
                }
            }
            .onChange(of: pickedPhotos) { _, items in
                guard !items.isEmpty else { return }
                pickedPhotos = []
                Task { await picked(items) }
            }
            .sheet(isPresented: $verifying) {
                NavigationStack {
                    SafetyCodeView(core: core, contact: model.contact)
                        .toolbar {
                            ToolbarItem(placement: .cancellationAction) { Button("Close") { verifying = false } }
                        }
                }
                .presentationBackground(Color.surface)
            }
            .sheet(item: $sheetOf) { target in
                MessageSheet(core: core, messageId: target.id, contact: model.contact, contactName: model.name,
                             gif: sheetGif(target.id)) {
                    model.showDeleted($0)
                }
            }
            .sheet(isPresented: $showsMyCode) { myCode }
            .sheet(item: $reactingTo) { target in
                EmojiPicker { emoji in react(emoji, on: target.id) }
            }
            .sheet(item: $gifSheet, onDismiss: gifSheetClosed) { sheet in
                gifSheetView(sheet)
            }
            .confirmationDialog(Text(verbatim: confirmation?.title(otherDevices: confirmingDevices) ?? ""),
                                isPresented: confirmingShown,
                                titleVisibility: .visible, presenting: confirming) { item in
                Button(DeleteConfirmation(item).button, role: .destructive) {
                    Task { await model.delete(item.id, shown: item.delivery) }
                }
                Button("Keep", role: .cancel) {}
            } message: { item in
                Text(verbatim: DeleteConfirmation(item).message(name: model.name))
            }
            // The message went meanwhile (deleted elsewhere): nothing to confirm (§9).
            .onChange(of: model.items.map(\.id)) { _, ids in
                if let c = confirming, !ids.contains(c.id) { confirming = nil }
                // Deleted or erased (an ephemeral) while open: nothing left to show.
                if let shown = viewing?.messageId, !ids.contains(shown) { closeViewer(animated: false) }
                // A video playing closes from `playVideo`'s watch: this view is
                // not updated under the player.
            }
            .toolbar {
                ToolbarItem(placement: .principal) {
                    ChatHeader(core: core, model: model)
                }
            }
            .toolbar(.hidden, for: .tabBar)
    }

    /// Appearing, leaving, the scene phase, the lock and the draft.
    private func lifecycle(_ view: some View) -> some View {
        view
            .onChange(of: locale, initial: true) { _, new in model.language = (Bundle.strings(for: new), new) }
            .onAppear {
                syncLoop?.conversationOpen = true
                prepareRecorder()
            }
            // A voice refused while this screen shows: it comes back here,
            // whichever screen sent it (final review I1).
            .onChange(of: voiceDrafts.refusals) { recorder?.restoreDraft() }
            .onDisappear {
                // One of its own covers is not leaving the conversation: the
                // delay, the reply and the changes go on (iOS 26 does not call
                // this under a cover; earlier systems did). The 15 s syncs
                // stop either way: `onAppear` turns them on again, and a
                // conversation popped under its cover must not keep them.
                model.onDisappear(underCover: presentsCover)
                // Gone (popped, even under one of its covers, another tab,
                // the tabs gone at a wipe): a recording stops into a review
                // draft, the microphone and the idle timer let go. iOS 26
                // does not call this under a cover. The background is the
                // model's own (`RecordingStop`).
                recorder?.leave()
                syncLoop?.conversationOpen = false
                draftSave?.cancel()
                Task { await model.saveDraft() }
            }
            .onChange(of: phase) { _, new in
                if new == .background { Task { await model.saveDraft() } }
            }
            // Ephemerals: erased when due and seen only while active and unlocked.
            .onChange(of: phase, initial: true) { _, new in
                Task { await model.phaseChanged(active: new == .active) }
            }
            .onChange(of: lock?.covered ?? false, initial: true) { _, covered in model.covered = covered }
            .onChange(of: model.draft) {
                draftSave?.cancel()
                draftSave = Task {
                    try? await Task.sleep(for: .seconds(2))
                    guard !Task.isCancelled else { return }
                    await model.saveDraft()
                }
            }
            .task {
                await model.onAppear()
                // The first not delivered message, if it is still there.
                if let focus, model.items.contains(where: { $0.id == focus }) { scrollTarget = focus }
                gifLoads.onTurnedOff = { Task { await refreshGifs() } }
                await refreshGifs()
                // The model's own loop: it goes on under the covers this view
                // presents, when SwiftUI has ended this task.
                await model.observeChanges()
            }
            // GIFs turned on or off, auto-play changed (here or in the sheet).
            .onChange(of: [gifs.enabled, gifs.autoLoad, gifs.clipSound]) { syncGifs() }
            .onChange(of: model.items.compactMap(\.gif)) { gifLoads.pinHint(gifItems) }
            // Low Data Mode on or off, or the path known at last.
            .onReceive(NotificationCenter.default.publisher(for: GifNetworkPath.changed)) { _ in
                gifLoads.pathChanged()
            }
    }

    /// Makes the recorder once, then brings back this contact's voice
    /// draft, if one was left (leaving, a call, a kill).
    private func prepareRecorder() {
        if recorder == nil, let audioFocus {
            let conversation = model
            recorder = .make(contact: conversation.contact, focus: audioFocus, drafts: voiceDrafts) { draft in
                await conversation.sendVoice(draft)
            }
        }
        recorder?.restoreDraft()
    }

    /// The field's media icon: the media sheet on its last tab, on or off; a tab
    /// whose provider is off shows its warning in place of the grid (spec
    /// §9.2, §9.3). Nothing before the core named its provider.
    private func openMedia() {
        Task {
            await gifs.refresh()
            syncGifs()
            guard gifs.provider != nil, gifSheet == nil else { return }
            warningFor = nil
            gifSheet = .picker
        }
    }

    /// The "+" menu's camera row: the camera once allowed, the system's
    /// question the first time, Settings once refused, a plain notice when
    /// restricted (plan Decisions). Its access is read here, once per tap,
    /// never per render (#134).
    private func openCamera() {
        switch CameraAccess.current() {
        case .allowed:
            capturing = true
        case .ask:
            Task {
                if await AVCaptureDevice.requestAccess(for: .video) { capturing = true }
            }
        case .denied:
            cameraDenied = true
        case .restricted:
            cameraRestricted = true
        case .unavailable:
            break
        }
    }

    /// The photos and videos picked, copied into the preparation folder in
    /// the order tapped. One the system could not hand over is left out and
    /// said: in the sheet when others came, in the banner when none did.
    private func picked(_ items: [PhotosPickerItem]) async {
        let (files, failed) = await PickedMedia.load(items)
        guard !files.isEmpty else {
            if failed > 0 { model.photosNotLoaded() }
            return
        }
        // The picker may still be going away: a cover presented meanwhile
        // gets no safe area and is built twice (as the camera's hand-off).
        await PresentedScreens.settled()
        // Left meanwhile: no sheet will show them, so nothing is prepared.
        guard model.visible else {
            for file in files { AttachmentSender.removePickedCopy(.file(file.url)) }
            return
        }
        toPreview {
            $0.add(files)
            if failed > 0 { $0.someNotLoaded = true }
        }
    }

    /// The camera's photo or movie goes to the preview sheet as a picked
    /// one does; a movie that could not be kept is said.
    private func captured(_ result: CameraResult) {
        switch result {
        case .photo(let image, let metadata): toPreview { $0.add(camera: image, metadata: metadata) }
        case .movie(let url): toPreview { $0.add(movie: url) }
        case .movieNotKept: model.cameraVideoNotKept()
        }
    }

    /// A picked document goes alone to a preview sheet of its own; the
    /// send is the album's.
    private func picked(_ document: URL) async {
        // The system picker may still be going away: a cover presented
        // meanwhile gets no safe area and is built twice (as a photo pick).
        await PresentedScreens.settled()
        // Left meanwhile: no sheet will show it. Nothing to give up: the
        // document is read in place and not copied yet.
        guard model.visible else { return }
        // Safe: the "+" menu that opened the picker is the composer's, under
        // the cover, so no preview sheet is up here; one would be closed
        // empty-handed only if a pick raced a cover, and its items are then
        // given up as a closed sheet's are.
        closePreview()
        let preview = SendPreviewModel(sender: sender)
        preview.add(document: document)
        show(preview)
    }

    /// Adds to the preview sheet, made when none is up.
    private func toPreview(_ add: (SendPreviewModel) -> Void) {
        let preview = self.preview ?? SendPreviewModel(sender: sender)
        add(preview)
        show(preview)
    }

    /// The preview sheet goes up: sliding, or under Reduce Motion at once,
    /// its content fading in (C#18), as the viewer does.
    private func show(_ preview: SendPreviewModel) {
        guard self.preview !== preview else { return }
        withTransaction(Motion.cover(reduceMotion: reduceMotion)) { self.preview = preview }
    }

    /// A full-screen cover of this conversation is up, or going up: the
    /// preview sheet, the camera, the viewer, a video's player, or a file's
    /// Quick Look or share sheet.
    private var presentsCover: Bool {
        Self.presentsCover(preview: preview != nil, viewing: viewing != nil, capturing: capturing,
                           playing: playing != nil, opening: fileOpener.preview != nil || fileOpener.share != nil)
    }

    /// The player counts (pre-flight F3), and so do Quick Look and the
    /// share sheet (partie F, P15): presented over this view, they can make
    /// it disappear, and leaving would drop the delay and the changes that
    /// close them when their ephemeral is erased.
    static func presentsCover(preview: Bool, viewing: Bool, capturing: Bool, playing: Bool,
                              opening: Bool) -> Bool {
        preview || viewing || capturing || playing || opening
    }

    private var previewShown: Binding<Bool> {
        Binding(get: { preview != nil }, set: { if !$0 { closePreview() } })
    }

    /// Closed without sending: its photos are given up. The sheet goes
    /// down, or under Reduce Motion at once once it has faded out.
    private func closePreview() {
        preview?.discardAll()
        withTransaction(Motion.cover(reduceMotion: reduceMotion)) { preview = nil }
    }

    /// The GIF messages, in the conversation's order.
    private var gifItems: [(id: Int64, media: MediaInfo)] {
        model.items.compactMap { item in item.gif.map { (item.id, $0) } }
    }

    /// The bubbles follow the settings the core holds.
    private func syncGifs() {
        gifLoads.configure(enabled: gifs.enabled, autoLoad: gifs.autoLoad, clipSound: gifs.clipSound,
                           provider: gifs.provider)
        gifLoads.pinHint(gifItems)
    }

    private func refreshGifs() async {
        await gifs.refresh()
        syncGifs()
    }

    /// A tap on a GIF bubble (spec GIF §7): off, the warning, the only way
    /// to turn GIFs on; loaded, the message; otherwise load or retry.
    private func gifTapped(_ item: ConversationModel.Item) {
        switch gifLoads.state(item.id) {
        case .off?:
            Task {
                await refreshGifs()
                guard gifs.provider != nil, gifSheet == nil else { return }
                // Turned on meanwhile (another device): this one loads.
                if gifs.enabled {
                    gifLoads.load(item.id)
                } else {
                    warningFor = item.id
                    gifSheet = .warning
                }
            }
        case .loaded?:
            if !item.local { sheetOf = SheetTarget(id: item.id) }
        default:
            gifLoads.load(item.id)
        }
    }

    @ViewBuilder private func gifSheetView(_ sheet: GifSheet) -> some View {
        if let provider = gifs.provider {
            switch sheet {
            case .warning:
                ProviderWarningSheet(provider: provider, linkedDevices: gifs.linkedDevices, updated: gifs.updated) {
                    enabling = Task { (try? await gifs.enable()) != nil }
                }
            case .picker:
                MediaPickerView(core: core, linkedDevices: gifs.linkedDevices, updated: gifs.updated) { media in
                    await model.sendGif(media)
                }
            case .settings:
                NavigationStack {
                    MediaSettingsView(core: core, model: gifs)
                        .toolbar {
                            ToolbarItem(placement: .cancellationAction) {
                                Button("Close") { gifSheet = nil }.accessibilityIdentifier("mediaSettings.close")
                            }
                        }
                }
                .presentationBackground(Color.surface)
            }
        }
    }

    /// After a GIF sheet: the bubbles follow what the core now holds (a
    /// provider turned on from a tab of the media sheet too). After the
    /// warning of a bubble, once "Use Klipy" was stored: the media tapped
    /// loads. A dismissal without it (Not now, a swipe) opens nothing.
    private func gifSheetClosed() {
        let target = warningFor
        warningFor = nil
        guard let enabling else {
            Task { await refreshGifs() }
            return
        }
        self.enabling = nil
        Task {
            if await enabling.value {
                syncGifs()
                if let target { gifLoads.load(target) }
            } else {
                model.gifsNotSaved()
            }
        }
    }

    private var confirmation: DeleteConfirmation? {
        confirming.map(DeleteConfirmation.init)
    }

    private var confirmingShown: Binding<Bool> {
        Binding(get: { confirming != nil }, set: { if !$0 { confirming = nil } })
    }

    /// The contact has not accepted my invitation (invitations/rescue
    /// §11.1): what that means for my messages, and "Resend". Before the
    /// 24 h between two invitations, the action is off and says when it
    /// opens, in words. Redrawn each minute, so the hours keep up.
    private var pendingInviteBanner: some View {
        TimelineView(.everyMinute) { _ in
            let strings = Bundle.strings(for: locale)
            let countdown = model.hoursUntilResend.map { String(localized: "\($0) h", bundle: strings, locale: locale) }
            Banner(kind: .info, verbatim: model.pendingInviteTitle(bundle: strings, locale: locale),
                   message: "Your messages will reach them once it’s accepted.",
                   // Not for a card too large: every resend would be refused.
                   action: model.offersResend ? .init(label: "Resend",
                                 hint: countdown.map { "Resend possible in \($0)" } ?? "Resend the invitation",
                                 enabled: countdown == nil) {
                       Task { await model.resendInvite() }
                   } : nil)
        }
        .accessibilityIdentifier("conversation.pendingInvite")
    }

    /// No invitation recorded (its send failed at the add) and nothing from
    /// the contact (R39): my messages cannot reach them, and "Resend" sends
    /// it. Once recorded, the pending banner takes over.
    private var noInvitationBanner: some View {
        let strings = Bundle.strings(for: locale)
        return Banner(kind: .info, verbatim: model.noInvitationTitle(bundle: strings, locale: locale),
                      message: "Send it again so your messages can reach them.",
                      action: model.offersResend ? .init(label: "Resend", hint: "Resend the invitation") {
                          Task { await model.resendInvite() }
                      } : nil)
            .accessibilityIdentifier("conversation.noInvitation")
    }

    /// My code, for the contact to scan when my card no longer fits in an
    /// invitation (as on the contact page).
    private var myCode: some View {
        NavigationStack {
            ScrollView { MyCodeView(core: core).padding(Space.gutter) }
                .background(Color.surface)
                .navigationTitle(Text("My code"))
                .navigationBarTitleDisplayMode(.inline)
                .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close") { showsMyCode = false } } }
        }
        .presentationBackground(Color.surface)
    }

    @ViewBuilder private func noticeBanner(_ notice: ConversationModel.Notice) -> some View {
        switch notice {
        case .deleted(let message): Banner(kind: .info, title: message.key)
        case .inviteTooLarge:
            // One way on, as on the contact page: my code (R37).
            Banner(kind: .info, title: "Your card is too large for an invitation",
                   message: "Show them your code instead.",
                   action: .init(label: "Show my code", hint: "Opens your code.") { showsMyCode = true })
                .accessibilityIdentifier("conversation.inviteTooLarge")
        case .deleteFailed, .noReachableDevice, .staleCard, .reactionTooMany, .reactionFailed, .reactionResendFailed,
             .contactRemoved, .inviteFailed, .notPrepared, .photosNotLoaded:
            Banner(kind: .warning, verbatim: notice.text(bundle: .strings(for: locale), locale: locale))
        }
    }

    private struct DayGroup { let day: Date; let items: [ConversationModel.Item] }

    private var groupedByDay: [DayGroup] {
        let cal = Calendar.current
        let groups = Dictionary(grouping: model.items) { cal.startOfDay(for: $0.at) }
        return groups.keys.sorted().map { DayGroup(day: $0, items: groups[$0] ?? []) }
    }

    /// A bubble and, 4 pt under it, its time and state on the background.
    /// While its deletion runs: dimmed, a spinner in place of the line (§9).
    @ViewBuilder private func row(_ item: ConversationModel.Item, showsMeta: Bool) -> some View {
        let deleting = model.deleting.contains(item.id)
        let side: HorizontalAlignment = item.outgoing ? .trailing : .leading
        VStack(alignment: side, spacing: 4) {
            bubble(item)
            if gifLoads.hintAnchor == item.id {
                Button { gifSheet = .settings } label: {
                    Text("Load automatically ›").font(BarkingFont.sans(.footnote, size: 13, weight: .semibold))
                        .foregroundStyle(Color.accent)
                        .frame(minHeight: 44)
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("media.autoPlayHint")
                .bubbleRow(outgoing: item.outgoing)
            }
            if !item.reactions.isEmpty {
                ReactionChips(chips: item.reactions, outgoing: item.outgoing, myState: item.myReactionState) { react($0, on: item.id) }
                    .disabled(deleting)
                    .bubbleRow(outgoing: item.outgoing)
            }
            if deleting {
                ProgressView().controlSize(.mini)
                    .frame(maxWidth: .infinity, alignment: Alignment(horizontal: side, vertical: .center))
            } else if showsMeta {
                BubbleMeta(state: item.state, at: item.at, alignment: side,
                           retry: item.state == .notDelivered ? { retry(item.id) } : nil,
                           awaitingAcceptance: model.awaitingAcceptance)
            }
            // Not grouped with the time: each ephemeral says how long it has left.
            if !deleting, item.ttl != nil {
                EphemeralCountdown(remaining: { item.remaining(at: $0) ?? 0 }, alignment: side)
            }
        }
        .opacity(deleting ? 0.5 : 1)
        .onAppear { model.bubbleAppeared(item.id) }
        .onDisappear { model.bubbleDisappeared(item.id) }
    }

    /// One VoiceOver element (§8): the text, the state as its value, the
    /// actions by name. A tap opens the message; a long press its menu; a
    /// swipe to the right answers it.
    private func bubble(_ item: ConversationModel.Item) -> some View {
        let failed = item.state == .notDelivered
        // My latest reaction did not leave: offered even without a chip (a removal).
        let resendable = item.myReactionState == .notDelivered
        // Still being sent: the core has no row to open or delete yet.
        let saved = !item.local
        // Not for a local row (not in the core yet) or a placeholder (§5.6).
        let acts = item.canReplyOrReact
        let strings = Bundle.strings(for: locale)
        let gifState = gifLoads.state(item.id)
        // A lone voice is read and driven as a voice, a lone file as a file;
        // any other album as an album.
        let voice = voiceParts(item, strings: strings)
        let file = voice == nil ? fileParts(item, strings: strings) : nil
        // An album's own taps open its photos or run its transfer: never the sheet.
        let album = voice == nil && file == nil ? albumParts(item) : nil
        let hint: Text = voice.map { parts in parts.hint.map { Text($0) } ?? Text(verbatim: "") }
            ?? file.map { parts in Text(verbatim: parts.hint ?? "") }
            ?? bubbleHint(item, gif: gifState, saved: saved, album: album)
        let identifier: String = item.gif != nil ? MediaBubble.identifier(gifState)
            : voice.map { VoiceBubble.identifier($0.content) }
            ?? file.map { FileBubble.identifier($0.content) }
            ?? album.map { AlbumBubble.identifier($0.phase) } ?? ""
        let doubleTap: (() -> Void)? = voice.map { parts in { if let action = parts.doubleTap { voiceAction(item, parts, action) } } }
            ?? file.map { parts in { if let action = parts.doubleTap { fileAction(item, action) } } }
            ?? album.map { parts in { if let tap = parts.doubleTap { albumDoubleTap(item, tap) } } }
        return bubbleContent(item, strings: strings)
            .onTapGesture {
                if saved, item.gif == nil, album == nil, voice == nil, file == nil { sheetOf = SheetTarget(id: item.id) }
            }
            // The current voice's waveform scrubs sideways: no swipe to reply
            // there (the menu's "Reply" stays).
            .swipeToReply(enabled: acts && voice?.current != true, outgoing: item.outgoing) {
                model.startReply(item.id)
            }
            .contextMenu {
                if acts {
                    emojiRow(item)
                    Button { model.startReply(item.id) } label: {
                        Label("Reply", systemImage: "arrowshape.turn.up.left")
                    }
                }
                if resendable {
                    Button { retryReaction(item.id) } label: {
                        Label("Resend reaction", systemImage: "arrow.clockwise")
                    }
                }
                if failed {
                    Button { retry(item.id) } label: { Label("Retry", systemImage: "arrow.clockwise") }
                }
                if item.canCopy {
                    Button { copy(item.text) } label: { Label("Copy", systemImage: "doc.on.doc") }
                }
                if saved {
                    Button { sheetOf = SheetTarget(id: item.id) } label: { Label("Details", systemImage: "info.circle") }
                    Divider()
                    // iOS draws a destructive menu row in its own red and ignores a
                    // tint: the design system allows it in system menus and dialogs.
                    Button(role: .destructive) { confirm(item) } label: { Label("Delete", systemImage: "trash") }
                }
            }
            .accessibilityElement(children: .combine)
            .accessibilityValue(Text(verbatim: spokenValue(item, gif: gifState, voice: voice, file: file,
                                                           strings: strings)))
            .accessibilityHint(hint)
            .accessibilityIdentifier(identifier)
            .albumDoubleTap(doubleTap)
            .voiceAdjustable(voice?.current == true ? { step in voiceAdjust(by: step) } : nil)
            .accessibilityActions {
                if let voice {
                    ForEach(Array(zip(voice.actions, voice.names)), id: \.1) { action, name in
                        Button(name) { voiceAction(item, voice, action) }
                    }
                }
                if let file {
                    ForEach(Array(zip(file.actions, file.names)), id: \.1) { action, name in
                        Button(name) { fileAction(item, action) }
                    }
                }
                if let album {
                    switch album.doubleTap {
                    case .open(let index)?: Button("Open") { openPhoto(item, index) }
                    case .play(let index)?: Button("Play") { playVideo(item, index) }
                    default: EmptyView()
                    }
                    ForEach(album.actions, id: \.self) { action in
                        Button(Self.albumActionName(action)) { albumAction(item, action) }
                    }
                }
                if acts {
                    Button("Reply") { model.startReply(item.id) }
                    Button("React") { reactingTo = SheetTarget(id: item.id) }
                }
                if let quote = item.quote, quote.id != nil, quote.excerpt != nil {
                    Button("Show original") { scrollTarget = model.jump(to: quote) }
                }
                if resendable { Button("Resend reaction") { retryReaction(item.id) } }
                if failed { Button("Retry") { retry(item.id) } }
                if item.canCopy { Button("Copy") { copy(item.text) } }
                if saved {
                    Button("Details") { sheetOf = SheetTarget(id: item.id) }
                    Button("Delete") { confirm(item) }
                }
            }
            // Seen once more than half of it is in the visible part of the list.
            .onScrollVisibilityChange(threshold: 0.5) { model.bubbleVisibility(item.id, shown: $0) }
            .bubbleRow(outgoing: item.outgoing)
    }

    /// The text bubble, or the media's, which loads only once on screen and
    /// lets its media go (and a clip its sound) when it leaves (spec GIF §7,
    /// spec §7.1).
    @ViewBuilder private func bubbleContent(_ item: ConversationModel.Item, strings: Bundle) -> some View {
        let quote = model.quoteLine(for: item, bundle: strings, locale: locale)
        let highlighted = model.highlighted == item.id
        let onQuote = { if let quote = item.quote { scrollTarget = model.jump(to: quote) } }
        if let phase = item.phase, !item.needsUpdate, item.gif == nil,
           let voice = VoiceBubble.lone(attachments: item.attachments, preparing: item.preparing) {
            VoiceBubble(info: voice.info, local: voice.local, messageId: item.id, contact: model.contact,
                        outgoing: item.outgoing, phase: phase, caption: item.text, quote: quote,
                        highlighted: highlighted, askOutcome: model.askOutcome(item.id), onQuote: onQuote,
                        onAction: { albumAction(item, $0) })
        } else if let phase = item.phase, !item.needsUpdate, item.gif == nil,
                  let lone = FileBubble.lone(attachments: item.attachments, preparing: item.preparing) {
            FileBubble(info: lone.info, local: lone.local, outgoing: item.outgoing, phase: phase, caption: item.text,
                       quote: quote, highlighted: highlighted, askOutcome: model.askOutcome(item.id),
                       openFailed: fileOpenFailed(item), onQuote: onQuote, onOpen: { openFile(item) },
                       onAction: { albumAction(item, $0) })
        } else if let phase = item.phase, !item.needsUpdate, item.gif == nil {
            AlbumBubble(items: item.attachments, preparing: item.preparing, caption: item.text,
                        outgoing: item.outgoing, phase: phase, quote: quote, highlighted: highlighted,
                        askOutcome: model.askOutcome(item.id), onQuote: onQuote,
                        onOpen: { openPhoto(item, $0) }, onPlay: { playVideo(item, $0) },
                        onAction: { albumAction(item, $0) })
        } else if let media = item.gif, !item.needsUpdate {
            MediaBubble(media: media, outgoing: item.outgoing, state: gifLoads.state(item.id),
                        providerName: gifs.provider?.name ?? "", quote: quote, highlighted: highlighted,
                        sounding: clipAudio?.sounding == item.id, autoSound: gifLoads.soundOnItsOwn(item.id),
                        onQuote: onQuote,
                        onSound: { on, explicit in
                            if on { clipAudio?.turnOn(item.id, explicit: explicit) } else { clipAudio?.turnOff(item.id) }
                        }) { gifTapped(item) }
                .onAppear { gifLoads.appeared(item.id, media: media) }
                .onDisappear {
                    gifLoads.disappeared(item.id)
                    clipAudio?.disappeared(item.id)
                }
        } else {
            Bubble(text: item.needsUpdate
                    ? String(localized: "This message needs a newer version of Barking.", bundle: strings, locale: locale)
                    : item.text,
                   outgoing: item.outgoing, quote: quote, placeholder: item.needsUpdate,
                   highlighted: highlighted, onQuote: onQuote)
        }
    }

    /// What the message sheet shows of a media message: what its bubble
    /// loaded, or that it is not loaded yet; nil for a text or a kind this
    /// version does not know.
    private func sheetGif(_ id: Int64) -> MessageMedia? {
        guard let media = model.items.first(where: { $0.id == id })?.gif, let kind = MediaKind(info: media)
        else { return nil }
        return gifLoads.state(id)?.data.map { MessageMedia.loaded(kind, $0, ratio: MediaBubble.ratio(media)) }
            ?? .notLoaded(kind)
    }

    /// What a double-tap does: a GIF's own hint until it is loaded, then
    /// the message's, as any bubble. An album's by its state (pre-flight
    /// F20): its tap never opens the details.
    private func bubbleHint(_ item: ConversationModel.Item, gif: MediaLoad?, saved: Bool,
                            album: AlbumParts?) -> Text {
        if let album { return album.doubleTap.map { Text($0.hint) } ?? Text(verbatim: "") }
        if let media = item.gif, let hint = MediaBubble.hintKey(gif, kind: MediaKind(info: media), now: .now) {
            return Text(hint)
        }
        if item.gif != nil, gif?.media == nil { return Text(verbatim: "") }
        return saved ? Text("Opens the message details.") : Text(verbatim: "")
    }

    /// The bubble's value: a media's caption first (what is shown), then the
    /// time and state as for any bubble.
    private func spokenValue(_ item: ConversationModel.Item, gif: MediaLoad?, voice: VoiceParts?,
                             file: FileParts?, strings: Bundle) -> String {
        let base = Self.spoken(item, awaitingAcceptance: model.awaitingAcceptance, now: .now, bundle: strings,
                               locale: locale)
        // A voice: its playback or transfer, its caption, then the time and state.
        if let voice { return [voice.value, item.text, base].filter { !$0.isEmpty }.joined(separator: ", ") }
        // A file, the same way.
        if let file { return [file.value, item.text, base].filter { !$0.isEmpty }.joined(separator: ", ") }
        if let album = Self.spokenAlbum(item, bundle: strings, locale: locale) { return "\(album), \(base)" }
        guard let media = item.gif,
              let caption = MediaBubble.caption(gif, kind: MediaKind(info: media),
                                                providerName: gifs.provider?.name ?? "", now: .now,
                                                bundle: strings, locale: locale)
        else { return base }
        return "\(caption), \(base)"
    }

    // MARK: Albums (spec partie C)

    /// What the row's album offers VoiceOver; nil for a message without one.
    private struct AlbumParts: Equatable {
        let phase: AlbumPhase
        let doubleTap: AlbumBubble.DoubleTap?
        let actions: [AlbumAction]
    }

    private func albumParts(_ item: ConversationModel.Item) -> AlbumParts? {
        guard let phase = item.phase, !item.needsUpdate, item.gif == nil else { return nil }
        let outcome = model.askOutcome(item.id)
        return AlbumParts(
            phase: phase,
            doubleTap: AlbumBubble.doubleTap(items: item.attachments, preparing: item.preparing, phase: phase,
                                             askOutcome: outcome),
            actions: AlbumBubble.actions(phase, askOutcome: outcome, queued: AlbumPhase.queued(item.attachments)))
    }

    /// What VoiceOver says of an album first (`AlbumPhase.spoken`); nil for
    /// a message without one.
    static func spokenAlbum(_ item: ConversationModel.Item, bundle: Bundle = .main,
                            locale: Locale = .current) -> String? {
        guard let phase = item.phase, !item.needsUpdate, item.gif == nil else { return nil }
        if let preparing = item.preparing {
            // Not in the core yet: its items (one video with its duration
            // and estimated size, as a received one; photos and videos
            // together, their mix, as `AlbumPhase.spoken` says it; no total,
            // unknown until prepared), their preparation (a video's
            // progress), and the caption.
            var parts = [item.attachmentText(caption: "", bundle: bundle, locale: locale)]
            if preparing.count == 1, let only = preparing.first, only.kind == .video {
                parts.append(only.durationMs.map { DurationText.spoken(ms: $0, locale: locale) })
                parts.append(only.estimatedBytes.map {
                    String(localized: "about \(ByteText.spoken($0, bundle: bundle, locale: locale))",
                           bundle: bundle, locale: locale)
                })
            }
            let mixed = Set(preparing.map(\.kind)).count > 1
            if mixed {
                parts.append(contentsOf: AlbumPhase.mix(preparing.map(\.kind), bundle: bundle, locale: locale))
            }
            parts.append(AlbumPhase.state(phase, count: preparing.count, mixed: mixed,
                                          outgoing: true, bundle: bundle, locale: locale))
            parts.append(item.text)
            return parts.compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: ", ")
        }
        return AlbumPhase.spoken(item.attachments, phase: phase, caption: item.text, outgoing: item.outgoing,
                                 bundle: bundle, locale: locale)
    }

    // MARK: Voices (partie E)

    /// What the row's lone voice offers VoiceOver (`VoiceBubble.spoken`);
    /// nil for any other message. The bubble gives the label.
    private struct VoiceParts {
        let info: AttachmentInfo?
        let content: VoiceBubbleContent
        let current: Bool
        let playing: Bool
        let value: String
        let hint: LocalizedStringKey?
        let doubleTap: VoiceBubble.Action?
        let actions: [VoiceBubble.Action]
        let names: [String]
    }

    private func voiceParts(_ item: ConversationModel.Item, strings: Bundle) -> VoiceParts? {
        guard let phase = item.phase, !item.needsUpdate, item.gif == nil,
              let lone = VoiceBubble.lone(attachments: item.attachments, preparing: item.preparing)
        else { return nil }
        let key = VoiceBubble.key(lone.info, messageId: item.id)
        let content = VoiceBubble.content(info: lone.info, local: lone.local, phase: phase, player: player, key: key,
                                          outgoing: item.outgoing)
        let current = VoiceBubble.isCurrent(player: player, key: key)
        let playing = current && player?.playing == true
        let outcome = model.askOutcome(item.id)
        // The position only once paused: while playing the value is "playing",
        // and the row is not redrawn at every tick.
        let spoken = VoiceBubble.spoken(content: content, durationMs: nil, current: current, playing: playing,
                                        positionMs: current && !playing ? player?.positionMs ?? 0 : 0,
                                        rate: player?.rate ?? .normal, askOutcome: outcome, bundle: strings,
                                        locale: locale)
        // A play failure is said first, as the bubble shows it in its meta slot.
        let failure = VoiceBubble.playFailed(player: player, key: key)
            ? String(localized: "Couldn’t play this voice message", bundle: strings, locale: locale) : ""
        let value = [failure, spoken.value].filter { !$0.isEmpty }.joined(separator: ", ")
        return VoiceParts(info: lone.info, content: content, current: current, playing: playing, value: value, hint: VoiceBubble.hint(content, askOutcome: outcome),
                          doubleTap: VoiceBubble.defaultAction(content, askOutcome: outcome),
                          actions: VoiceBubble.actions(content, current: current, askOutcome: outcome),
                          names: spoken.actions)
    }

    private func voiceAction(_ item: ConversationModel.Item, _ parts: VoiceParts, _ action: VoiceBubble.Action) {
        switch action {
        case .toggle:
            guard let player, let info = parts.info,
                  let track = VoiceBubble.track(info: info, messageId: item.id, contact: model.contact,
                                                outgoing: item.outgoing)
            else { return }
            // Async: the player waits for the session (pre-flight F5).
            Task { await player.toggle(track) }
        case .speed: player?.cycleRate()
        case .album(let album): albumAction(item, album)
        }
    }

    // MARK: Files (partie F)

    /// What the row's lone file offers VoiceOver (`FileBubble.spoken`); nil
    /// for any other message. The bubble gives the label.
    private struct FileParts {
        let content: FileBubbleContent
        let value: String
        let hint: String?
        /// `.open` or an album action, never a cancel.
        let doubleTap: FileBubble.Action?
        let actions: [FileBubble.Action]
        let names: [String]
    }

    private func fileParts(_ item: ConversationModel.Item, strings: Bundle) -> FileParts? {
        guard let phase = item.phase, !item.needsUpdate, item.gif == nil,
              let lone = FileBubble.lone(attachments: item.attachments, preparing: item.preparing)
        else { return nil }
        let content = FileBubble.content(info: lone.info, local: lone.local, phase: phase)
        let outcome = model.askOutcome(item.id)
        let spoken = FileBubble.spoken(content: content, name: FileBubble.name(info: lone.info, local: lone.local),
                                       bytes: FileBubble.bytes(info: lone.info, local: lone.local),
                                       outgoing: item.outgoing,
                                       webContent: FileBubble.webContent(info: lone.info, local: lone.local),
                                       askOutcome: outcome, bundle: strings, locale: locale)
        // An open failure is said first, as the bubble shows it under the meta.
        let failure = fileOpenFailed(item)
            ? String(localized: "Couldn’t open this file", bundle: strings, locale: locale) : ""
        return FileParts(content: content,
                         value: [failure, spoken.value].filter { !$0.isEmpty }.joined(separator: ", "),
                         hint: spoken.hint, doubleTap: FileBubble.defaultAction(content, askOutcome: outcome),
                         actions: spoken.actions,
                         names: spoken.actions.map { FileBubble.actionName($0, bundle: strings, locale: locale) })
    }

    private func fileAction(_ item: ConversationModel.Item, _ action: FileBubble.Action) {
        switch action {
        case .open: openFile(item)
        case .album(let album): albumAction(item, album)
        }
    }

    /// Opens the row's lone file, once it is here: Quick Look, or the share
    /// sheet for web content (`FileType.isWeb`, as its icon says). It
    /// closes by itself when the message or the file goes.
    private func openFile(_ item: ConversationModel.Item) {
        guard let info = FileBubble.lone(attachments: item.attachments, preparing: item.preparing)?.info
        else { return }
        fileOpener.open(info, messageId: item.id)
        fileOpener.closeWhenGone(in: model)
    }

    /// The opener failed on this message's file: "Couldn’t open this file"
    /// in its meta slot only (P12, C#3).
    private func fileOpenFailed(_ item: ConversationModel.Item) -> Bool {
        guard let failed = fileOpener.failed,
              let info = FileBubble.lone(attachments: item.attachments, preparing: item.preparing)?.info
        else { return false }
        return failed == (item.id, info.index)
    }

    /// VoiceOver's swipe up or down on the current voice: ±5 s.
    private func voiceAdjust(by step: Int64) {
        guard let player, player.current != nil else { return }
        player.seek(toMs: VoiceBubble.adjusted(positionMs: player.positionMs, by: step, durationMs: player.loadedMs))
    }

    static func albumActionName(_ action: AlbumAction) -> LocalizedStringKey {
        switch action {
        case .download: "Download"
        case .cancel: "Cancel"
        case .retry: "Retry"
        case .askAgain: "Ask again"
        }
    }

    private func albumAction(_ item: ConversationModel.Item, _ action: AlbumAction) {
        Task {
            switch action {
            case .download: await model.download(item.id)
            case .cancel: await model.cancelTransfer(item.id)
            case .retry: await model.retryTransfer(item.id)
            case .askAgain: await model.askAgain(item.id)
            }
        }
    }

    private func albumDoubleTap(_ item: ConversationModel.Item, _ tap: AlbumBubble.DoubleTap) {
        switch tap {
        case .open(let index): openPhoto(item, index)
        case .play(let index): playVideo(item, index)
        case .download, .retry, .askAgain: if let action = tap.action { albumAction(item, action) }
        }
    }

    /// A video of the album, tapped (or its "Play" action): it plays full
    /// screen, from its complete file only (never a received head).
    private func playVideo(_ item: ConversationModel.Item, _ index: Int) {
        guard let phase = item.phase else { return }
        let cells = AlbumBubble.cells(items: item.attachments, preparing: item.preparing, phase: phase)
        guard cells.indices.contains(index), cells[index].plays, let path = cells[index].path else { return }
        play(path: path, mime: cells[index].mime, messageId: item.id)
    }

    /// The complete file at `path` (from a bubble or the viewer's page)
    /// plays full screen, over whatever is shown; one at a time.
    private func play(path: String, mime: String, messageId: Int64) {
        guard playing == nil, VideoPlayback.showing == nil else { return }
        playing = messageId
        VideoPlayback.present(url: URL(fileURLWithPath: path), mime: mime, messageId: messageId) {
            playing = nil
            // The viewer under it goes with it when its message is gone: the
            // covered view's `onChange` of the items may not have run.
            if let shown = viewing?.messageId, !model.items.map(\.id).contains(shown) {
                closeViewer(animated: false)
            }
        }
        // Deleted, or an ephemeral erased, while it plays: it closes.
        VideoPlayback.closeWhenGone(messageId: messageId, in: model) { $0.items.map(\.id) }
    }

    /// A photo of the album, tapped: the album full screen at that photo
    /// (spec partie H "Plein écran"). Under Reduce Motion the cover does
    /// not slide: the viewer fades in.
    private func openPhoto(_ item: ConversationModel.Item, _ index: Int) {
        guard !item.local else { return }
        let strings = Bundle.strings(for: locale)
        let sender = item.outgoing ? String(localized: "You", bundle: strings, locale: locale) : model.name
        let viewer = PhotoViewerModel(item: item, start: index, senderName: sender)
        guard !viewer.pages.isEmpty else { return }
        withTransaction(Motion.cover(reduceMotion: reduceMotion)) { viewing = viewer }
    }

    /// The viewer goes: sliding down, or at once once it has faded out.
    private func closeViewer(animated: Bool) {
        var transaction = Transaction()
        transaction.disablesAnimations = !animated
        withTransaction(transaction) { viewing = nil }
    }

    /// The viewer's "Details": the message sheet, over it.
    private func viewerDetails(_ viewer: PhotoViewerModel) -> some View {
        MessageSheet(core: core, messageId: viewer.messageId, contact: model.contact, contactName: model.name) {
            model.showDeleted($0)
        }
    }

    /// The row above the menu: the six frequent emoji and "+" (§5.6). One of
    /// mine shows selected; at 20 of mine, the others and "+" are off.
    @ViewBuilder private func emojiRow(_ item: ConversationModel.Item) -> some View {
        let mine = Set(item.reactions.filter(\.mine).map(\.emoji))
        let full = !model.canAdd(on: item.id)
        ControlGroup {
            ForEach(ConversationModel.frequentEmoji, id: \.self) { emoji in
                let chosen = mine.contains(emoji)
                Toggle(isOn: Binding(get: { chosen }, set: { _ in react(emoji, on: item.id) })) {
                    Text(verbatim: emoji)
                }
                .menuActionDismissBehavior(.enabled)
                .disabled(full && !chosen)
                .accessibilityHint(full && !chosen ? Text("20 reactions at most on a message.") : Text(verbatim: ""))
            }
        }
        .controlGroupStyle(.palette)
        // A menu row of its own: as a seventh item of the palette it sat past
        // the row's edge, where nobody finds it.
        Button { reactingTo = SheetTarget(id: item.id) } label: {
            Label("More emoji", systemImage: "face.smiling")
        }
        .disabled(full)
        .accessibilityHint(full ? Text("20 reactions at most on a message.") : Text(verbatim: ""))
    }

    private func react(_ emoji: String, on id: Int64) {
        Task { await model.toggle(emoji, on: id) }
    }

    /// The bubble's VoiceOver value (§7.1): the state sentence of a sent
    /// message, "Sent from another of your devices" without a record, the
    /// time of a received one or of my album not uploaded yet. An ephemeral adds how long it has left.
    /// `awaitingAcceptance`: On the network says "Awaiting acceptance", as
    /// the bubble's Large Content Viewer (invitations/rescue §10), then the
    /// bubble's time, which VoiceOver reads nowhere else.
    static func spoken(_ item: ConversationModel.Item, awaitingAcceptance: Bool = false, now: Date = .now,
                       bundle: Bundle = .main, locale: Locale = .current, timeZone: TimeZone = .current) -> String {
        let base: String
        if item.outgoing {
            if let d = item.delivery, d.state == .onNetwork, awaitingAcceptance {
                let word = d.state.wordString(awaitingAcceptance: true, bundle: bundle, locale: locale)
                let time = item.at.formatted(Date.FormatStyle(date: .omitted, time: .shortened, locale: locale,
                                                              timeZone: timeZone))
                base = "\(word), \(time)"
            } else if let d = item.delivery {
                let rescueSentAt = d.rescueSentAt.map { Date(timeIntervalSince1970: TimeInterval($0)) }
                base = d.state.spoken(d, rescueSentAt: rescueSentAt, bundle: bundle, locale: locale)
            } else if item.awaitsUpload {
                // The album's own state says where it is: the time, as under the bubble.
                base = item.at.formatted(Date.FormatStyle(date: .omitted, time: .shortened, locale: locale,
                                                          timeZone: timeZone))
            } else {
                base = BubbleMeta.sentElsewhere(bundle: bundle, locale: locale)
            }
        } else {
            base = item.at.formatted(date: .omitted, time: .shortened)
        }
        guard let left = item.remaining(at: now) else { return base }
        let label = spokenRemainingLabel(seconds: left, bundle: bundle, locale: locale)
        return base + String(localized: ", disappearing message, disappears in \(label)", bundle: bundle, locale: locale)
    }

    /// Opens the delete confirmation once my linked devices are counted.
    private func confirm(_ item: ConversationModel.Item) {
        Task {
            confirmingDevices = await model.otherDevices()
            confirming = item
        }
    }

    private func retryReaction(_ id: Int64) {
        Haptic.send.play()
        Task { await model.retryReaction(id) }
    }

    private func retry(_ id: Int64) {
        // The send haptic: a retry sends (§8); no new haptic.
        Haptic.send.play()
        Task { await model.retry(id) }
    }

    /// On this iPhone only: never to the Universal Clipboard.
    private func copy(_ text: String) {
        UIPasteboard.general.setItems([[UIPasteboard.typeAutomatic: text]], options: [.localOnly: true])
    }
}

/// A conversation without a message: who it is with, and that what is
/// written here is end-to-end encrypted. Not tappable: the composer below
/// is the action.
private struct EmptyConversation: View {
    let name: String

    var body: some View {
        VStack(spacing: Space.s2) {
            Image(systemName: "lock").font(.bSymbol(20, weight: .semibold, maximum: 30))
                .foregroundStyle(Color.fgSoft)
                .frame(width: 48, height: 48)
                .background(Color.wash, in: .circle)
                .accessibilityHidden(true)
            Text("No messages yet").font(BarkingFont.mono(.headline, size: 16, weight: .semibold))
                .foregroundStyle(Color.fg)
            Text("What you write to \(name) is end-to-end encrypted, post-quantum.")
                .font(.bBodySmall).foregroundStyle(Color.fgMuted)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.horizontal, Space.section)
        .frame(maxWidth: 320)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("conversation.empty")
    }
}

/// The conversation's title (U-20): one 44 pt button to the safety code,
/// the name over "○ not verified ›" or "✓ verified ›". `ChatTitle` keeps it
/// inside the bar at AX3; a long press shows it larger, as system bars do.
private struct ChatHeader: View {
    let core: CoreService
    let model: ConversationModel

    var body: some View {
        NavigationLink {
            SafetyCodeView(core: core, contact: model.contact)
        } label: {
            ChatTitle(name: model.name, fingerprint: model.contact, trust: model.trust)
                .contentShape(.rect)
        }
        .accessibilityShowsLargeContentViewer {
            Text(verbatim: model.name)
        }
        .accessibilityElement(children: .combine)
        .accessibilityHint(Text("Opens the safety code."))
        .accessibilityIdentifier("conversation.header")
    }
}

/// The "+" menu, the text field with its media icon, the byte counter and
/// the send button (spec partie H "Barre de saisie").
struct ComposerView: View {
    @Bindable var model: ConversationModel
    /// The media icon: the same whether media are on or off (spec §9.1).
    var onMedia: () -> Void = {}
    /// The "+" menu's Photos row.
    var onPhotos: () -> Void = {}
    /// The "+" menu's camera row; nil hides it (no camera).
    var onCamera: (() -> Void)?
    /// The "+" menu's File row.
    var onFile: () -> Void = {}
    /// The conversation's voice recording (partie E); nil: no microphone.
    var recorder: VoiceRecorderModel?
    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var dynamicType
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    @Environment(\.openURL) private var openURL
    /// VoiceOver goes to the stop once recording, to "Listen again" once
    /// stopped (plan Decisions "VoiceOver").
    @AccessibilityFocusState private var voiceFocus: VoiceComposerFocus?
    /// The row's height with the field, kept by the voice rows (B1).
    @State private var restingHeight: CGFloat = 0

    /// The field's capsule: its padding, which the media icon's 44 pt
    /// target overlaps instead of growing the field.
    private enum Field {
        static let horizontal: CGFloat = 16
        static let vertical: CGFloat = 12
        /// The icon's place in the line: a 44 pt target less the spill.
        static let icon: CGFloat = 20
        static let target: CGFloat = 44
    }

    /// A voice row is in the field's place.
    private var recording: Bool { recorder?.showsRow ?? false }

    var body: some View {
        VStack(alignment: .trailing, spacing: 4) {
            ComposerBanners(model: model)
            if let notice = recorder?.notice, !recording {
                Text(verbatim: notice.text(bundle: .strings(for: locale), locale: locale)).font(.footnote).foregroundStyle(Color.danger)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            if model.showsCounter, !recording {
                Text(verbatim: "\(model.byteCount) / \(ConversationModel.maxBytes)")
                    .font(BarkingFont.mono(.caption2, size: 11))
                    .foregroundStyle(model.byteCount > ConversationModel.maxBytes ? Color.danger : Color.fgSoft)
            }
            // The "+" and the right circle sit on the field's last line, as
            // the media icon does. While recording, a row of 44 pt takes the
            // place of the "+" and the field; the right circle stays put
            // (its identity too: the hold's gesture lives on it).
            HStack(alignment: .bottom, spacing: 8) {
                if let recorder, recording {
                    VoiceComposerRow(recorder: recorder, focus: $voiceFocus)
                        .transition(.opacity)
                } else {
                    AttachMenu(model: model, onPhotos: onPhotos, onCamera: onCamera, onFile: onFile)
                        .padding(.bottom, sideLift)
                        .transition(.opacity)
                    field.transition(.opacity)
                }
                ComposerTrailingControl(
                    mode: ComposerTrailing.mode(draftEmpty: model.draft.isEmpty,
                                                voiceAvailable: ComposerTrailing.voiceAvailable),
                    canSend: model.canSend,
                    recorder: recorder
                ) {
                    Haptic.send.play()
                    Task { await model.send() }
                }
                .padding(.bottom, recording ? 0 : sideLift)
                // Above the circle: hung from a line of no height at its top.
                .overlay(alignment: .top) {
                    Color.clear.frame(height: 0).overlay(alignment: .bottom) {
                        if recorder?.phase == .holding {
                            VoiceLockAffordance()
                                .fixedSize()
                                .padding(.bottom, 12)
                                .transition(.opacity)
                        }
                    }
                }
            }
            .barkingAnimation(Motion.feedback, value: recorder?.phase)
            // The voice rows keep the field's height (final review B1): a
            // composer a few points shorter grew the messages' view, and in
            // a short conversation the bottom anchor then slid the messages
            // under the composer until the field came back.
            .onGeometryChange(for: CGFloat.self, of: { $0.size.height }) { height in
                if !recording { restingHeight = height }
            }
            .frame(minHeight: recording ? restingHeight : nil, alignment: .bottom)
        }
        .padding(.horizontal, 16).padding(.vertical, 8)
        .background(Color.surfaceCard)
        .overlay(alignment: .top) { Rectangle().fill(Color.border).frame(height: 1) }
        // Above the microphone, over the messages, for 2 s.
        .overlay(alignment: .top) {
            Color.clear.frame(height: 0).overlay(alignment: .bottomTrailing) {
                if recorder?.hintShown == true {
                    VoiceHint()
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.horizontal, 16).padding(.bottom, 4)
                        .allowsHitTesting(false)
                        .transition(.opacity)
                }
            }
        }
        .barkingAnimation(Motion.feedback, value: recorder?.hintShown)
        .onChange(of: recorder?.hintShown ?? false) { _, shown in
            guard shown else { return }
            let bundle = Bundle.strings(for: locale)
            AccessibilityNotification.Announcement(String(localized: "Hold to record", bundle: bundle, locale: locale)).post()
        }
        .onChange(of: recorder?.phase) { _, now in
            guard voiceOver || UITestFlags.voiceOver else { return }
            // Only once the microphone is closed: nothing is read into it.
            if case .review = now { voiceFocus = .listen }
        }
        .alert(Text("Barking can’t use the microphone. Allow it in Settings."), isPresented: micDenied) {
            Button("Open Settings") {
                if let url = URL(string: UIApplication.openSettingsURLString) { openURL(url) }
            }
            Button("Cancel", role: .cancel) {}
        }
    }

    /// A press while the microphone is refused shows the alert.
    private var micDenied: Binding<Bool> {
        Binding(get: { recorder?.phase == .denied },
                set: { shown in if !shown { recorder?.deniedShown() } })
    }

    /// How far above the field's bottom a 44 pt control beside it sits so
    /// that it is centred on the last line, like the media icon: nothing
    /// while one line is about as tall as the control.
    private var sideLift: CGFloat {
        _ = dynamicType
        let line = UIFont.preferredFont(forTextStyle: .body).lineHeight
        return max(0, Field.vertical + line / 2 - Field.target / 2)
    }

    /// The text field and, inside its capsule at the trailing end, the
    /// media icon, on the last line as the field grows. The icon's 44 pt
    /// target spills over the capsule's padding (negative margins), so the
    /// field keeps its height.
    private var field: some View {
        let spill = (Field.target - Field.icon) / 2
        // The spacing is the spill: the target stops where the text does.
        // Centred on the last line: its height follows the text size (the
        // field's `body`), so at accessibility sizes the icon no longer sits
        // under the text. `dynamicType` re-reads it when the size changes.
        _ = dynamicType
        let line = UIFont.preferredFont(forTextStyle: .body).lineHeight
        let bottom = Field.vertical + max(0, (line - Field.icon) / 2)
        return HStack(alignment: .bottom, spacing: spill) {
            // Padded itself, so a tap anywhere left of the icon focuses it.
            TextField("Message", text: $model.draft, axis: .vertical)
                .lineLimit(1...5)
                .padding(.leading, Field.horizontal).padding(.vertical, Field.vertical)
            Button(action: onMedia) {
                Image(systemName: "face.smiling").font(.bSymbol(17, weight: .semibold, maximum: 26))
                    .foregroundStyle(Color.fgMuted)
                    .frame(width: Field.target, height: Field.target)
                    .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .padding(-spill)
            .padding(.bottom, bottom)
            .accessibilityLabel(Text("GIFs and stickers"))
            .accessibilityIdentifier("composer.media")
        }
        .padding(.trailing, Field.vertical)
        .background(Color.surfaceAlt, in: .capsule)
    }
}

/// What sits above the field while it applies to the next send: the
/// message answered, then the disappearing delay. The preview sheet shows
/// them too, above its caption.
struct ComposerBanners: View {
    @Bindable var model: ConversationModel
    @Environment(\.locale) private var locale

    var body: some View {
        if let banner = model.replyBanner(bundle: .strings(for: locale), locale: locale) {
            replyBanner(banner)
        }
        if let warning = model.ephemeralBanner(bundle: .strings(for: locale), locale: locale) {
            ephemeralBanner(warning)
        }
    }

    /// When a delay is set: when the message erases for you and for the
    /// contact, and that a screenshot stays possible (§5.5).
    private func ephemeralBanner(_ text: String) -> some View {
        HStack(alignment: .top, spacing: 8) {
            Image(systemName: "hourglass").font(.bSymbol(13, weight: .semibold, maximum: 20))
                .foregroundStyle(Color.accent)
            Text(verbatim: text).font(BarkingFont.sans(.footnote, size: 13))
                .foregroundStyle(Color.fgMuted)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("composer.delayBanner")
    }

    /// "Replying to Sam", the start of the original, and an ✕ (§5.6). Not
    /// part of the draft.
    private func replyBanner(_ banner: (name: String, excerpt: String)) -> some View {
        HStack(spacing: 8) {
            RoundedRectangle(cornerRadius: 1.5).fill(Color.accentFill).frame(width: 3)
            VStack(alignment: .leading, spacing: 2) {
                Text("Replying to \(banner.name)").font(BarkingFont.sans(.footnote, size: 12, weight: .semibold))
                    .foregroundStyle(Color.accent)
                Text(verbatim: banner.excerpt).font(BarkingFont.sans(.footnote, size: 13))
                    .foregroundStyle(Color.fgMuted).lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Button { model.cancelReply() } label: {
                Image(systemName: "xmark").font(.bSymbol(14, weight: .semibold, maximum: 22))
                    .foregroundStyle(Color.fgMuted)
                    .frame(width: 44, height: 44)
                    .contentShape(.rect)
            }
            .accessibilityLabel(Text("Cancel reply"))
            .accessibilityIdentifier("composer.cancelReply")
        }
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .contain)
    }
}

/// A swipe to the right on a bubble answers it (§5.6): the bubble follows the
/// finger (up to 60 pt, less on a sent bubble, which sits at the edge and
/// would be clipped) and a drag past 60 pt, mostly sideways, starts the
/// reply. A drag that starts within 20 pt of the left edge is the system's
/// back gesture. Not under VoiceOver, where the "Reply" action does it.
/// The shift is a `GestureState`: it resets by itself if the drag is cancelled.
private struct SwipeToReply: ViewModifier {
    let enabled: Bool
    let outgoing: Bool
    let reply: () -> Void
    @GestureState private var shift: CGFloat = 0
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    static let reach: CGFloat = 60
    static let edge: CGFloat = 20
    /// How far a sent bubble moves: the screen's gutter.
    static let outgoingShift: CGFloat = 12

    private func counts(_ drag: DragGesture.Value) -> Bool {
        enabled && !voiceOver && drag.startLocation.x > Self.edge
    }

    func body(content: Content) -> some View {
        content
            .offset(x: shift)
            .animation(Motion.gated(Motion.feedback, reduceMotion: reduceMotion), value: shift)
            .simultaneousGesture(DragGesture(minimumDistance: 20, coordinateSpace: .global)
                .updating($shift) { drag, state, _ in
                    guard counts(drag), abs(drag.translation.width) > abs(drag.translation.height) else { return }
                    state = min(max(drag.translation.width, 0), outgoing ? Self.outgoingShift : Self.reach)
                }
                .onEnded { drag in
                    if counts(drag), drag.translation.width > Self.reach, abs(drag.translation.height) < 30 { reply() }
                })
    }
}

extension View {
    /// VoiceOver's double-tap on an album's bubble does what its hint says
    /// (nothing in a state without one); nil, any other bubble, is left as
    /// it is.
    fileprivate func albumDoubleTap(_ action: (() -> Void)?) -> some View {
        modifier(AlbumDoubleTap(action: action))
    }

    /// VoiceOver's adjustment on the current voice (±5 s); nil leaves the
    /// bubble without it.
    fileprivate func voiceAdjustable(_ adjust: ((Int64) -> Void)?) -> some View {
        modifier(VoiceAdjustable(adjust: adjust))
    }

    fileprivate func swipeToReply(enabled: Bool, outgoing: Bool, reply: @escaping () -> Void) -> some View {
        modifier(SwipeToReply(enabled: enabled, outgoing: outgoing, reply: reply))
    }
}

private struct VoiceAdjustable: ViewModifier {
    let adjust: ((Int64) -> Void)?

    func body(content: Content) -> some View {
        if let adjust {
            content.accessibilityAdjustableAction { direction in
                switch direction {
                case .increment: adjust(5_000)
                case .decrement: adjust(-5_000)
                @unknown default: break
                }
            }
        } else {
            content
        }
    }
}

private struct AlbumDoubleTap: ViewModifier {
    let action: (() -> Void)?

    func body(content: Content) -> some View {
        if let action {
            content.accessibilityAction(.default, action)
        } else {
            content
        }
    }
}

/// "Today", "Yesterday", then the date, above each day of messages.
enum DayLabel {
    static func text(for day: Date, now: Date = .now) -> String {
        let cal = Calendar.current
        if cal.isDate(day, inSameDayAs: now) { return String(localized: "Today") }
        if let y = cal.date(byAdding: .day, value: -1, to: now), cal.isDate(day, inSameDayAs: y) {
            return String(localized: "Yesterday")
        }
        return day.formatted(.dateTime.weekday(.wide).day().month())
    }
}
