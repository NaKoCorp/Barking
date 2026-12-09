import BarkingKit
import SwiftUI
import XCTest
@testable import Barking

/// The voice bubble (plan Task 11; Review Focus 4): what it shows in each
/// phase, the reference a modified client may send, and what VoiceOver
/// says (pre-flight F18: the pure `VoiceBubble.spoken`, never a view).
@MainActor
final class VoiceBubbleTests: XCTestCase {
    private let fr = Locale(identifier: "fr")
    private let en = Locale(identifier: "en")
    private var defaults: UserDefaults!
    private var suite = ""

    override func setUp() async throws {
        suite = "test.\(UUID())"
        defaults = UserDefaults(suiteName: suite)
    }

    override func tearDown() async throws {
        defaults.removePersistentDomain(forName: suite)
    }

    // MARK: Helpers

    private func bundle(_ lang: String) throws -> Bundle {
        let path = try XCTUnwrap(Bundle.main.path(forResource: lang, ofType: "lproj"))
        return try XCTUnwrap(Bundle(path: path))
    }

    /// French puts a no-break space between a number and its unit.
    private func plain(_ text: String) -> String {
        text.replacingOccurrences(of: "\u{00A0}", with: " ").replacingOccurrences(of: "\u{202F}", with: " ")
    }

    private func player(_ engine: SilentEngine = SilentEngine()) -> VoicePlayer {
        let core = CoreService(device: FakeDevice(), runner: DirectRunner())
        return VoicePlayer(core: core, focus: AudioFocus { _ in }, engine: { engine }, defaults: defaults,
                           notifications: NotificationCenter())
    }

    private func voice(_ phase: AttachmentPhase, path: String? = "/tmp/voice.m4a", unplayed: Bool = false,
                       durationMs: UInt32? = 42_000, waveform: Data? = Data(repeating: 0x5A, count: 32),
                       mime: String = "audio/mp4", size: UInt64 = 64_000, done: UInt64 = 0,
                       asksLeft: UInt8 = 3) -> AttachmentInfo {
        AttachmentInfo(index: 0, kind: .voice, rawKind: 3, phase: phase, size: size, doneBytes: done, mime: mime,
                       width: 0, height: 0, durationMs: durationMs, waveform: waveform, fileName: nil,
                       blurhash: nil, path: path, holders: 3, expiresAt: 0, erasedAt: nil, originalBytes: nil,
                       stripped: 0, auto: true, asksLeft: asksLeft, unplayed: unplayed)
    }

    private func content(_ info: AttachmentInfo, outgoing: Bool = false, player: VoicePlayer? = nil)
        -> VoiceBubbleContent {
        VoiceBubble.content(info: info, local: nil, phase: AlbumPhase.of([info], preparing: false),
                            player: player, key: VoiceKey(messageId: 7, index: info.index), outgoing: outgoing)
    }

    // MARK: Tests

    func testReadyReceivedShowsDot() async throws {
        let p = player()
        let info = voice(.ready, unplayed: true)
        XCTAssertEqual(content(info, player: p), .play(durationMs: 42_000, unplayed: true))

        let track = try XCTUnwrap(VoiceBubble.track(info: info, messageId: 7, contact: "b", outgoing: false))
        await p.toggle(track)
        XCTAssertTrue(p.playedNow.contains(VoiceKey(messageId: 7, index: 0)))
        XCTAssertEqual(content(info, player: p), .play(durationMs: 42_000, unplayed: false),
                       "the dot goes at the first play")
    }

    func testOutgoingNeverDotted() {
        // Even a voice the core would call unplayed: mine is never dotted.
        XCTAssertEqual(content(voice(.sent, unplayed: true), outgoing: true, player: player()),
                       .play(durationMs: 42_000, unplayed: false))
        XCTAssertEqual(content(voice(.sent), outgoing: true), .play(durationMs: 42_000, unplayed: false))
    }

    func testTransferStates() {
        XCTAssertEqual(content(voice(.downloading, path: nil, done: 12_000)),
                       .transfer(.downloading(done: 12_000, total: 64_000)))
        // F17: my uploading voice has its file, yet shows the ring and cancel.
        XCTAssertEqual(content(voice(.uploading, done: 8_000), outgoing: true),
                       .transfer(.uploading(done: 8_000, total: 64_000)))
        let toDownload = content(voice(.toDownload, path: nil))
        XCTAssertEqual(toDownload, .transfer(.toDownload(total: 64_000)))
        XCTAssertEqual(VoiceBubble.defaultAction(toDownload, askOutcome: nil), .album(.download))
        XCTAssertEqual(VoiceBubble.tapAction(toDownload, askOutcome: nil), .download)
        XCTAssertEqual(content(voice(.failed, path: nil)), .failed)
        XCTAssertEqual(VoiceBubble.tapAction(.failed, askOutcome: nil), .retry)
        XCTAssertEqual(content(voice(.expired, path: nil, asksLeft: 2)), .expired(asksLeft: 2))
        XCTAssertEqual(VoiceBubble.tapAction(.expired(asksLeft: 2), askOutcome: nil), .askAgain)
        XCTAssertNil(VoiceBubble.tapAction(.expired(asksLeft: 2), askOutcome: .tooSoon))
        XCTAssertEqual(content(voice(.unavailable, path: nil)), .unavailable)
        // Sent, but my file is no longer here: nothing to play.
        XCTAssertEqual(content(voice(.sent, path: nil), outgoing: true), .unavailable)

        let local = LocalItem(id: UUID(), kind: .voice, width: 0, height: 0, blurhash: nil, durationMs: 5_000,
                              progress: nil, waveform: Data(repeating: 0x12, count: 32))
        XCTAssertEqual(VoiceBubble.content(info: nil, local: local, phase: .preparing(progress: nil), player: nil,
                                           key: nil, outgoing: true), .preparing)
    }

    func testLoneVoiceOnly() {
        let local = LocalItem(id: UUID(), kind: .voice, width: 0, height: 0, blurhash: nil, durationMs: 5_000,
                              progress: nil)
        XCTAssertEqual(VoiceBubble.lone(attachments: [], preparing: [local])?.local, local)
        XCTAssertEqual(VoiceBubble.lone(attachments: [voice(.ready)], preparing: nil)?.info, voice(.ready))
        // A voice among photos (a modified client) keeps D's tile in the album.
        let photo = AlbumPreviewPhotos.items(1, phase: .ready)[0]
        XCTAssertNil(VoiceBubble.lone(attachments: [photo, voice(.ready)], preparing: nil))
        XCTAssertNil(VoiceBubble.lone(attachments: [photo], preparing: nil))
        XCTAssertNil(VoiceBubble.lone(attachments: [], preparing: nil))
    }

    /// Review Focus 4: a modified client's reference.
    func testHostileReferenceDraws() throws {
        XCTAssertEqual(VoiceBubble.values(voice(.ready, waveform: nil), nil), [UInt8](repeating: 0, count: 64))
        XCTAssertEqual(VoiceBubble.values(voice(.ready, waveform: Data(repeating: 0xFF, count: 31)), nil),
                       [UInt8](repeating: 0, count: 64))
        XCTAssertEqual(VoiceBubble.values(voice(.ready), nil).prefix(2), [5, 10])
        XCTAssertEqual(content(voice(.ready, durationMs: nil)), .play(durationMs: nil, unplayed: false))
        XCTAssertEqual(VoiceBubble.shown(durationMs: 90_000, fileMs: 4_000), 4_000)
        XCTAssertEqual(VoiceBubble.shown(durationMs: 90_000, fileMs: nil), 90_000)
        XCTAssertNil(VoiceBubble.shown(durationMs: nil, fileMs: nil))

        // The MIME is never used for playback: its path plays as it is.
        let html = voice(.ready, path: "/tmp/v.m4a", mime: "text/html")
        XCTAssertEqual(content(html), .play(durationMs: 42_000, unplayed: false))
        let track = try XCTUnwrap(VoiceBubble.track(info: html, messageId: 7, contact: "b", outgoing: false))
        XCTAssertEqual(track.url, URL(fileURLWithPath: "/tmp/v.m4a"))
        XCTAssertEqual(track.key, VoiceKey(messageId: 7, index: 0))
        XCTAssertTrue(track.incoming)
        XCTAssertNil(VoiceBubble.track(info: voice(.downloading, path: nil), messageId: 7, contact: "b",
                                       outgoing: false))
    }

    /// A file that is not audio: the bubble says so; a tap starts it again.
    func testPlayFailureShown() async throws {
        let engine = SilentEngine()
        engine.refuses = true
        let p = player(engine)
        let info = voice(.ready)
        let key = VoiceKey(messageId: 7, index: 0)
        let track = try XCTUnwrap(VoiceBubble.track(info: info, messageId: 7, contact: "b", outgoing: false))
        XCTAssertFalse(VoiceBubble.playFailed(player: p, key: key))
        await p.toggle(track)
        XCTAssertTrue(VoiceBubble.playFailed(player: p, key: key))
        XCTAssertFalse(VoiceBubble.playFailed(player: p, key: VoiceKey(messageId: 8, index: 0)))
        engine.refuses = false
        await p.toggle(track)
        XCTAssertFalse(VoiceBubble.playFailed(player: p, key: key))
        XCTAssertTrue(VoiceBubble.isCurrent(player: p, key: key))
    }

    /// The finger's place on the waveform (shown while it scrubs, then
    /// sought); only a sideways drag scrubs, a vertical one scrolls.
    func testSeekFollowsTheFinger() {
        XCTAssertEqual(VoiceBubble.seekFraction(x: 96, width: 192), 0.5)
        XCTAssertEqual(VoiceBubble.seekFraction(x: -10, width: 192), 0)
        XCTAssertEqual(VoiceBubble.seekFraction(x: 500, width: 192), 1)
        XCTAssertEqual(VoiceBubble.seekFraction(x: 50, width: 0), 0)
        XCTAssertEqual(VoiceBubble.seekMs(fraction: 0.5, durationMs: 60_000), 30_000)
        XCTAssertEqual(VoiceBubble.seekMs(fraction: 1.2, durationMs: 60_000), 60_000)
        XCTAssertTrue(VoiceBubble.scrubs(CGSize(width: 20, height: 5)))
        XCTAssertTrue(VoiceBubble.scrubs(CGSize(width: -20, height: 5)))
        XCTAssertFalse(VoiceBubble.scrubs(CGSize(width: 5, height: 30)))
        XCTAssertFalse(VoiceBubble.scrubs(CGSize(width: 10, height: -10)))
        // T11: classified as a scrub on the way, it commits even though it
        // ended vertical; a drag never classified does not.
        let start = CGPoint(x: 30, y: 12)
        XCTAssertTrue(VoiceBubble.commits(CGSize(width: 5, height: 40), start: start, scrubStart: start))
        XCTAssertFalse(VoiceBubble.commits(CGSize(width: 5, height: 40), start: start, scrubStart: nil))
        XCTAssertFalse(VoiceBubble.commits(CGSize(width: 5, height: 40), start: start,
                                           scrubStart: CGPoint(x: 31, y: 12)), "an earlier, cancelled drag")
        XCTAssertTrue(VoiceBubble.commits(CGSize(width: 40, height: 5), start: start, scrubStart: nil))
        XCTAssertEqual(VoiceBubble.adjusted(positionMs: 3_000, by: -5_000, durationMs: 60_000), 0)
        XCTAssertEqual(VoiceBubble.adjusted(positionMs: 58_000, by: 5_000, durationMs: 60_000), 60_000)
        XCTAssertEqual(VoiceBubble.adjusted(positionMs: 10_000, by: 5_000, durationMs: 60_000), 15_000)
    }

    /// F18 and F22: the label speaks the duration in words.
    func testSpokenLabel() throws {
        let fb = try bundle("fr"), eb = try bundle("en")
        let unplayed = VoiceBubbleContent.play(durationMs: 42_000, unplayed: true)
        let idle = VoiceBubble.spoken(content: unplayed, durationMs: 42_000, current: false, playing: false,
                                      positionMs: 0, rate: .normal, bundle: fb, locale: fr)
        XCTAssertEqual(idle.label, VoiceText.spokenLabel(durationMs: 42_000, unplayed: true, bundle: fb, locale: fr))
        XCTAssertEqual(plain(idle.label), "Message vocal, 42 secondes, non écouté")
        XCTAssertEqual(idle.value, "")
        XCTAssertEqual(idle.actions, ["Lire"], "no speed off the current voice")

        let playing = VoiceBubble.spoken(content: .play(durationMs: 42_000, unplayed: false), durationMs: 42_000,
                                         current: true, playing: true, positionMs: 3_000, rate: .fast,
                                         bundle: fb, locale: fr)
        XCTAssertEqual(playing.value, "en lecture")
        XCTAssertEqual(playing.actions, ["Pause", "Vitesse 1,5×"])

        let paused = VoiceBubble.spoken(content: .play(durationMs: 42_000, unplayed: false), durationMs: 42_000,
                                        current: true, playing: false, positionMs: 12_000, rate: .normal,
                                        bundle: fb, locale: fr)
        XCTAssertEqual(plain(paused.value), "en pause, 12 secondes")
        XCTAssertTrue(paused.actions.contains("Vitesse 1×"))
        XCTAssertFalse(paused.actions.contains("Annuler"))

        let english = VoiceBubble.spoken(content: .play(durationMs: 42_000, unplayed: false), durationMs: 42_000,
                                         current: true, playing: true, positionMs: 0, rate: .fast, bundle: eb,
                                         locale: en)
        XCTAssertEqual(plain(english.label), "Voice message, 42 seconds")
        XCTAssertEqual(english.actions, ["Pause", "Speed 1.5×"])

        // "Annuler" only for a transfer.
        let uploading = VoiceBubble.spoken(content: .transfer(.uploading(done: 12 << 10, total: 48 << 10)),
                                           durationMs: 42_000, current: false, playing: false, positionMs: 0,
                                           rate: .normal, bundle: fb, locale: fr)
        XCTAssertEqual(uploading.actions, ["Annuler"])
        XCTAssertEqual(plain(uploading.label), "Message vocal, 42 secondes")
        XCTAssertTrue(uploading.value.hasPrefix("envoi, "))
        let toDownload = VoiceBubble.spoken(content: .transfer(.toDownload(total: 48 << 10)), durationMs: 42_000,
                                            current: false, playing: false, positionMs: 0, rate: .normal,
                                            bundle: fb, locale: fr)
        XCTAssertEqual(toDownload.actions, ["Télécharger"])
        XCTAssertEqual(toDownload.value, "à télécharger")
        for other: VoiceBubbleContent in [.failed, .expired(asksLeft: 2), .unavailable, .preparing] {
            let spoken = VoiceBubble.spoken(content: other, durationMs: 42_000, current: false, playing: false,
                                            positionMs: 0, rate: .normal, bundle: fb, locale: fr)
            XCTAssertFalse(spoken.actions.contains("Annuler"), "\(other)")
            XCTAssertFalse(spoken.value.isEmpty, "\(other)")
        }
        XCTAssertEqual(VoiceBubble.spoken(content: .failed, durationMs: nil, current: false, playing: false,
                                          positionMs: 0, rate: .normal, bundle: fb, locale: fr).actions,
                       ["Réessayer"])
        XCTAssertEqual(VoiceBubble.spoken(content: .expired(asksLeft: 2), durationMs: nil, current: false,
                                          playing: false, positionMs: 0, rate: .normal, bundle: fb,
                                          locale: fr).actions, ["Demander à nouveau"])
        XCTAssertEqual(VoiceBubble.spoken(content: .expired(asksLeft: 2), durationMs: nil, current: false,
                                          playing: false, positionMs: 0, rate: .normal, askOutcome: .tooSoon,
                                          bundle: fb, locale: fr).actions, [])
    }

    /// What VoiceOver's double-tap does, and says it does.
    func testDefaultAction() {
        XCTAssertEqual(VoiceBubble.defaultAction(.play(durationMs: 1, unplayed: true), askOutcome: nil), .toggle)
        XCTAssertNil(VoiceBubble.defaultAction(.transfer(.uploading(done: 1, total: 2)), askOutcome: nil),
                     "a cancel is a named action only")
        XCTAssertEqual(VoiceBubble.defaultAction(.failed, askOutcome: nil), .album(.retry))
        XCTAssertNil(VoiceBubble.defaultAction(.unavailable, askOutcome: nil))
        XCTAssertNil(VoiceBubble.defaultAction(.preparing, askOutcome: nil))
        XCTAssertEqual(VoiceBubble.identifier(.play(durationMs: nil, unplayed: false)), "voiceBubble.play")
        XCTAssertEqual(VoiceBubble.identifier(.transfer(.uploading(done: 0, total: 1))), "voiceBubble.uploading")
    }

    /// C#2, Review Focus 4: a play failure takes the meta line's slot; no
    /// row is added, so the bubble keeps its height.
    func testVoiceErrorKeepsHeight() throws {
        let ready = content(voice(.ready))
        XCTAssertEqual(VoiceBubble.rows(ready, failed: false), [.waveform, .meta(.state)])
        XCTAssertEqual(VoiceBubble.rows(ready, failed: true), [.waveform, .meta(.error)])
        // Only a playable voice can fail to play; a transfer keeps its line.
        XCTAssertEqual(VoiceBubble.rows(.failed, failed: true), [.waveform, .meta(.state)])
        XCTAssertEqual(VoiceBubble.errorText(bundle: try bundle("fr"), locale: fr), "Lecture impossible")
        XCTAssertEqual(VoiceBubble.errorText(bundle: try bundle("en"), locale: en), "Couldn’t play")
    }

    /// The bubble's laid-out height, 390 pt wide, at `size`.
    private func height(_ info: AttachmentInfo, player: VoicePlayer, size: DynamicTypeSize,
                        outgoing: Bool = false) -> CGFloat {
        let bubble = VoiceBubble(info: info, local: nil, messageId: 7, contact: "b", outgoing: outgoing,
                                 phase: AlbumPhase.of([info], preparing: false), caption: "", onAction: { _ in })
            .environment(player)
            .environment(\.dynamicTypeSize, size)
            .environment(\.locale, fr)
        let host = UIHostingController(rootView: bubble)
        return host.sizeThatFits(in: CGSize(width: 390, height: CGFloat.greatestFiniteMagnitude)).height
    }

    /// Review Important 1 and the controller's rulings (C#2, C#7): rendered,
    /// the bubble keeps its height when it starts playing (the dot goes, the
    /// speed comes), at the default size and at AX3. At the default size,
    /// a play failure and the transfer states keep it too; from AX1 they
    /// wrap and may grow that one bubble (ruling (c)).
    func testVoiceHeightSteadyWhenPlayed() async throws {
        let unplayed = voice(.ready, unplayed: true)
        let track = try XCTUnwrap(VoiceBubble.track(info: unplayed, messageId: 7, contact: "b", outgoing: false))
        for size in [DynamicTypeSize.large, .accessibility3] {
            let p = player()
            let before = height(unplayed, player: p, size: size)
            // Incoming: to download, downloading, then ready.
            let toDownload = height(voice(.toDownload, path: nil, size: 48 << 20), player: p, size: size)
            let downloading = height(voice(.downloading, path: nil, size: 48 << 20, done: 12 << 20), player: p,
                                     size: size)
            if size == .large {
                XCTAssertEqual(toDownload, before, accuracy: 0.5, "to download at \(size)")
                XCTAssertEqual(downloading, before, accuracy: 0.5, "downloading at \(size)")
            } else {
                // Ruling (c): from AX1 the line wraps and may grow its bubble.
                XCTAssertGreaterThanOrEqual(downloading, before, "the progress wraps, never cut, at \(size)")
                XCTAssertGreaterThanOrEqual(toDownload, downloading, "to download wraps, never cut, at \(size)")
            }
            await p.toggle(track)
            XCTAssertTrue(VoiceBubble.isCurrent(player: p, key: VoiceKey(messageId: 7, index: 0)))
            XCTAssertEqual(height(unplayed, player: p, size: size), before, accuracy: 0.5, "playing at \(size)")
            guard size == .large else { continue }
            let engine = SilentEngine()
            engine.refuses = true
            let broken = player(engine)
            await broken.toggle(track)
            XCTAssertTrue(VoiceBubble.playFailed(player: broken, key: VoiceKey(messageId: 7, index: 0)))
            XCTAssertEqual(height(unplayed, player: broken, size: size), before, accuracy: 0.5, "failed at \(size)")
        }
        // Mine: uploading, then sent.
        for size in [DynamicTypeSize.large, .accessibility3] {
            let p = player()
            let uploading = height(voice(.uploading, size: 48 << 10, done: 12 << 10), player: p, size: size,
                                   outgoing: true)
            let sent = height(voice(.sent), player: p, size: size, outgoing: true)
            if size == .large {
                XCTAssertEqual(uploading, sent, accuracy: 0.5, "uploading at \(size)")
            } else {
                // Ruling (c): from AX1 the transfer line wraps and may grow its bubble.
                XCTAssertGreaterThanOrEqual(uploading, sent, "the progress wraps, never cut, at \(size)")
            }
        }
        // Only an expired voice's two pieces stack, and only at AX sizes.
        XCTAssertFalse(VoiceBubble.stacks(.play(durationMs: 1, unplayed: true), wraps: true))
        XCTAssertTrue(VoiceBubble.stacks(.expired(asksLeft: 3), wraps: true))
        XCTAssertFalse(VoiceBubble.stacks(.expired(asksLeft: 3), wraps: false))
    }

    /// Ruling (c): from AX1 a transfer line wraps instead of being cut.
    /// At AX5, the largest size (stricter than the rendered tests' AX3),
    /// every unbreakable piece of it (a word, a figure) fits its line on
    /// its own, in the font it is drawn in, so wrapping never has to break
    /// or truncate a word; the rendered tests show that it wraps.
    /// Beside the control, « télécharger » did not (211 pt in 192).
    func testTransferLinesUncutAtAX5() throws {
        let traits = UITraitCollection(preferredContentSizeCategory: .accessibilityExtraExtraExtraLarge)
        let words = UIFont.preferredFont(forTextStyle: .footnote, compatibleWith: traits)
        let fira = try XCTUnwrap(UIFont(name: "FiraCode-Regular", size: 12))
        let figures = UIFontMetrics(forTextStyle: .caption1).scaledFont(for: fira, compatibleWith: traits)
        func widest(_ text: String, _ font: UIFont) -> CGFloat {
            text.split(whereSeparator: \.isWhitespace)
                .map { (String($0) as NSString).size(withAttributes: [.font: font]).width }.max() ?? 0
        }
        // From AX1 the meta line spans the bubble, under its control.
        let voiceColumn = VoiceBubble.metaWidth(wraps: true)
        let fileColumn = FileBubble.metaWidth(wraps: true)
        for (lang, locale) in [("fr", fr), ("en", en)] {
            let strings = try bundle(lang)
            let progress = VoiceBubble.transferMeta(durationMs: 42_000, done: 12 << 20, total: 48 << 20,
                                                    bundle: strings, locale: locale)
            XCTAssertLessThanOrEqual(widest(progress, figures), voiceColumn, "\(lang) voice progress")
            let file = "PDF · " + ByteText.progress(done: 12 << 20, total: 48 << 20, bundle: strings, locale: locale)
            XCTAssertLessThanOrEqual(widest(file, figures), fileColumn, "\(lang) file progress")
            let tap = String(localized: "Tap to download · %@", bundle: strings, locale: locale)
            XCTAssertLessThanOrEqual(widest(tap, words), voiceColumn, "\(lang) tap to download")
            XCTAssertLessThanOrEqual(widest(ByteText.size(48 << 20, bundle: strings, locale: locale), figures),
                                     voiceColumn, "\(lang) size")
        }
    }

    /// H-V14: while it goes up or down, the duration comes first, then the
    /// progress, on one line.
    func testUploadMetaShowsDuration() throws {
        let strings = try bundle("fr")
        XCTAssertEqual(plain(VoiceBubble.transferMeta(durationMs: 42_000, done: 12 << 10, total: 48 << 10,
                                                      bundle: strings, locale: fr)), "0:42 · 12 / 48 Ko")
        XCTAssertEqual(plain(VoiceBubble.transferMeta(durationMs: nil, done: 12 << 10, total: 48 << 10,
                                                      bundle: strings, locale: fr)), "12 / 48 Ko")
        XCTAssertEqual(VoiceBubble.transferMeta(durationMs: 3_000, done: 0, total: 45 << 10, bundle: try bundle("en"),
                                                locale: en), "0:03 · 0 / 45 KB")
    }
}

/// An engine that plays nothing; it can refuse a file, as for one that is
/// not audio.
@MainActor
private final class SilentEngine: VoicePlaybackEngine {
    var onEnded: (@MainActor () -> Void)?
    var onFailed: (@MainActor () -> Void)?
    var refuses = false
    private(set) var positionMs: UInt32 = 0

    struct NotAudio: Error {}

    func load(_ url: URL) throws -> UInt32 {
        guard !refuses else { throw NotAudio() }
        return 42_000
    }

    func play(rate: Float) -> Bool { true }
    func pause() {}
    func seek(toMs ms: UInt32) { positionMs = ms }
    func stop() {}
}
