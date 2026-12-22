import SwiftUI
import UIKit
import XCTest
@testable import Barking

final class DesignSystemTests: XCTestCase {
    private let styles: [UIUserInterfaceStyle] = [.light, .dark]

    private func color(_ name: String, _ style: UIUserInterfaceStyle) -> UIColor {
        let traits = UITraitCollection(userInterfaceStyle: style)
        guard let c = UIColor(named: name, in: Bundle.main, compatibleWith: traits) else {
            XCTFail("missing color \(name)")
            return .clear
        }
        return c.resolvedColor(with: traits)
    }

    /// WCAG relative luminance contrast ratio.
    static func ratio(_ a: UIColor, _ b: UIColor) -> Double {
        func lum(_ c: UIColor) -> Double {
            var r: CGFloat = 0, g: CGFloat = 0, bl: CGFloat = 0, al: CGFloat = 0
            c.getRed(&r, green: &g, blue: &bl, alpha: &al)
            func ch(_ v: CGFloat) -> Double {
                let v = Double(v)
                return v <= 0.03928 ? v / 12.92 : pow((v + 0.055) / 1.055, 2.4)
            }
            return 0.2126 * ch(r) + 0.7152 * ch(g) + 0.0722 * ch(bl)
        }
        let (l1, l2) = (lum(a), lum(b))
        return (max(l1, l2) + 0.05) / (min(l1, l2) + 0.05)
    }

    func testEveryTextPairPassesContrast() {
        var pairs: [(String, String)] = []
        for text in ["fg", "fgMuted", "fgSoft", "accent"] {
            for ground in ["surface", "surfaceCard", "surfaceAlt"] { pairs.append((text, ground)) }
        }
        pairs += [("fgMuted", "field"), ("fg", "segment"), ("bannerFg", "bannerBg"), ("warnFg", "warnBg"), ("ok", "okBg"), ("danger", "surfaceCard")]
        for style in styles {
            for (t, g) in pairs {
                let r = Self.ratio(color(t, style), color(g, style))
                XCTAssertGreaterThanOrEqual(r, 4.5, "\(t) on \(g) in \(style == .dark ? "dark" : "light"): \(r)")
            }
            let white = Self.ratio(.white, color("accentFill", style))
            XCTAssertGreaterThanOrEqual(white, 4.5, "white on accentFill")
        }
    }

    /// Pairs added by the UI review (B1): the third text tier on every
    /// ground, the disabled state, status words, tags and the terminal block.
    func testUIReviewPairsPassContrast() {
        let pairs: [(String, String)] = [
            ("fgSoft", "field"), ("fgDisabled", "fillDisabled"),
            ("terminalFg", "terminalBg"), ("accent", "wash"), ("fgMuted", "field"),
            ("ok", "surface"), ("ok", "surfaceCard"), ("warnFg", "surface"), ("warnFg", "surfaceCard"),
            ("danger", "surface"), ("danger", "surfaceCard"), ("fgSoft", "surface"), ("fgSoft", "surfaceCard"),
            // B2: text in a field, its trailing action, the segmented control.
            ("fg", "field"), ("accent", "field"), ("fg", "segment"), ("fgMuted", "field"), ("ok", "surface"),
        ]
        for style in styles {
            for (t, g) in pairs {
                let r = Self.ratio(color(t, style), color(g, style))
                XCTAssertGreaterThanOrEqual(r, 4.5, "\(t) on \(g) in \(style == .dark ? "dark" : "light"): \(r)")
            }
            // The switch knob is white on the tint (never the light purple).
            XCTAssertGreaterThanOrEqual(Self.ratio(.white, color("toggleOn", style)), 4.5, "white on toggleOn")
            // Non-text: the focus ring stands out from the grounds (3:1).
            for g in ["surface", "surfaceCard", "field"] {
                XCTAssertGreaterThanOrEqual(Self.ratio(color("focusRing", style), color(g, style)), 3, "focusRing on \(g)")
            }
        }
    }

    /// The dots that carry meaning (a route, a node, a message, a transport)
    /// stand out from the sky's ground, and a control's outline from the
    /// grounds a control sits on (3:1, non-text), and from the selected
    /// segment it surrounds.
    func testSkyDotsAndControlOutlinesPassContrast() {
        let dots: [(String, Color)] = [
            ("ahead", DotSkyColor.ahead), ("route", DotSkyColor.route), ("node", DotSkyColor.node), ("lit", DotSkyColor.lit),
            ("ble", DotSkyColor.ble), ("wifi", DotSkyColor.wifi), ("lora", DotSkyColor.lora), ("net", DotSkyColor.net),
        ]
        for style in styles {
            let mode = style == .dark ? "dark" : "light"
            for (name, dot) in dots {
                let r = Self.ratio(resolved(dot, style), color("surface", style))
                XCTAssertGreaterThanOrEqual(r, 3, "\(name) on surface in \(mode): \(r)")
            }
            for ground in ["surface", "surfaceWelcome", "surfaceCard", "surfaceAlt", "field", "segment"] {
                let r = Self.ratio(resolved(DotSkyColor.borderControl, style), color(ground, style))
                XCTAssertGreaterThanOrEqual(r, 3, "borderControl on \(ground) in \(mode): \(r)")
            }
        }
    }

    /// §6 token values: the dark third tier, and a segmented thumb that is
    /// no longer purple (purple stays for actions).
    func testUIReviewTokenValues() {
        func hex(_ c: UIColor) -> String {
            var r: CGFloat = 0, g: CGFloat = 0, b: CGFloat = 0, a: CGFloat = 0
            c.getRed(&r, green: &g, blue: &b, alpha: &a)
            return String(format: "#%02X%02X%02X", Int((r * 255).rounded()), Int((g * 255).rounded()), Int((b * 255).rounded()))
        }
        XCTAssertEqual(hex(color("fgSoft", .dark)), "#9A90B2")
        XCTAssertEqual(hex(color("segment", .dark)), "#1B1524")
        XCTAssertEqual(hex(color("fillDisabled", .light)), hex(color("field", .light)))
        XCTAssertEqual(hex(color("fillDisabled", .dark)), hex(color("field", .dark)))
        XCTAssertEqual(hex(color("toggleOn", .dark)), "#6640AF")
        XCTAssertEqual(hex(color("terminalBg", .light)), "#0B0910")
    }

    func testFiraCodeIsRegistered() {
        for name in ["FiraCode-Regular", "FiraCode-Medium", "FiraCode-SemiBold"] {
            XCTAssertNotNil(UIFont(name: name, size: 15), name)
        }
    }

    func testAvatarPaletteIsStableAndReadable() {
        let fp = "zab2-2ccf-kzfa-fsms"
        XCTAssertEqual(AvatarPalette.index(for: fp), AvatarPalette.index(for: fp))
        for style in styles {
            for pair in AvatarPalette.pairs {
                let r = Self.ratio(color(pair.text, style), color(pair.fill, style))
                XCTAssertGreaterThanOrEqual(r, 4.5, "\(pair.text) on \(pair.fill)")
            }
        }
    }

    // MARK: Partie H: the scrim and the ring

    /// `top` (with its alpha) laid over the opaque `ground`.
    private static func composite(_ top: UIColor, over ground: UIColor) -> UIColor {
        var (r, g, b, a): (CGFloat, CGFloat, CGFloat, CGFloat) = (0, 0, 0, 0)
        var (gr, gg, gb, ga): (CGFloat, CGFloat, CGFloat, CGFloat) = (0, 0, 0, 0)
        top.getRed(&r, green: &g, blue: &b, alpha: &a)
        ground.getRed(&gr, green: &gg, blue: &gb, alpha: &ga)
        return UIColor(red: r * a + gr * (1 - a), green: g * a + gg * (1 - a), blue: b * a + gb * (1 - a), alpha: 1)
    }

    private func resolved(_ color: Color, _ style: UIUserInterfaceStyle) -> UIColor {
        UIColor(color).resolvedColor(with: UITraitCollection(userInterfaceStyle: style))
    }

    /// H-V1: text on a photo sits on the scrim. Over the brightest photo
    /// (pure white), `onMedia` on it still reads at 4.5:1.
    func testScrimTextContrast() {
        for style in styles {
            let ground = Self.composite(resolved(.scrim, style), over: .white)
            let r = Self.ratio(resolved(.onMedia, style), ground)
            XCTAssertGreaterThanOrEqual(r, 4.5, "onMedia on scrim over white: \(r)")
            XCTAssertEqual(resolved(.scrim, style).cgColor.alpha, 0.6, accuracy: 0.001)
            XCTAssertEqual(resolved(.scrimSoft, style).cgColor.alpha, 0.25, accuracy: 0.001)
        }
    }

    /// H-V6: the neutral ring of a voice or file bubble. Its progress and
    /// glyph stand out from its disc (3:1, non-text) in both themes.
    func testNeutralRingContrast() {
        for style in styles {
            let mode = style == .dark ? "dark" : "light"
            // Incoming: `accent` on `surfaceAlt`.
            let incoming = RingStyle.neutral(outgoing: false)
            let disc = resolved(incoming.fill, style)
            XCTAssertGreaterThanOrEqual(Self.ratio(resolved(incoming.progress, style), disc), 3,
                                        "incoming progress in \(mode)")
            XCTAssertGreaterThanOrEqual(Self.ratio(color("accent", style), color("surfaceAlt", style)), 3,
                                        "accent on surfaceAlt in \(mode)")
            XCTAssertGreaterThanOrEqual(Self.ratio(resolved(incoming.glyph, style), disc), 3, "incoming glyph in \(mode)")
            // Outgoing: `onMedia` on its disc, itself over `accentFill`.
            let outgoing = RingStyle.neutral(outgoing: true)
            let fill = color("accentFill", style)
            XCTAssertGreaterThanOrEqual(Self.ratio(resolved(.onMedia, style), fill), 3, "onMedia on accentFill in \(mode)")
            let outDisc = Self.composite(resolved(outgoing.fill, style), over: fill)
            XCTAssertGreaterThanOrEqual(Self.ratio(resolved(outgoing.progress, style), outDisc), 3,
                                        "outgoing progress in \(mode)")
            XCTAssertGreaterThanOrEqual(Self.ratio(resolved(outgoing.glyph, style), outDisc), 3,
                                        "outgoing glyph in \(mode)")
            // The media ring is today's: on the scrim.
            XCTAssertEqual(resolved(RingStyle.media.fill, style), resolved(.scrim, style))
        }
    }

    /// H-V4, H-V11: the waveform's unplayed part (non-text) reads at 3:1 on
    /// its ground in both themes: the incoming card, the outgoing
    /// `accentFill`, and the composer (its `surface`, and the row's
    /// `surfaceAlt`). The played part too. One neutral style.
    func testWaveformRestContrast() {
        let cases: [(WaveformStyle, String)] = [
            (.bubble(outgoing: false), "surfaceCard"), (.bubble(outgoing: true), "accentFill"),
            (.neutral, "surface"), (.neutral, "surfaceAlt"),
        ]
        for style in styles {
            let mode = style == .dark ? "dark" : "light"
            for (wave, name) in cases {
                let ground = color(name, style)
                let rest = Self.composite(resolved(wave.rest, style), over: ground)
                let r = Self.ratio(rest, ground)
                XCTAssertGreaterThanOrEqual(r, 3, "\(wave) rest on \(name) in \(mode): \(r)")
                let played = Self.composite(resolved(wave.played, style), over: ground)
                XCTAssertGreaterThanOrEqual(Self.ratio(played, ground), 3, "\(wave) played on \(name) in \(mode)")
                // Controller ruling (review Important 2): the progress shows,
                // the played part apart from the rest.
                let apart = Self.ratio(played, rest)
                XCTAssertGreaterThanOrEqual(apart, 1.5, "\(wave) played vs rest on \(name) in \(mode): \(apart)")
            }
            // The composer draws the incoming bubble's colours.
            XCTAssertEqual(resolved(WaveformStyle.neutral.rest, style),
                           resolved(WaveformStyle.bubble(outgoing: false).rest, style))
            XCTAssertEqual(resolved(WaveformStyle.neutral.played, style), resolved(.accent, style))
            XCTAssertEqual(resolved(WaveformStyle.bubble(outgoing: true).rest, style).cgColor.alpha, 0.6,
                           accuracy: 0.001)
            XCTAssertEqual(resolved(WaveformStyle.neutral.rest, style).cgColor.alpha, 0.65, accuracy: 0.001)
        }
    }


    // MARK: Motion (C#4, C#5, C#6, H-V23)

    /// A curve spelled outside `Motion.swift`: any system curve by name,
    /// called or bare (`.spring`, `.easeOut`, `.linear`, `.bouncy`…, which
    /// have no other common meaning in SwiftUI), and `.default` where it is
    /// an animation (`Animation.default`, `withAnimation(.default)`,
    /// `.animation(.default, …)`, `Motion.gated(.default, …)`,
    /// `barkingAnimation(.default, …)`, `let a: Animation = .default`).
    nonisolated(unsafe) static let curve = try! NSRegularExpression(pattern:
        #"\.(spring|interpolatingSpring|interactiveSpring|easeIn|easeOut|easeInOut|linear|bouncy|snappy|smooth|timingCurve)\b"#
        + #"|\bAnimation\s*\.default\b|(animation|Animation|gated)\(\s*\.default\b|Animation\??\s*=\s*\.default\b"#)
    /// An animation set by hand: `withAnimation` (with or without an
    /// argument), the `.animation` modifier on any receiver (not a
    /// `TimelineView(.animation(…))` schedule), `Transaction(animation:)` and
    /// `….animation = …` (but `= nil`). It must go through `Motion.gated`
    /// (dropped under Reduce Motion) or `Motion.fade`.
    nonisolated(unsafe) static let animated = try! NSRegularExpression(pattern:
        #"\bwithAnimation\s*[({]|(?<!TimelineView\()\.animation\s*\((?!\s*nil\b)|\bTransaction\(\s*animation\s*:|\.animation\s*=(?!=)(?!\s*nil\b)"#)
    /// A gate held open by hand: `Motion.gated(…, reduceMotion: false)`
    /// keeps an animation under Reduce Motion; `Motion.fade` is the one
    /// named case, anything else needs a whitelist entry.
    nonisolated(unsafe) static let forcedOpen = try! NSRegularExpression(pattern: #"Motion\.gated\(.*reduceMotion\s*:\s*false"#)

    /// The allowed exceptions, by file and the exact text of the line:
    /// - the recording dot's slow repeating pulse (the one pulse of the
    ///   constraints);
    /// - the viewer's pull springing back on release: under Reduce Motion
    ///   the photo does not follow the pull (its offset stays 0), so there
    ///   is nothing to move back.
    /// Anything else uses a `Motion` token, gated. Out of scope: transitions
    /// (`.transition(.scale…)`, `.move`) and `scaleEffect`, which only move
    /// under one of the gated animations above (at once under Reduce Motion).
    static let motionWhitelist: [(file: String, line: String)] = [
        ("VoiceComposer.swift", "withAnimation(.easeInOut(duration: 1).repeatForever(autoreverses: true)) { dim = true }"),
        ("PhotoViewer.swift",
         "@GestureState(resetTransaction: Transaction(animation: Motion.gated(Motion.feedback, reduceMotion: false)))"),
    ]

    /// The offences on one line: a curve, an animation not gated, a gate
    /// held open.
    static func motionViolations(in line: String) -> [String] {
        let range = NSRange(line.startIndex..., in: line)
        var found: [String] = []
        if curve.firstMatch(in: line, range: range) != nil { found.append("curve") }
        if animated.firstMatch(in: line, range: range) != nil,
           !line.contains("Motion.gated(") && !line.contains("Motion.fade") {
            found.append("ungated")
        }
        if forcedOpen.firstMatch(in: line, range: range) != nil { found.append("reduceMotion: false") }
        return found
    }

    /// One file's offences ("name:line: kinds: text"), whitelisted lines
    /// apart, and the whitelist entries it used.
    static func motionScan(_ text: String, file: String) -> (violations: [String], whitelisted: Set<Int>) {
        guard file != "Motion.swift" else { return ([], []) }
        var violations: [String] = []
        var whitelisted = Set<Int>()
        for (number, line) in text.components(separatedBy: "\n").enumerated() {
            let found = motionViolations(in: line)
            guard !found.isEmpty else { continue }
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if let index = motionWhitelist.firstIndex(where: { $0.file == file && $0.line == trimmed }) {
                whitelisted.insert(index)
                continue
            }
            violations.append("\(file):\(number + 1): \(found.joined(separator: ", ")): \(trimmed)")
        }
        return (violations, whitelisted)
    }

    /// The guard itself, pinned: each form it must catch, in a sample
    /// source, and the forms the app uses that it must let through.
    func testMotionFixtureCatchesEveryForm() {
        let caught = [
            // Curves, called or bare, gated or not.
            ".animation(.spring(response: 0.3), value: x)", "withAnimation(.easeInOut) { }",
            ".animation(.linear(duration: 1), value: x)", "Animation.interpolatingSpring(stiffness: 1, damping: 1)",
            "static let a: Animation = .easeOut(duration: 0.2)", "withAnimation(.bouncy) { }",
            "Motion.gated(.spring, reduceMotion: reduceMotion)", "Motion.gated(.easeOut, reduceMotion: r)",
            "Motion.gated(.easeIn, reduceMotion: r)", "Motion.gated(.linear, reduceMotion: r)",
            ".barkingAnimation(.default, value: x)", ".barkingAnimation(.spring, value: x)",
            "static let a: Animation = .spring", "let a: Animation = .default", "let a = Animation.default",
            ".animation(.default, value: x)", "withAnimation(.default) { }", "Motion.gated(.default, reduceMotion: r)",
            ".animation(.snappy(duration: 0.2), value: x)", "withAnimation(.smooth) { }",
            // Animations not gated.
            "withAnimation { shown = true }", "withAnimation{ shown = true }", "withAnimation() { shown = true }",
            "withAnimation(Motion.feedback) { shown = true }", ".animation(Motion.enter, value: x)",
            "content.animation(Motion.feedback, value: x)", "view.animation(Motion.enter, value: x)",
            "Transaction(animation: Motion.feedback)", "$0.animation = Motion.feedback",
            "transaction.animation = Motion.enter",
            // A gate held open.
            "withAnimation(Motion.gated(Motion.feedback, reduceMotion: false)) { }",
        ]
        for line in caught {
            let source = "struct V: View {\n    var body: some View {\n        \(line)\n    }\n}\n"
            XCTAssertEqual(Self.motionScan(source, file: "Sample.swift").violations.count, 1, "not caught: \(line)")
        }
        let allowed = [
            "withAnimation(Motion.gated(Motion.feedback, reduceMotion: reduceMotion)) { }",
            ".animation(Motion.gated(Motion.enter, reduceMotion: reduceMotion), value: x)",
            "withAnimation(Motion.fade) { shown = true }", ".animation(Motion.fade, value: barsShown)",
            ".barkingAnimation(Motion.feedback, value: x)", ".barkingAnimation(Motion.enter, value: x)",
            "TimelineView(.animation(minimumInterval: 1 / 30, paused: paused)) { t in",
            "TimelineView(.animation(paused: reduceMotion || Motion.testsOff)) { context in",
            ".animation(highlighted ? nil : Motion.gated(Motion.highlight, reduceMotion: r), value: h)",
            ".animation(nil, value: x)", ".transaction { $0.animation = nil }",
            "Transaction(animation: Motion.gated(Motion.feedback, reduceMotion: reduceMotion))",
            "withTransaction(Motion.cover(reduceMotion: reduceMotion)) { viewing = viewer }",
            "Image(decorative: i, scale: 1).interpolation(.medium)", "FileManager.default.temporaryDirectory",
            ".accessibilityAction(.default, toggle)", "NotificationCenter.default.addObserver(",
            "LinkCountdown.of(now: d, expiry: e, reduceMotion: false)",
        ]
        for line in allowed {
            XCTAssertEqual(Self.motionScan(line, file: "Sample.swift").violations, [], "false positive: \(line)")
        }
        // Motion.swift holds the tokens; a whitelisted line passes only in its file.
        XCTAssertEqual(Self.motionScan("static let enter: Animation = .easeOut(duration: 0.25)", file: "Motion.swift")
            .violations, [])
        let dot = Self.motionWhitelist[0].line
        XCTAssertEqual(Self.motionScan("    " + dot, file: "VoiceComposer.swift").violations, [])
        XCTAssertEqual(Self.motionScan(dot, file: "Other.swift").violations.count, 1)
    }

    /// One motion curve (spec partie H "Mouvement"): every animation of the
    /// app and the share extension is a `Motion` token, gated by Reduce
    /// Motion; the tokens live in `Motion.swift` alone.
    func testMotionHasOneCurve() throws {
        let apple = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
        var files: [(name: String, text: String)] = []
        for dir in ["Barking", "ShareExtension"] {
            let root = apple.appendingPathComponent(dir)
            guard let walker = FileManager.default.enumerator(at: root, includingPropertiesForKeys: nil) else {
                throw XCTSkip("sources not readable at \(root.path)")
            }
            files += try walker.compactMap { $0 as? URL }.filter { $0.pathExtension == "swift" }
                .map { ($0.lastPathComponent, try String(contentsOf: $0, encoding: .utf8)) }
        }
        XCTAssertTrue(files.contains { $0.name == "Motion.swift" }, "DesignSystem not scanned")
        XCTAssertTrue(files.contains { $0.name == "ShareView.swift" }, "ShareExtension not scanned")
        var whitelisted = Set<Int>()
        for file in files {
            let scan = Self.motionScan(file.text, file: file.name)
            scan.violations.forEach { XCTFail($0) }
            whitelisted.formUnion(scan.whitelisted)
        }
        XCTAssertEqual(whitelisted.count, Self.motionWhitelist.count, "a whitelisted line is gone: drop it")
    }

    /// The tokens: one curve, 150 to 250 ms; the highlight's fade is the
    /// one documented exception (1.5 s, still gated).
    func testMotionTokens() {
        XCTAssertEqual(Motion.enter, Animation.easeOut(duration: 0.25))
        XCTAssertEqual(Motion.feedback, Animation.easeOut(duration: 0.18))
        XCTAssertEqual(Motion.highlight, Animation.easeOut(duration: 1.5))
        XCTAssertNil(Motion.gated(Motion.highlight, reduceMotion: true))
    }

    /// C#18: a full-screen cover (the viewer, the preview sheet) does not
    /// slide under Reduce Motion: its transaction drops the animation and
    /// the cover's content fades in instead.
    func testPreviewCoverFadesUnderReduceMotion() {
        XCTAssertTrue(Motion.cover(reduceMotion: true).disablesAnimations)
        XCTAssertFalse(Motion.cover(reduceMotion: false).disablesAnimations)
        // The fade itself is kept under Reduce Motion: it is not a motion.
        XCTAssertNotNil(Motion.fade)
    }

    /// The preview sheet's cover and the viewer's come and go through
    /// `Motion.cover` alone: every assignment of `preview` or `viewing` in
    /// ConversationView is inside its transaction (`viewing = nil` uses
    /// `closeViewer`'s own, which drops the animation when the viewer has
    /// already faded out).
    func testPreviewCoverGoesThroughMotionCover() throws {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .appending(path: "Barking/Features/Conversation/ConversationView.swift")
        let text = try String(contentsOf: url, encoding: .utf8)
        let assignment = try NSRegularExpression(pattern: #"(?<![\w.])(self\.)?(preview|viewing)\s*=(?!=)"#)
        var seen = 0
        for line in text.components(separatedBy: "\n") {
            let range = NSRange(line.startIndex..., in: line)
            guard assignment.firstMatch(in: line, range: range) != nil else { continue }
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if trimmed.hasPrefix("let ") || trimmed.hasPrefix("var ") || trimmed.hasPrefix("//") { continue }
            seen += 1
            if trimmed == "withTransaction(transaction) { viewing = nil }" { continue }
            XCTAssertTrue(line.contains("withTransaction(Motion.cover("), "not through Motion.cover: \(trimmed)")
        }
        XCTAssertGreaterThanOrEqual(seen, 4, "the preview's assignments were not found")
    }

}

final class RoosterTests: XCTestCase {
    /// Commands are glued to their first number in the mockup's paths.
    func testPathParsesGluedCommands() {
        let p = Rooster.path("M38 33 C38 20 46 9 57 6 L45 35 Z")
        XCTAssertEqual(p.boundingRect.minX, 38, accuracy: 0.5)
        XCTAssertEqual(p.boundingRect.maxX, 57, accuracy: 0.5)
        XCTAssertEqual(p.boundingRect.minY, 6, accuracy: 0.5)
    }
}
