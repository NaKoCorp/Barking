import BarkingKit
import Foundation
import Observation
import SwiftUI

/// The kinds of media a message can carry (spec §4.1), as its `kind`
/// number says. A number this version does not know has none: its bubble
/// says "unavailable".
enum MediaKind: UInt8, CaseIterable {
    case gif = 1, sticker, clip, meme

    init?(info: MediaInfo) { self.init(rawValue: info.kind) }

    /// The kind's name, as the bubble and VoiceOver say it.
    var label: LocalizedStringKey {
        switch self {
        case .gif: "GIF"
        case .sticker: "Sticker"
        case .clip: "Clip"
        case .meme: "Meme"
        }
    }

    /// `label`, as a string in the app's language.
    func name(bundle: Bundle = .main, locale: Locale = .current) -> String {
        switch self {
        case .gif: String(localized: "GIF", bundle: bundle, locale: locale)
        case .sticker: String(localized: "Sticker", bundle: bundle, locale: locale)
        case .clip: String(localized: "Clip", bundle: bundle, locale: locale)
        case .meme: String(localized: "Meme", bundle: bundle, locale: locale)
        }
    }

    /// What a list, a quote or a banner shows in place of the text of a
    /// media of kind number `kind`, in the app's language: the kind's name,
    /// "Media" for a kind this version does not know. Never the core's
    /// word for it, which is English only.
    static func previewName(_ kind: UInt8, bundle: Bundle = .main, locale: Locale = .current) -> String {
        MediaKind(rawValue: kind)?.name(bundle: bundle, locale: locale)
            ?? String(localized: "Media", bundle: bundle, locale: locale)
    }
}

/// What a media bubble shows (spec GIF §7, spec §7), whatever its kind.
enum MediaLoad: Equatable {
    /// GIFs are off for its provider (the default): nothing is asked.
    case off
    /// On, auto-play off (or Low Data Mode): asked on a tap.
    case tapToLoad
    case loading
    /// In memory while the bubble is on screen, never kept, with what the
    /// provider says about it (the message sheet shows it).
    case loaded(MediaDataInfo)
    /// A provider or a kind this client does not know.
    case unavailable
    /// Removed, or above the content filter: never asked again.
    case gone
    /// Offline, or the provider unreachable: a retry is offered.
    case failed
    /// Too large, or a reply this version cannot read: "Couldn't load",
    /// without Retry (it would get the same). Not "no longer available":
    /// the GIF may well exist.
    case cannotLoad
    /// The provider's quota: a retry is offered from `until`.
    case rateLimited(until: Date)
    /// This build has no usable key for the provider (none, or refused):
    /// no retry, it would get the same.
    case notConfigured

    /// What a failed request shows. `notEnabled` means GIFs were turned
    /// off meanwhile (here or on another device).
    static func after(_ error: Error, now: Date) -> MediaLoad {
        guard case BarkingError.Media(let kind, let secs) = error else { return .failed }
        switch kind {
        case .notEnabled: return .off
        case .notFound: return .gone
        case .unsupported: return .unavailable
        case .tooLarge, .malformed: return .cannotLoad
        case .rateLimited: return .rateLimited(until: now.addingTimeInterval(TimeInterval(max(secs, 1))))
        case .notConfigured: return .notConfigured
        case .offline, .unreachable: return .failed
        }
    }

    /// The wait before a retry, in whole minutes, rounded up.
    static func minutesLeft(until: Date, now: Date) -> Int {
        max(0, Int((until.timeIntervalSince(now) / 60).rounded(.up)))
    }

    /// A tap may still load it (now or once the quota's wait is over).
    var loadable: Bool {
        switch self {
        case .tapToLoad, .loading, .failed, .rateLimited: true
        default: false
        }
    }

    /// What was loaded: its bytes and how to read them.
    var data: MediaDataInfo? {
        if case .loaded(let data) = self { return data }
        return nil
    }

    /// The bytes (MP4, WebP, PNG…), once loaded.
    var media: Data? { data?.bytes }

    /// What the provider says about it, once loaded.
    var details: MediaDetails? {
        data.map { MediaDetails(title: $0.title, author: $0.author, tags: $0.tags) }
    }
}

/// The state a media bubble starts in, from the settings the core holds
/// and the phone's network (Low Data Mode: never on its own). A kind this
/// version does not know is unavailable, as an unknown provider.
func mediaLoadState(media: MediaInfo, settings: MediaSettingsInfo, constrained: Bool, providerKnown: Bool) -> MediaLoad {
    guard providerKnown, MediaKind(info: media) != nil else { return .unavailable }
    guard settings.enabled else { return .off }
    guard settings.autoLoad, !constrained else { return .tapToLoad }
    return .loading
}

/// The media of one open conversation: their state while their bubble is
/// on screen, and their requests. A media is asked for only once its bubble
/// appeared; it goes when the bubble does (spec GIF §6.3, §7). A bubble
/// that comes back while its request is on the way joins it.
@MainActor @Observable
final class MediaLoads {
    private let core: CoreService
    /// Low Data Mode (tests set it).
    var isConstrained: () -> Bool = { GifNetworkPath.shared.isConstrained }
    var now: () -> Date = Date.init
    /// The core said GIFs are off while the app thought them on (turned
    /// off on another device): the settings should be read again.
    var onTurnedOff: () -> Void = {}

    /// Nil until the core's settings and provider are known: the bubbles
    /// stay neutral and nothing is asked.
    private var settings: MediaSettingsInfo?
    private var provider: MediaProviderInfo?
    /// The bubbles on screen.
    private var shown: [Int64: MediaInfo] = [:]
    private var states: [Int64: MediaLoad] = [:]
    /// Requests on the way, by message.
    private var inFlight: [Int64: Task<Void, Never>] = [:]
    /// The media "Play automatically ›" goes under: chosen once per
    /// opening, never moved to another.
    private var hintPinned: Int64?
    /// Loaded on a tap (or a retry) since its bubble appeared: a clip then
    /// starts without sound (spec §7.1).
    private var tapped: Set<Int64> = []

    init(core: CoreService) {
        self.core = core
    }

    /// What the bubble of `id` shows; nil while it is neutral.
    func state(_ id: Int64) -> MediaLoad? { states[id] }

    /// A request for `id` is on the way.
    func isLoading(_ id: Int64) -> Bool { inFlight[id] != nil }

    /// The phone's path changed (Low Data Mode on or off, or known at
    /// last): the bubbles on screen follow, as after a settings change.
    func pathChanged() {
        for (id, gif) in shown { follow(id, gif) }
    }

    /// The settings as the core holds them. The bubbles on screen follow:
    /// GIFs off drops what was loaded; auto-play on loads what is shown.
    func configure(enabled: Bool, autoLoad: Bool, clipSound: Bool = false, provider: MediaProviderInfo?) {
        self.provider = provider
        settings = provider == nil ? nil : MediaSettingsInfo(enabled: enabled, autoLoad: autoLoad,
                                                           enabledFromOtherDevice: nil, enabledAt: nil,
                                                           consentOutdated: false, enabledFromUnlistedDevice: false,
                                                           clipSound: clipSound)
        for (id, media) in shown { follow(id, media) }
    }

    func appeared(_ id: Int64, media: MediaInfo) {
        shown[id] = media
        if inFlight[id] != nil, let start = initial(media), start != .off, start != .unavailable {
            states[id] = .loading
            return
        }
        follow(id, media)
    }

    /// The clip of `id` may start with sound on its own: "clip sound" and
    /// auto-play on, and not loaded by a tap (spec §7.1).
    func soundOnItsOwn(_ id: Int64) -> Bool {
        guard let settings, settings.clipSound, settings.autoLoad, let media = shown[id],
              MediaKind(info: media) == .clip else { return false }
        return !tapped.contains(id)
    }

    /// The media goes with the bubble. A request on the way is not
    /// cancelled (a device call cannot be): its reply is dropped unless
    /// the bubble is back by then.
    func disappeared(_ id: Int64) {
        shown[id] = nil
        states[id] = nil
        tapped.remove(id)
    }

    /// "Tap to load", "Retry", or the warning's "Use Klipy" for this media.
    /// False when there is nothing to ask: media off, unknown provider or
    /// kind, gone, loaded, already on the way, or the quota's wait not over.
    @discardableResult
    func load(_ id: Int64) -> Bool {
        guard let media = shown[id], let state = states[id] else { return false }
        switch state {
        case .tapToLoad, .failed:
            tapped.insert(id)
            begin(id, media)
            return true
        case .rateLimited(let until) where now() >= until:
            tapped.insert(id)
            begin(id, media)
            return true
        default:
            return false
        }
    }

    /// Pins "Play automatically ›" under the first GIF not loaded of
    /// `items` (in the conversation's order), once per opening. Only while
    /// GIFs are on and auto-play is off: never a nudge to turn GIFs on.
    func pinHint(_ items: [(id: Int64, media: MediaInfo)]) {
        guard hintPinned == nil, let settings, let provider, settings.enabled, !settings.autoLoad else { return }
        hintPinned = items.first {
            $0.media.provider == provider.id && MediaKind(info: $0.media) != nil && states[$0.id]?.loadable ?? true
        }?.id
    }

    /// The GIF the hint shows under now: one a tap can still load. Nil once
    /// that GIF is loaded or cannot load, or with auto-play on.
    var hintAnchor: Int64? {
        guard let id = hintPinned, let settings, settings.enabled, !settings.autoLoad,
              states[id]?.loadable ?? true else { return nil }
        return id
    }

    private func initial(_ media: MediaInfo) -> MediaLoad? {
        guard let settings, let provider else { return nil }
        return mediaLoadState(media: media, settings: settings, constrained: isConstrained(),
                              providerKnown: media.provider == provider.id)
    }

    /// The bubble `id` after a change of settings, or as it appears: off
    /// or unknown always wins; otherwise a bubble not started yet takes
    /// the new start, and one started keeps its state.
    private func follow(_ id: Int64, _ gif: MediaInfo) {
        guard let start = initial(gif) else { return }
        switch (start, states[id]) {
        case (.off, _), (.unavailable, _):
            states[id] = start
        case (_, nil), (_, .off?), (_, .unavailable?), (_, .tapToLoad?):
            if start == .loading { begin(id, gif) } else { states[id] = start }
        default:
            break
        }
    }

    private func begin(_ id: Int64, _ gif: MediaInfo) {
        states[id] = .loading
        guard inFlight[id] == nil else { return }
        let core = core
        inFlight[id] = Task { [weak self] in
            let result: Result<MediaDataInfo, Error>
            do { result = .success(try await core.gifData(kind: gif.kind, provider: gif.provider, id: gif.id)) } catch {
                result = .failure(error)
            }
            self?.finish(id, result)
        }
    }

    /// Shown only to a bubble still on screen and still waiting for it.
    private func finish(_ id: Int64, _ result: Result<MediaDataInfo, Error>) {
        inFlight[id] = nil
        guard shown[id] != nil, states[id] == .loading else { return }
        switch result {
        case .success(let m):
            states[id] = .loaded(m)
        case .failure(let error):
            let next = MediaLoad.after(error, now: now())
            states[id] = next
            if next == .off { onTurnedOff() }
        }
    }
}


/// A media message: the slot its width and height reserve from the start
/// (within the bubble's width), then the media, the author under it when
/// the provider names one (spec GIF §7, §9.5; spec §7). A GIF or a meme
/// sits in the media bubble; a clip too, with its speaker button in a
/// corner (§7.1); a sticker has no bubble at all, 160 pt at most. Its tap
/// is `action`, whatever the state; the play and speaker buttons keep
/// their own.
struct MediaBubble: View {
    let media: MediaInfo
    let outgoing: Bool
    /// Nil: neutral, the settings are not read yet.
    let state: MediaLoad?
    /// The provider's name, as the core gives it.
    let providerName: String
    var quote: QuoteLine?
    var highlighted = false
    /// This clip has the sound (`ClipAudio`).
    var sounding = false
    /// This clip may start with sound on its own (`MediaLoads.soundOnItsOwn`).
    var autoSound = false
    var onQuote: () -> Void = {}
    /// Sound on or off; `explicit`: a tap on the speaker button.
    var onSound: (_ on: Bool, _ explicit: Bool) -> Void = { _, _ in }
    /// The tap: load, retry or open the warning before the media is
    /// loaded, open the message once it is.
    let action: () -> Void

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityPlayAnimatedImages) private var playAnimatedImages
    @Environment(\.locale) private var locale
    /// The discreet indicator, after 300 ms only (no flash).
    @State private var spinner = false
    /// A still media started by its play button; stops when the bubble leaves.
    @State private var playing = false
    /// The quota's wait is over: Retry works.
    @State private var retryOpen = false
    /// The sound was taken on its own (`clip_sound`), not by a tap.
    @State private var autoClaimed = false
    /// Frames of a decoded image (nil: an MP4, or not decoded yet).
    @State private var frameCount: Int?

    /// A sticker's largest side.
    static let stickerSide: CGFloat = 160

    private var kind: MediaKind? { MediaKind(info: media) }

    /// The reserved shape, within reason (a 1 × 400 GIF stays usable).
    static func ratio(_ media: MediaInfo) -> CGFloat {
        guard media.width > 0, media.height > 0 else { return 1 }
        return min(max(CGFloat(media.width) / CGFloat(media.height), 0.5), 2.5)
    }

    /// A sticker's frame: its shape within 160 × 160 pt.
    static func stickerSize(_ media: MediaInfo) -> CGSize {
        let r = ratio(media)
        return r >= 1 ? CGSize(width: stickerSide, height: stickerSide / r)
                      : CGSize(width: stickerSide * r, height: stickerSide)
    }

    /// Still on its first frame (Reduce Motion, animated images off, or
    /// for an MP4 video autoplay off) until its play button is tapped. A
    /// meme never moves.
    private var still: Bool {
        guard kind != .meme else { return false }
        let reduce = reduceMotion || !playAnimatedImages
        if state?.data?.format == .mp4 {
            return !MediaPlayer.plays(reduceMotion: reduce, videoAutoplay: UIAccessibility.isVideoAutoplayEnabled)
        }
        return reduce
    }

    /// Moving now: on its own, or from its play button.
    private var moving: Bool { !still || playing }

    var body: some View {
        Group {
            if kind == .sticker { sticker } else { bubble }
        }
        .task(id: state == .loading) {
            spinner = false
            guard state == .loading else { return }
            try? await Task.sleep(for: .milliseconds(300))
            if !Task.isCancelled { spinner = true }
        }
        .task(id: rateLimitedUntil) {
            retryOpen = false
            guard let until = rateLimitedUntil else { return }
            let wait = until.timeIntervalSinceNow
            if wait > 0 { try? await Task.sleep(for: .seconds(wait)) }
            if !Task.isCancelled { retryOpen = true }
        }
        .onChange(of: Self.startsWithSound(kind: kind, state: state, autoSound: autoSound, still: still),
                  initial: true) { _, start in
            if start {
                autoClaimed = true
                onSound(true, false)
            } else if autoClaimed {
                // No longer playing on its own (now still, or gone): the
                // sound it took on its own goes too.
                autoClaimed = false
                if sounding { onSound(false, false) }
            }
        }
        .onDisappear {
            playing = false
            autoClaimed = false
        }
    }

    // MARK: The media bubble (GIF, clip, meme)

    private var bubble: some View {
        let shape = Bubble.shape(outgoing: outgoing)
        return VStack(alignment: .leading, spacing: 0) {
            if let quote { quoteView(quote, outgoing: outgoing).padding(8) }
            bubbleSlot
            author(color: outgoing ? Color.white.opacity(0.85) : Color.fgMuted)
                .padding(.horizontal, 12).padding(.vertical, 6)
        }
        .frame(maxWidth: max(CGFloat(media.width), 220), alignment: .leading)
        .foregroundStyle(outgoing ? Color.white : Color.fg)
        .background(outgoing ? Color.accentFill : Color.surfaceCard, in: shape)
        .clipShape(shape)
        .overlay(shape.stroke(outgoing ? Color.clear : Color.border, lineWidth: 1))
        .overlay { highlight(shape, color: outgoing ? Color.fg : Color.accent) }
        .contentShape(.contextMenuPreview, shape)
    }

    @ViewBuilder private var bubbleSlot: some View {
        let neutral = Color.surfaceAlt
            .aspectRatio(Self.ratio(media), contentMode: .fit)
            .frame(maxWidth: .infinity)
        if let data = state?.data {
            loaded(neutral.overlay { content(data) }, data: data)
        } else {
            notLoaded(neutral.overlay { caption.padding(12) })
        }
    }

    // MARK: The sticker: no bubble, no fill

    private var sticker: some View {
        let shape = RoundedRectangle(cornerRadius: Radius.card)
        let size = Self.stickerSize(media)
        return VStack(alignment: outgoing ? .trailing : .leading, spacing: Space.s1) {
            if let quote {
                quoteView(quote, outgoing: false)
                    .padding(8)
                    .background(Color.surfaceCard, in: shape)
                    .overlay(shape.stroke(Color.border, lineWidth: 1))
                    .frame(maxWidth: 260, alignment: .leading)
            }
            Group {
                if let data = state?.data {
                    loaded(content(data), data: data)
                } else {
                    // A discreet outline at its size: no square that
                    // appears, then goes, around the sticker.
                    notLoaded(shape.stroke(Color.border, lineWidth: 1).overlay { caption.padding(8) })
                }
            }
            .frame(width: size.width, height: size.height)
            .overlay { highlight(shape, color: Color.accent) }
            .contentShape(.contextMenuPreview, shape)
            author(color: Color.fgMuted)
        }
        .foregroundStyle(Color.fg)
    }

    // MARK: Parts

    private func quoteView(_ quote: QuoteLine, outgoing: Bool) -> some View {
        Group {
            if quote.available {
                QuoteView(line: quote, outgoing: outgoing).onTapGesture(perform: onQuote)
            } else {
                QuoteView(line: quote, outgoing: outgoing)
            }
        }
    }

    @ViewBuilder private func author(color: Color) -> some View {
        if let author = state?.details?.author {
            Text(verbatim: author).font(.bMeta).foregroundStyle(color).lineLimit(1)
        }
    }

    private func highlight(_ shape: some Shape, color: Color) -> some View {
        shape.stroke(color, lineWidth: 3).opacity(highlighted ? 1 : 0)
            .animation(highlighted ? nil : Motion.gated(Bubble.highlightFade, reduceMotion: reduceMotion),
                       value: highlighted)
            .allowsHitTesting(false)
    }

    /// The media itself: an MP4 in the player (a clip's sound when it has
    /// it), anything else decoded by ImageIO.
    @ViewBuilder private func content(_ data: MediaDataInfo) -> some View {
        if data.format == .mp4 {
            MediaPlayer(data: data.bytes, play: playing, sound: kind == .clip && sounding)
        } else {
            AnimatedImageView(data: data.bytes, play: moving) { frameCount = $0 }
        }
    }

    /// Loaded: a tap opens the message (`action`), as a text bubble's does;
    /// the play and speaker buttons keep their own tap.
    private func loaded(_ view: some View, data: MediaDataInfo) -> some View {
        let soundLabel = Self.soundLabel(kind: kind, state: state, playing: moving, sounding: sounding)
        let spoken = Self.spokenLabel(kind: kind ?? .gif, title: data.title, bundle: .strings(for: locale),
                                      locale: locale)
        return view
            .contentShape(.rect)
            .onTapGesture(perform: action)
            .overlay {
                if offersPlay(data) {
                    Button { playing = true } label: {
                        Image(systemName: "play.fill").font(.bSymbol(18, relativeTo: .body))
                            .foregroundStyle(Color.white)
                            .frame(width: 44, height: 44)
                            .background(Color.black.opacity(0.45), in: .circle)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(Text("Play"))
                    .accessibilityHint(Text(Self.playHint(kind)))
                }
            }
            .overlay(alignment: .bottomTrailing) {
                if let soundLabel {
                    Button(action: toggleSound) {
                        Image(systemName: sounding ? "speaker.wave.2" : "speaker.slash")
                            .font(.bSymbol(18, relativeTo: .body))
                            .foregroundStyle(Color.white)
                            .frame(width: 36, height: 36)
                            .background(Color.black.opacity(0.45), in: .circle)
                            .frame(width: 44, height: 44)
                            .contentShape(.rect)
                    }
                    .buttonStyle(.plain)
                    .padding(Space.s1)
                    .accessibilityLabel(Text(soundLabel))
                    .accessibilityIdentifier("mediaBubble.sound")
                }
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text(verbatim: spoken))
            .accessibilityActions {
                if offersPlay(data) { Button("Play") { playing = true } }
                if let soundLabel { Button(soundLabel, action: toggleSound) }
            }
    }

    /// The play button: on a still media that can move (an MP4, or an
    /// image of more than one frame).
    private func offersPlay(_ data: MediaDataInfo) -> Bool {
        guard still, !playing else { return false }
        return data.format == .mp4 || (frameCount ?? 0) > 1
    }

    private func notLoaded(_ view: some View) -> some View {
        Button(action: action) { view }
            .buttonStyle(.plain)
            .disabled(!tappable)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(kind.map { Text($0.label) } ?? Text("Media"))
    }

    private func toggleSound() { onSound(!sounding, true) }

    private var rateLimitedUntil: Date? {
        if case .rateLimited(let until) = state { return until }
        return nil
    }

    /// Whether a tap does something here.
    private var tappable: Bool {
        switch state {
        case .off?, .tapToLoad?, .failed?: true
        case .rateLimited?: retryOpen
        default: false
        }
    }

    @ViewBuilder private var caption: some View {
        let muted = Color.fgMuted
        let text = Self.caption(state, kind: kind, providerName: providerName, now: .now,
                                bundle: .strings(for: locale), locale: locale) ?? ""
        switch state {
        case nil, .loaded?:
            EmptyView()
        case .loading?:
            if spinner { ProgressView().controlSize(.small) }
        case .off?:
            VStack(spacing: Space.s2) {
                Text(kind?.label ?? "Media").font(BarkingFont.mono(.caption, size: 12)).fontWeight(.semibold)
                    .foregroundStyle(muted)
                    .padding(.horizontal, 6).padding(.vertical, 2)
                    .overlay(RoundedRectangle(cornerRadius: Radius.tag).stroke(muted, lineWidth: 1))
                line(text, color: muted)
            }
        case .tapToLoad?:
            Label { Text(verbatim: text) } icon: { Image(systemName: "arrow.down.circle") }
                .font(BarkingFont.sans(.footnote, size: 13, weight: .semibold)).foregroundStyle(Color.accent)
        case .failed?:
            line(text, color: Color.accent)
        case .rateLimited?:
            line(text, color: retryOpen ? Color.accent : muted)
        case .unavailable?, .gone?, .cannotLoad?, .notConfigured?:
            line(text, color: muted)
        }
    }

    private func line(_ text: String, color: Color) -> some View {
        Text(verbatim: text).font(BarkingFont.sans(.footnote, size: 13)).foregroundStyle(color)
            .multilineTextAlignment(.center)
            .fixedSize(horizontal: false, vertical: true)
    }
}

extension MediaBubble {
    /// The caption shown in `state` (spec GIF §7, spec §7), naming the
    /// kind; also VoiceOver's value for the bubble. Nil when none shows.
    static func caption(_ state: MediaLoad?, kind: MediaKind?, providerName: String, now: Date,
                        bundle: Bundle = .main, locale: Locale = .current) -> String? {
        func s(_ key: String.LocalizationValue) -> String { String(localized: key, bundle: bundle, locale: locale) }
        switch state {
        case nil, .loading?, .loaded?:
            return nil
        case .tapToLoad?:
            return s("Tap to load")
        case .failed?:
            return s("Couldn't load · Retry")
        case .cannotLoad?:
            return s("Couldn't load")
        case .rateLimited(let until)?:
            return s("\(providerName) is busy · Retry in \(max(1, MediaLoad.minutesLeft(until: until, now: now))) min")
        case .off?, .unavailable?, .gone?, .notConfigured?:
            break
        }
        guard let kind else { return s("Media unavailable") }
        switch (state, kind) {
        case (.off?, .gif): return s("GIF · from \(providerName), off")
        case (.off?, .sticker): return s("Sticker · from \(providerName), off")
        case (.off?, .clip): return s("Clip · from \(providerName), off")
        case (.off?, .meme): return s("Meme · from \(providerName), off")
        case (.unavailable?, .gif): return s("GIF unavailable")
        case (.unavailable?, .sticker): return s("Sticker unavailable")
        case (.unavailable?, .clip): return s("Clip unavailable")
        case (.unavailable?, .meme): return s("Meme unavailable")
        case (.gone?, .gif): return s("GIF no longer available")
        case (.gone?, .sticker): return s("Sticker no longer available")
        case (.gone?, .clip): return s("Clip no longer available")
        case (.gone?, .meme): return s("Meme no longer available")
        case (_, .gif): return s("GIFs are unavailable in this version")
        case (_, .sticker): return s("Stickers are unavailable in this version")
        case (_, .clip): return s("Clips are unavailable in this version")
        case (_, .meme): return s("Memes are unavailable in this version")
        }
    }

    /// VoiceOver's label once loaded: "{Kind}: {title}", or the kind alone
    /// without a title (and before loading).
    static func spokenLabel(kind: MediaKind, title: String?, bundle: Bundle = .main,
                            locale: Locale = .current) -> String {
        let title = title?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !title.isEmpty else { return kind.name(bundle: bundle, locale: locale) }
        return switch kind {
        case .gif: String(localized: "GIF: \(title)", bundle: bundle, locale: locale)
        case .sticker: String(localized: "Sticker: \(title)", bundle: bundle, locale: locale)
        case .clip: String(localized: "Clip: \(title)", bundle: bundle, locale: locale)
        case .meme: String(localized: "Meme: \(title)", bundle: bundle, locale: locale)
        }
    }

    /// The play button's hint.
    static func playHint(_ kind: MediaKind?) -> LocalizedStringKey {
        switch kind {
        case .sticker?: "Plays the sticker."
        case .clip?: "Plays the clip."
        default: "Plays the GIF."
        }
    }

    /// The speaker button's label (spec §7.1), nil where it does not show:
    /// only on a loaded clip, once it moves (a still clip starts muted).
    static func soundLabel(kind: MediaKind?, state: MediaLoad?, playing: Bool, sounding: Bool) -> LocalizedStringKey? {
        guard kind == .clip, state?.data != nil, playing else { return nil }
        return sounding ? "Turn sound off" : "Turn sound on"
    }

    /// A clip starts with sound on its own (`clip_sound` and auto-play,
    /// not loaded by a tap) once loaded and moving; never while loading
    /// (whether it will be still is known with its MP4), never a still one.
    /// A clip that loads or fails takes nothing from the one sounding.
    static func startsWithSound(kind: MediaKind?, state: MediaLoad?, autoSound: Bool, still: Bool) -> Bool {
        guard kind == .clip, autoSound, !still, state?.data != nil else { return false }
        return true
    }

    /// VoiceOver's hint for the bubble in `state` (spec GIF §7): off, which
    /// kind is off; "Double-tap to load" only where a tap loads now; nil
    /// otherwise.
    static func hintKey(_ state: MediaLoad?, kind: MediaKind?, now: Date) -> LocalizedStringKey? {
        switch state {
        case .off?:
            switch kind {
            case .sticker?: "Stickers are off"
            case .clip?: "Clips are off"
            case .meme?: "Memes are off"
            case .gif?, nil: "GIFs are off"
            }
        case .tapToLoad?, .failed?: "Double-tap to load"
        case .rateLimited(let until)? where now >= until: "Double-tap to load"
        default: nil
        }
    }

    /// The bubble's state for UI tests (`mediaBubble.<name>`).
    static func identifier(_ state: MediaLoad?) -> String {
        let name = switch state {
        case nil: "neutral"
        case .off?: "off"
        case .tapToLoad?: "tapToLoad"
        case .loading?: "loading"
        case .loaded?: "loaded"
        case .unavailable?: "unavailable"
        case .gone?: "gone"
        case .failed?: "failed"
        case .cannotLoad?: "cannotLoad"
        case .rateLimited?: "rateLimited"
        case .notConfigured?: "notConfigured"
        }
        return "mediaBubble.\(name)"
    }
}
