import AVFoundation
import BarkingKit
import ImageIO
import SwiftUI
import UIKit

/// How the sheet ends: sent (`completeRequest`) or cancelled (`cancelRequest`).
enum ShareEnd {
    case done, cancelled
}

/// The share sheet (spec partie G, ruling "the share sheet"): the locked
/// view, "Open Barking to get started", or the top bar ("Cancel",
/// "Barking", "Send"), the items, the caption, the search, the chosen
/// recipients as chips and the recents.
struct ShareView: View {
    @Bindable var model: ShareModel
    var onEnd: @MainActor (ShareEnd) -> Void = { _ in }

    var body: some View {
        Group {
            switch model.phase {
            case .locked:
                // Its unlock is the extension's own: the app stays locked.
                ShareLockView(unlock: { await model.unlock() }, onCancel: cancel)
            case .notReady:
                ShareNotReadyView(onClose: cancel)
            case .loading, .ready, .sending, .busy:
                ShareSheetContent(model: model, onCancel: cancel, onSent: { onEnd(.done) })
            }
        }
        .barkingAnimation(Motion.feedback, value: model.phase)
    }

    private func cancel() {
        model.cancel()
        onEnd(.cancelled)
    }
}

// MARK: - The sheet

private struct ShareSheetContent: View {
    @Bindable var model: ShareModel
    let onCancel: () -> Void
    let onSent: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            ShareTopBar(model: model, onCancel: onCancel, onSent: onSent)
            ScrollView {
                VStack(alignment: .leading, spacing: Space.section) {
                    if model.phase == .busy {
                        // A failed read of the recipients is retried from here;
                        // a refused send, with Send.
                        Banner(kind: .warning, title: "Barking is busy. Try again in a moment.",
                               action: model.targetsFailed
                                   ? Banner.Action(label: "Try again", hint: "Load the conversations again",
                                                   perform: { Task { await model.retryTargets() } })
                                   : nil)
                            .accessibilityIdentifier("share.busy")
                    }
                    if !model.items.isEmpty || model.overflow {
                        ShareItemsRow(model: model)
                    }
                    ShareCaptionField(model: model)
                    ShareRecipients(model: model)
                }
                .padding(.horizontal, Space.gutter)
                .padding(.top, Space.s4)
                .padding(.bottom, Space.section)
                .disabled(model.phase == .sending)
            }
            .scrollDismissesKeyboard(.interactively)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color.surface.ignoresSafeArea())
        .barkingAnimation(Motion.feedback, value: model.chosen)
        .barkingAnimation(Motion.feedback, value: model.limitHint)
    }
}

/// "Cancel", the title, and "Send" in the primary style: disabled until
/// there is a recipient and something to send, a spinner while sending.
private struct ShareTopBar: View {
    let model: ShareModel
    let onCancel: () -> Void
    let onSent: () -> Void

    var body: some View {
        // One line while the title fits whole; at the largest sizes (or a
        // longer language) the title goes on its own line below the buttons.
        ViewThatFits(in: .horizontal) {
            HStack(spacing: Space.s3) {
                cancel
                Spacer(minLength: Space.s2)
                title
                Spacer(minLength: Space.s2)
                send
            }
            VStack(spacing: Space.s1) {
                HStack(spacing: Space.s3) {
                    cancel
                    Spacer(minLength: Space.s2)
                    send
                }
                title
            }
        }
        .padding(.horizontal, Space.s4)
        .padding(.vertical, Space.s2)
        .background(Color.surfaceCard)
        .overlay(alignment: .bottom) { Rectangle().fill(Color.border).frame(height: 1) }
    }

    private var state: ButtonState { ButtonState(enabled: model.canSend, isLoading: model.phase == .sending) }

    private var cancel: some View {
        // Not while sending: the message may already be queued.
        TextLink("Cancel", tint: model.phase == .sending ? .fgDisabled : .accent, action: onCancel)
            .disabled(model.phase == .sending)
            // Never broken inside the word.
            .fixedSize()
            .frame(minWidth: 44, minHeight: 44)
            .accessibilityIdentifier("share.cancel")
    }

    private var title: some View {
        Text("Barking")
            .font(.bNavTitle)
            .foregroundStyle(Color.fg)
            .lineLimit(1)
            .fixedSize()
            .accessibilityAddTraits(.isHeader)
    }

    private var send: some View {
        let state = state
        return Button {
            Task { if await model.send() { onSent() } }
        } label: {
            HStack(spacing: Space.s2) {
                if state == .loading {
                    ProgressView().tint(.white).accessibilityHidden(true)
                }
                Text("Send")
            }
        }
        .buttonStyle(BarkingButtonStyle(kind: .primary, state: state))
        .fixedSize()
        .disabled(!state.isInteractive)
        .accessibilityValue(state == .loading ? Text("In progress") : Text(verbatim: ""))
        .accessibilityIdentifier("share.send")
    }
}

// MARK: - Items

/// The shared items as `Thumb.share` tiles, the « 2 of 10 max » count, the
/// overflow hint and why a failed item cannot go.
private struct ShareItemsRow: View {
    let model: ShareModel

    var body: some View {
        let items = model.items
        let failures = Set(items.compactMap { item -> SharedItemFailure? in
            if case .failed(let why) = item.state { why } else { nil }
        })
        VStack(alignment: .leading, spacing: Space.s2) {
            HStack {
                Spacer()
                Text(verbatim: model.countText())
                    .font(.bMeta)
                    .foregroundStyle(Color.fgMuted)
                    .accessibilityHidden(true)
            }
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: Space.s2) {
                    ForEach(Array(items.enumerated()), id: \.element.id) { index, item in
                        ShareItemTile(item: item, position: index + 1, count: items.count,
                                      onRemove: { model.remove(item: item) })
                    }
                }
                // Room for a failed tile's remove badge, which reaches past
                // the tile's top and trailing edges (`RemoveTarget`): kept
                // whether or not one shows, so that nothing moves. Its whole
                // overhang, so the scroll view never clips the 44 pt target.
                .padding(.top, -RemoveTarget.offset.height)
                .padding(.trailing, RemoveTarget.offset.width)
            }
            if model.overflow {
                Text("Up to 10 items").font(.bBodySmall).foregroundStyle(Color.fgMuted)
            }
            if failures.contains(.tooLarge) {
                ShareErrorLine(text: "This item is over 200 MB")
            }
            if failures.contains(.unreadable) {
                ShareErrorLine(text: "Couldn’t read this item")
            }
            if failures.contains(.noSpace) {
                ShareErrorLine(text: "Not enough space on this iPhone")
            }
        }
    }
}

private struct ShareErrorLine: View {
    let text: LocalizedStringKey

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: Space.s1) {
            Image(systemName: "exclamationmark.triangle").font(.bSymbol(13, weight: .semibold, maximum: 20))
                .accessibilityHidden(true)
            Text(text).font(.bBodySmall).fixedSize(horizontal: false, vertical: true)
        }
        // A failure is a warning, as everywhere in the attachments (H-V10).
        .foregroundStyle(Color.warnFg)
    }
}

/// One item: its thumbnail (a photo or a video), or a `surfaceAlt` square
/// with its symbol: a file's is the bubble's (`FileType.symbol`), with its
/// extension in Fira under it (« PDF », H-V9). A spinner while copying,
/// shown after 300 ms only (no flash); for a failed item the warning glyph,
/// a `warnBorder` and the shared `RemoveBadge` (H-V10, H-V18).
private struct ShareItemTile: View {
    static let side = Thumb.share

    let item: SharedItem
    let position: Int
    let count: Int
    let onRemove: () -> Void
    @State private var thumbnail: UIImage?
    /// The copy has run 300 ms: its spinner shows.
    @State private var spinner = false

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: Radius.tile)
        let copying = item.state == .copying
        ZStack {
            Color.surfaceAlt
            if let thumbnail {
                Image(uiImage: thumbnail).resizable().scaledToFill()
            } else if !(copying && spinner) {
                VStack(spacing: Space.s1) {
                    Image(systemName: symbol)
                        .font(.bSymbol(22, weight: .semibold, maximum: 28))
                        .foregroundStyle(failed ? Color.warnFg : Color.fgMuted)
                    if let tag {
                        Text(verbatim: tag)
                            .font(.bTag)
                            .foregroundStyle(Color.fgMuted)
                            .lineLimit(1)
                            .minimumScaleFactor(0.6)
                            // The tile is a fixed 72 pt: the tag scales up
                            // to the largest non-accessibility size only.
                            .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
                    }
                }
                .padding(.horizontal, Space.s1)
            }
            if copying && spinner {
                ProgressView().tint(Color.fgMuted)
            }
        }
        .frame(width: Self.side, height: Self.side)
        .clipShape(shape)
        .overlay { shape.strokeBorder(failed ? Color.warnBorder : Color.border, lineWidth: 1) }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(label)
        .accessibilityValue(value)
        // The tag the tile shows, for the UI tests (VoiceOver hears the name).
        .accessibilityIdentifier(tag.map { "share.item.\($0)" } ?? "share.item")
        .overlay(alignment: .topTrailing) {
            if failed {
                RemoveBadge(label: String(localized: "Remove \(name)"), action: onRemove)
                    .offset(RemoveTarget.offset)
                    .accessibilityIdentifier("share.removeItem")
            }
        }
        .task(id: item.state) { thumbnail = await Self.thumbnail(for: item) }
        .task(id: copying) {
            guard copying else {
                spinner = false
                return
            }
            try? await Task.sleep(for: .milliseconds(300))
            if !Task.isCancelled { spinner = true }
        }
    }

    private var failed: Bool {
        if case .failed = item.state { true } else { false }
    }

    private var symbol: String {
        if failed { return "exclamationmark.triangle" }
        return switch item.kind {
        case .photo: "photo"
        case .video: "video"
        case .file, .voice: FileType.symbol(name: item.fileName, mime: item.mime)
        }
    }

    /// A file's extension, uppercased (« PDF »); nil for a photo, a video,
    /// a failed item, or a name with no extension (the symbol alone).
    private var tag: String? {
        guard !failed, item.kind == .file || item.kind == .voice else { return nil }
        return FileType.extensionLabel(item.fileName)
    }

    /// "Photo 1 of 3", "Video 2 of 3", "File, name": the tile's label, and
    /// what its remove button names.
    private var name: String {
        switch item.kind {
        case .photo: String(localized: "Photo \(position) of \(count)")
        case .video: String(localized: "Video \(position) of \(count)")
        case .file, .voice:
            if let file = item.fileName { String(localized: "File, \(file)") } else { String(localized: "File") }
        }
    }

    private var label: Text { Text(verbatim: name) }

    private var value: Text {
        switch item.state {
        case .copying: Text("In progress")
        case .ready: Text(verbatim: "")
        case .failed(.tooLarge): Text("This item is over 200 MB")
        case .failed(.unreadable): Text("Couldn’t read this item")
        case .failed(.noSpace): Text("Not enough space on this iPhone")
        }
    }

    /// A photo's or a video's staged copy, scaled down to the tile; nil for
    /// a file, an item not copied yet, or an unreadable one.
    private static func thumbnail(for item: SharedItem) async -> UIImage? {
        guard case .ready(let url, _) = item.state else { return nil }
        let pixels = side * 3
        switch item.kind {
        case .photo:
            return await Task.detached(priority: .userInitiated) {
                guard let source = CGImageSourceCreateWithURL(url as CFURL, nil) else { return nil }
                let options: [CFString: Any] = [
                    kCGImageSourceCreateThumbnailFromImageAlways: true,
                    kCGImageSourceCreateThumbnailWithTransform: true,
                    kCGImageSourceThumbnailMaxPixelSize: pixels,
                ]
                guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else { return nil }
                return UIImage(cgImage: image)
            }.value
        case .video:
            // The staged copy has no extension: read as the item's MIME.
            let generator = AVAssetImageGenerator(asset: VideoPoster.asset(url: url, mime: item.mime))
            generator.appliesPreferredTrackTransform = true
            generator.maximumSize = CGSize(width: pixels, height: pixels)
            guard let frame = try? await generator.image(at: .zero) else { return nil }
            return UIImage(cgImage: frame.image)
        case .file, .voice:
            return nil
        }
    }
}

// MARK: - Caption

/// The caption ("Add a caption") or, without items, the message: the
/// app's field look, several lines, "Too long" past 4000 bytes.
private struct ShareCaptionField: View {
    @Bindable var model: ShareModel
    @FocusState private var focused: Bool

    var body: some View {
        let tooLong = model.textTooLong
        let t = FieldTokens.of(FieldState(focused: focused, hasError: tooLong))
        let shape = RoundedRectangle(cornerRadius: Radius.field)
        let prompt: LocalizedStringKey = model.items.isEmpty ? "Message" : "Add a caption"
        VStack(alignment: .leading, spacing: Space.s2) {
            TextField(text: $model.text, prompt: Text(prompt).foregroundStyle(Color.fgSoft), axis: .vertical) {
                Text(prompt)
            }
            .lineLimit(1...6)
            .font(.bBodyLarge)
            .foregroundStyle(Color(t.text))
            .focused($focused)
            .padding(.horizontal, Space.s3)
            .padding(.vertical, Space.s3)
            .frame(maxWidth: .infinity, minHeight: 48, alignment: .leading)
            .background(Color(t.fill), in: shape)
            .overlay { if let b = t.border { shape.strokeBorder(Color(b), lineWidth: t.borderWidth) } }
            .accessibilityHint(tooLong ? Text("Too long") : Text(verbatim: ""))
            .accessibilityIdentifier("share.text")
            if tooLong {
                ShareErrorLine(text: "Too long").accessibilityHidden(true)
            }
        }
    }
}

// MARK: - Recipients

/// The search, the chosen recipients as removable chips, the 5-recipient
/// hint, then "Recent" and its rows, or an empty state.
private struct ShareRecipients: View {
    @Bindable var model: ShareModel

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s3) {
            HStack(spacing: Space.s2) {
                Image(systemName: "magnifyingglass").font(.bSymbol(17, weight: .semibold, maximum: 26))
                    .foregroundStyle(Color.fgSoft).accessibilityHidden(true)
                TextField(text: $model.query, prompt: Text("Search").foregroundStyle(Color.fgSoft)) { Text("Search") }
                    .font(.bBody)
                    .foregroundStyle(Color.fg)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .submitLabel(.search)
                    .accessibilityIdentifier("share.search")
            }
            .padding(.horizontal, Space.s3)
            .frame(minHeight: 44)
            .background(Color.field, in: .rect(cornerRadius: Radius.field))

            let chosen = model.chosen.compactMap { fp in model.targets.first { $0.contact.fingerprint == fp } }
            if chosen.isEmpty {
                // The chips row's height is kept from the start (H-V8): the
                // first choice moves nothing under the finger. A chip's own
                // look, hidden: it follows Dynamic Type as a chip does.
                ShareChipLabel(name: "M").hidden()
            } else {
                FlowLayout(spacing: Space.s2) {
                    ForEach(chosen, id: \.contact.fingerprint) { target in
                        ShareChip(target: target) { model.toggle(target.contact.fingerprint) }
                    }
                }
            }
            if model.limitHint {
                Text("Up to 5 recipients")
                    .font(.bBodySmall)
                    .foregroundStyle(Color.fgMuted)
                    .accessibilityIdentifier("share.limit")
            }
            list
        }
    }

    @ViewBuilder private var list: some View {
        let visible = model.visibleTargets
        if model.phase == .loading {
            ProgressView().frame(maxWidth: .infinity).padding(.vertical, Space.section)
        } else if model.targetsFailed {
            // Nothing was read: no empty state, the banner offers a retry.
            EmptyView()
        } else if model.targets.isEmpty {
            ShareEmptyLine(text: "No conversations yet")
        } else if visible.isEmpty {
            ShareEmptyLine(text: "No results")
        } else {
            VStack(alignment: .leading, spacing: 0) {
                SectionLabel("Recent").padding(.bottom, Space.s1)
                ForEach(visible, id: \.contact.fingerprint) { target in
                    let fp = target.contact.fingerprint
                    ShareTargetRow(target: target, selected: model.chosen.contains(fp)) { model.toggle(fp) }
                }
            }
        }
    }
}

private struct ShareEmptyLine: View {
    let text: LocalizedStringKey

    var body: some View {
        Text(text)
            .font(.bBody)
            .foregroundStyle(Color.fgMuted)
            .multilineTextAlignment(.center)
            .frame(maxWidth: .infinity)
            .padding(.vertical, Space.section)
    }
}

/// One recipient: initials, name and a 24 pt check circle (`accent` when
/// chosen). One VoiceOver element, "Sam" with the selected trait.
private struct ShareTargetRow: View {
    let target: ShareTarget
    let selected: Bool
    let onTap: () -> Void

    var body: some View {
        let name = ShareModel.name(of: target)
        Button(action: onTap) {
            HStack(spacing: Space.s3) {
                InitialAvatar(name: name, fingerprint: target.contact.fingerprint, size: 40)
                Text(verbatim: name)
                    .font(.bBody)
                    .foregroundStyle(Color.fg)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
                Image(systemName: selected ? "checkmark.circle.fill" : "circle")
                    .font(.bSymbol(24, weight: .semibold, maximum: 32))
                    .foregroundStyle(selected ? Color.accent : Color.fgSoft)
                    .accessibilityHidden(true)
            }
            .padding(.vertical, Space.s2)
            .frame(minHeight: 56)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .overlay(alignment: .bottom) { Rectangle().fill(Color.border).frame(height: 1).accessibilityHidden(true) }
        // The button is the row's one element: its label, and the selected trait.
        .accessibilityLabel(Text(verbatim: name))
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityIdentifier("share.target")
    }
}

/// A chosen recipient above the list: its name and ×, a tap removes it.
private struct ShareChip: View {
    let target: ShareTarget
    let onRemove: () -> Void

    var body: some View {
        let name = ShareModel.name(of: target)
        Button(action: onRemove) {
            ShareChipLabel(name: name)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text("Remove \(name)"))
        .accessibilityIdentifier("share.chip")
    }
}

/// A chip's look: the name and its inline ×, at least 44 pt high. Also the
/// hidden spacer that keeps the chips row's height while none is chosen.
private struct ShareChipLabel: View {
    let name: String

    var body: some View {
        HStack(spacing: Space.s2) {
            Text(verbatim: name).font(.bBodySmall).foregroundStyle(Color.fg).lineLimit(1)
            Image(systemName: "xmark")
                .font(.bSymbol(13, weight: .semibold, maximum: 20))
                .foregroundStyle(Color.fgMuted)
        }
        .padding(.horizontal, Space.s3)
        .padding(.vertical, Space.s2)
        .background(Color.wash, in: .rect(cornerRadius: Radius.chip))
        .frame(minHeight: 44)
        .contentShape(.rect)
    }
}

// MARK: - Previews

#if DEBUG
/// Fakes for the previews: the items come as given, the send answers `error`.
private struct PreviewIntake: ShareIntaking {
    let items: [SharedItem]
    var overflow = false
    var text = ""
    func load(_ providers: [ShareProvider]) -> (items: [SharedItem], overflow: Bool) { (items, overflow) }
    func text(from providers: [ShareProvider]) async -> String { text }
    func copy(_ item: SharedItem, from provider: ShareProvider) async -> SharedItem { item }
    func discard() {}
}

private struct PreviewSender: ShareSending {
    var error: ShareSendError?
    func send(items: [SharedItem], text: String, to contacts: [String]) async throws -> ShareOutcome {
        if let error { throw error }
        return .sent
    }
}

private struct PreviewTargets: ShareTargetsLoading {
    static let names = ["Sam", "Éloïse", "Bob", "Léa", "Marc", "Inès", "Tom"]
    func targets() async throws -> [ShareTarget] {
        Self.names.enumerated().map { i, name in
            ShareTarget(contact: Contact(fingerprint: "fp\(i)", alias: nil, displayName: name, verified: false,
                                         inviteLine: .none),
                        lastAt: nil)
        }
    }
}

private struct PreviewOwner: OwnerChecking {
    let answer: Bool
    func check(reason: String) async -> Bool { answer }
}

private struct SharePreview: View {
    @State private var model: ShareModel
    let choose: Int
    let send: Bool

    init(gate: ShareGateState = .open, items: [SharedItem] = SharePreview.three, overflow: Bool = false,
         error: ShareSendError? = nil, owner: Bool = true, choose: Int = 0, send: Bool = false) {
        _model = State(initialValue: ShareModel(intake: PreviewIntake(items: items, overflow: overflow),
                                                sender: PreviewSender(error: error), targets: PreviewTargets(),
                                                gate: gate, owner: PreviewOwner(answer: owner)))
        self.choose = choose
        self.send = send
    }

    static let three: [SharedItem] = [
        SharedItem(id: 0, kind: .photo, state: .ready(URL(filePath: "/dev/null"), bytes: 1), fileName: nil, mime: "image/jpeg"),
        SharedItem(id: 1, kind: .video, state: .ready(URL(filePath: "/dev/null"), bytes: 1), fileName: nil, mime: "video/mp4"),
        SharedItem(id: 2, kind: .file, state: .ready(URL(filePath: "/dev/null"), bytes: 1),
                   fileName: "Rapport annuel 2026.pdf", mime: "application/pdf"),
    ]

    var body: some View {
        ShareView(model: model)
            .task {
                await model.start([])
                for target in PreviewTargets.names.indices.prefix(choose) { model.toggle("fp\(target)") }
                if send { _ = await model.send() }
            }
    }
}

#Preview("Ready, 3 items") { SharePreview() }
#Preview("Failed item") {
    SharePreview(items: [SharePreview.three[0],
                         SharedItem(id: 1, kind: .video, state: .failed(.tooLarge), fileName: nil, mime: "video/mp4")])
}
#Preview("5 chosen") { SharePreview(choose: 6) }
#Preview("Locked") { SharePreview(gate: .locked, owner: false) }
#Preview("Not ready") { SharePreview(gate: .notReady) }
#Preview("Busy") { SharePreview(error: .busy(sent: []), choose: 1, send: true) }
#endif
