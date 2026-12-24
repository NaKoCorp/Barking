import SwiftUI
import UIKit
import XCTest
@testable import Barking

/// Forms and fields of the UI review (B2): the states the views draw with,
/// read from the same tables.
@MainActor
final class FormComponentTests: XCTestCase {
    private func color(_ name: String, _ style: UIUserInterfaceStyle) -> UIColor {
        let traits = UITraitCollection(userInterfaceStyle: style)
        guard let c = UIColor(named: name, in: Bundle.main, compatibleWith: traits) else {
            XCTFail("missing color \(name)")
            return .clear
        }
        return c.resolvedColor(with: traits)
    }

    // MARK: Text field

    /// The fields drawn outside `BarkingTextField` have its idle outline:
    /// 1 pt of `borderControl` around the fill, in both themes.
    func testFieldGroundOutline() throws {
        for scheme in [ColorScheme.light, .dark] {
            let style: UIUserInterfaceStyle = scheme == .dark ? .dark : .light
            let renderer = ImageRenderer(content: Color.clear.frame(width: 60, height: 40)
                .fieldGround(.field, in: .rect(cornerRadius: 10)).environment(\.colorScheme, scheme))
            renderer.scale = 2
            let image = UIImage(cgImage: try XCTUnwrap(renderer.cgImage))
            for (row, name) in [(0, "borderControl"), (1, "borderControl"), (2, "field"), (40, "field")] {
                for (got, want) in zip(rgb(pixel(image, x: 60, y: row)), rgb(color(name, style))) {
                    XCTAssertEqual(got, want, accuracy: 0.02, "\(name), row \(row), \(scheme)")
                }
            }
        }
    }

    private func rgb(_ color: UIColor) -> [CGFloat] {
        var r: CGFloat = 0, g: CGFloat = 0, b: CGFloat = 0
        color.getRed(&r, green: &g, blue: &b, alpha: nil)
        return [r, g, b]
    }

    /// One pixel of an image, in sRGB.
    private func pixel(_ image: UIImage, x: Int, y: Int) -> UIColor {
        var rgba = [UInt8](repeating: 0, count: 4)
        let space = CGColorSpace(name: CGColorSpace.sRGB)!
        let cg = image.cgImage!
        let context = CGContext(data: &rgba, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4, space: space,
                                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        context.draw(cg, in: CGRect(x: -x, y: y - cg.height + 1, width: cg.width, height: cg.height))
        return UIColor(red: CGFloat(rgba[0]) / 255, green: CGFloat(rgba[1]) / 255, blue: CGFloat(rgba[2]) / 255, alpha: 1)
    }

    /// A slot on `field`; focus draws a 1.5 pt ring, an error a `danger`
    /// one (an error wins over focus), never colour alone (the error line
    /// says it in words).
    func testFieldStates() {
        XCTAssertEqual(FieldTokens.of(.idle), FieldTokens(fill: "field", text: "fg", prompt: "fgSoft", border: "borderControl", borderWidth: 1))
        XCTAssertEqual(FieldTokens.of(.focused).border, "focusRing")
        XCTAssertEqual(FieldTokens.of(.focused).borderWidth, 1.5)
        XCTAssertEqual(FieldTokens.of(.error).border, "danger")
        XCTAssertEqual(FieldState(focused: true, hasError: true), .error)
        XCTAssertEqual(FieldState(focused: true, hasError: false), .focused)
        XCTAssertEqual(FieldState(focused: false, hasError: false), .idle)
    }

    func testFieldTextIsReadable() {
        for style in [UIUserInterfaceStyle.light, .dark] {
            for state in [FieldState.idle, .focused, .error] {
                let t = FieldTokens.of(state)
                for text in [t.text, t.prompt] {
                    let r = DesignSystemTests.ratio(color(text, style), color(t.fill, style))
                    XCTAssertGreaterThanOrEqual(r, 4.5, "\(text) on \(t.fill) \(style.rawValue): \(r)")
                }
                if let b = t.border {
                    XCTAssertGreaterThanOrEqual(DesignSystemTests.ratio(color(b, style), color("surface", style)), 3,
                                                "\(b) ring on surface")
                }
            }
        }
    }

    /// VoiceOver hears the error on the field itself (fix round 1): the
    /// error wins over the footer as the field's hint.
    func testFieldHintPrefersTheError() {
        XCTAssertEqual(FieldHint.of(hasError: true, hasFooter: true), .error)
        XCTAssertEqual(FieldHint.of(hasError: false, hasFooter: true), .footer)
        XCTAssertEqual(FieldHint.of(hasError: false, hasFooter: false), .none)
    }

    // MARK: Rows and segmented control

    func testFormRowHeights() {
        XCTAssertEqual(FormRowMetrics.minHeight(hasSubtitle: false), 44)
        XCTAssertEqual(FormRowMetrics.minHeight(hasSubtitle: true), 56)
        XCTAssertEqual(FormRowMetrics.inset, 16)
    }

    /// Labels never truncate: at accessibility sizes the segments become a
    /// menu.
    func testSegmentedFallsBackToAMenuAtAccessibilitySizes() {
        XCTAssertFalse(SegmentedMetrics.usesMenu(.large))
        XCTAssertFalse(SegmentedMetrics.usesMenu(.xxxLarge))
        XCTAssertTrue(SegmentedMetrics.usesMenu(.accessibility1))
        XCTAssertTrue(SegmentedMetrics.usesMenu(.accessibility3))
    }

    // MARK: Tags

    /// A tag longer than the row wraps inside the width it is given
    /// instead of overflowing the layout.
    func testLongTagStaysInsideItsFlowLayout() {
        let view = FlowLayout {
            Tag(verbatim: "envoyé 12:01 · accusé de réception 12:02 · lu 12:03 par Sam", style: .neutral)
            Tag(verbatim: "admin")
        }
        .environment(\.dynamicTypeSize, .accessibility3)
        let size = UIHostingController(rootView: view).sizeThatFits(in: CGSize(width: 200, height: 2000))
        XCTAssertLessThanOrEqual(size.width, 200.5, "tag overflows: \(size)")
    }

    // MARK: List header

    /// The title of a tab is one word: at the largest text size, on the
    /// narrowest iPhone, it gets smaller rather than break or lose its end.
    /// Its drawing keeps the proportions it has with all the room it wants:
    /// a second line, a cut or an ellipsis would change them.
    func testAListTitleIsShownWhole() throws {
        for size in [DynamicTypeSize.large, .xxxLarge, .accessibility3, .accessibility5] {
            for title: LocalizedStringKey in ["Discussions", "Contacts", "Chats"] {
                let whole = try titleProportions(title, size, width: 1500)
                XCTAssertEqual(try titleProportions(title, size, width: 375) / whole, 1, accuracy: 0.05,
                               "\(title) at \(size)")
            }
        }
    }

    /// Width over height of the first line drawn in the header, left of its
    /// button.
    private func titleProportions(_ title: LocalizedStringKey, _ size: DynamicTypeSize, width: CGFloat) throws -> CGFloat {
        let scale: CGFloat = 3
        let renderer = ImageRenderer(content:
            ListHeader(title: title, icon: "pencil", actionLabel: "New message", query: .constant("")) {}
                .frame(width: width).dynamicTypeSize(size).environment(\.colorScheme, .light))
        renderer.scale = scale
        let picture = try XCTUnwrap(renderer.cgImage)
        let (columns, rows) = (picture.width, picture.height)
        let context = try XCTUnwrap(CGContext(data: nil, width: columns, height: rows, bitsPerComponent: 8,
                                              bytesPerRow: columns, space: CGColorSpaceCreateDeviceGray(),
                                              bitmapInfo: CGImageAlphaInfo.none.rawValue))
        context.setFillColor(gray: 1, alpha: 1)
        context.fill(CGRect(x: 0, y: 0, width: columns, height: rows))
        context.draw(picture, in: CGRect(x: 0, y: 0, width: columns, height: rows))
        let gray = try XCTUnwrap(context.data).assumingMemoryBound(to: UInt8.self)
        // The button: 44 pt, and the header's margin of 20.
        let end = columns - Int(64 * scale)
        let ink = (0..<rows).map { row in (0..<end).filter { gray[row * columns + $0] < 128 } }
        let top = try XCTUnwrap(ink.firstIndex { !$0.isEmpty }, "no title drawn")
        let line = ink[top...].prefix { !$0.isEmpty }
        let left = try XCTUnwrap(line.compactMap(\.first).min())
        let right = try XCTUnwrap(line.compactMap(\.last).max())
        return CGFloat(right - left + 1) / CGFloat(line.count)
    }

    // MARK: PDF password

    /// The meter follows the gate: whatever the gate refuses reads "too
    /// weak" (1 or 2 bars), only what it accepts reads "strong" (3 bars).
    func testStrengthVerdictFollowsTheGate() {
        XCTAssertEqual(PhraseExport.verdict(""), .empty)
        XCTAssertEqual(PhraseExport.verdict("abc"), .tooWeak(bars: 1))
        // 2 on the rough estimate, refused by the gate: "fair" used to show.
        XCTAssertEqual(PhraseExport.strength("password1234"), 2)
        XCTAssertEqual(PhraseExport.verdict("password1234"), .tooWeak(bars: 2))
        // Strong characters, but shorter than the gate's 12.
        XCTAssertEqual(PhraseExport.verdict("aB3$eF6&hI9"), .tooWeak(bars: 2))
        let suggested = PhraseExport.suggestedPassword(from: ["alpha", "bravo", "cobalt", "delta", "ember", "fjord", "gamma"])
        XCTAssertEqual(PhraseExport.verdict(suggested), .strong)
        for p in ["", "abc", "password1234", "aB3$eF6&hI9", suggested] {
            XCTAssertEqual(PhraseExport.verdict(p) == .strong, PhraseExport.problem(p, p) == nil, p)
        }
    }

    /// A copied password stays on this iPhone (no Universal Clipboard) and
    /// leaves the pasteboard after two minutes.
    func testCopiedSecretIsLocalAndExpires() throws {
        let now = Date(timeIntervalSince1970: 1_000)
        let o = SecretPasteboard.options(now: now)
        XCTAssertEqual(o[.localOnly] as? Bool, true)
        XCTAssertEqual(try XCTUnwrap(o[.expirationDate] as? Date), now.addingTimeInterval(120))
    }
}
