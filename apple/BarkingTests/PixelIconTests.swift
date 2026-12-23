import SwiftUI
import UIKit
import XCTest
@testable import Barking
@testable import BarkingKit

/// The app's icons are the pictograms of `design/sky`, drawn as pixels at
/// 24 or 12 pt. The sources are read from the repository the test was built
/// from, as `BannedAPITests` does.
@MainActor
final class PixelIconTests: XCTestCase {
    private let sizes: [(size: PixelIconSize, points: CGFloat)] = [(.regular, 24), (.small, 12)]

    private func sources(_ dirs: [String] = ["Barking", "ShareExtension"]) throws -> [(name: String, text: String)] {
        let apple = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
        var files: [(name: String, text: String)] = []
        for dir in dirs {
            let root = apple.appendingPathComponent(dir)
            guard let walker = FileManager.default.enumerator(at: root, includingPropertiesForKeys: nil) else {
                throw XCTSkip("sources not readable at \(root.path)")
            }
            let found = try walker.compactMap { $0 as? URL }.filter { $0.pathExtension == "swift" }
                .map { ($0.lastPathComponent, try String(contentsOf: $0, encoding: .utf8)) }
            XCTAssertFalse(found.isEmpty, "\(dir) not scanned")
            files += found
        }
        return files
    }

    // MARK: Every icon exists

    /// The argument that names an icon, up to the next comma or parenthesis:
    /// a literal, or a choice between two.
    private static let argument =
        #"(?:\bPixelIcon\(|\.pixel\(|\bpixel:|\bicon:|\b(?:icon|glyph|iconButton|circleButton|barButton)\()\s*([^,)\n]*)"#
    /// What gives an icon its name: `icon` or `…Icon`, a constant, a
    /// property or a function. Every literal of its line, and of the braces
    /// opened there, is an icon.
    private static let declaration = #"\b(?:let|var|func)\s+(?:icon|\w+Icon)\b"#
    private static let literal = #""([^"\\\n]+)""#

    private static func ranges(_ pattern: String, in s: String, group: Int = 0) -> [Range<String.Index>] {
        try! NSRegularExpression(pattern: pattern).matches(in: s, range: NSRange(s.startIndex..., in: s))
            .compactMap { Range($0.range(at: group), in: s) }
    }

    /// From `start` to the end of its line, or of the braces it opens; a
    /// `block` starts at its brace and ends with it.
    private static func statement(in s: String, from start: String.Index, block: Bool = false) -> Substring {
        var depth = 0
        var at = start
        while at < s.endIndex {
            if s[at] == "{" { depth += 1 }
            if s[at] == "}" { depth -= 1 }
            if depth < 0 || (depth == 0 && (block || s[at] == "\n")) { break }
            at = s.index(after: at)
        }
        return s[start..<at]
    }

    private static func withoutComments(_ s: String) -> String {
        s.replacingOccurrences(of: #"(?m)(^|\s)//.*$"#, with: "", options: .regularExpression)
    }

    static func iconNames(in source: String) -> [String] {
        let text = withoutComments(source)
        let named = ranges(argument, in: text, group: 1).map { String(text[$0]) }
            + ranges(declaration, in: text).map { String(statement(in: text, from: $0.lowerBound)) }
        return named.flatMap { part in ranges(literal, in: part, group: 1).map { String(part[$0]) } }
    }

    func testFixtureReadsEveryWayToNameAnIcon() {
        XCTAssertEqual(Self.iconNames(in: #"PixelIcon("plus")"#), ["plus"])
        XCTAssertEqual(Self.iconNames(in: #"PixelIcon(on ? "radio-on" : "radio", size: .small)"#), ["radio-on", "radio"])
        XCTAssertEqual(Self.iconNames(in: #"Label("Delete", pixel: "trash")"#), ["trash"])
        XCTAssertEqual(Self.iconNames(in: #"FormRow("Security", subtitle: "Lock", icon: "padlock") { RowGlyph() }"#), ["padlock"])
        XCTAssertEqual(Self.iconNames(in: #"UIImage.pixel("smile")"#), ["smile"])
        XCTAssertEqual(Self.iconNames(in: #"barButton("cross", label: "Close")"#), ["cross"])
        XCTAssertEqual(Self.iconNames(in: #"icon("smile", accent: false)"#), ["smile"])
        XCTAssertEqual(Self.iconNames(in: #"var icon = "chevron-right""#), ["chevron-right"])
        XCTAssertEqual(Self.iconNames(in: """
            let icon = switch kind {
            case .voice: "wave" // not "this"
            case .file: "words"
            }
            let title = "Title"
            """), ["wave", "words"])
        XCTAssertEqual(Self.iconNames(in: """
            private var icon: String {
                if failed { return "warning" }
                return "photo"
            }
            """), ["warning", "photo"])
    }

    private func assertExists(_ name: String, _ from: String, line: UInt = #line) {
        for (size, points) in sizes {
            guard let image = UIImage.pixel(name, size: size) else {
                XCTFail("no icon \(name) (\(size)), from \(from)", line: line)
                continue
            }
            XCTAssertEqual(image.size, CGSize(width: points, height: points), "\(name) \(size)", line: line)
            XCTAssertEqual(image.renderingMode, .alwaysTemplate, "\(name) \(size)", line: line)
        }
    }

    func testEveryIconExists() throws {
        var seen = Set<String>()
        for file in try sources() {
            for name in Self.iconNames(in: file.text) where name != DataRow.appleLogo {
                assertExists(name, file.name)
                seen.insert(name)
            }
        }
        XCTAssertGreaterThan(seen.count, 40, "the scan found too few icons: \(seen.sorted())")

        // The names the models give.
        for state in DeliveryState.ordered { assertExists(state.icon, "\(state)") }
        for appearance in AppAppearance.allCases { assertExists(appearance.icon, "\(appearance)") }
        for kind in PendingModel.SyncRow.order {
            assertExists(PendingModel.SyncRow(kind: kind, packets: 1, names: []).icon, "\(kind)")
        }
        let files = ["a.pdf", "a.png", "a.mov", "a.mp3", "a.zip", "a.xlsx", "a.pptx", "a.txt", "a.html", "a.ics", "a.zzz"]
        for name in files { assertExists(FileType.icon(name: name, mime: ""), name) }
        for protection in ["secure-enclave", "keychain"] {
            for row in TransparencyModel.dataRows(protection: protection) { assertExists(row.icon, row.id) }
        }
    }

    // MARK: No Apple symbol

    /// The symbols Apple draws and the app keeps: the logo names Apple, on
    /// the row that says what Apple sees. System sheets, the back chevron
    /// and native pickers need no name in the code.
    private static let kept: Set<String> = ["TransparencyView.swift: apple.logo"]

    func testNoAppleSymbol() throws {
        let use = try NSRegularExpression(pattern: #"\b(?:systemImage|systemName|systemImageName|systemSymbolName)\b:?\s*(?:"([^"]*)")?"#)
        var found = Set<String>()
        for file in try sources(["Barking", "ShareExtension", "NotificationService", "BarkingKit"]) {
            for match in use.matches(in: file.text, range: NSRange(file.text.startIndex..., in: file.text)) {
                let symbol = Range(match.range(at: 1), in: file.text).map { String(file.text[$0]) } ?? "?"
                let entry = "\(file.name): \(symbol)"
                found.insert(entry)
                XCTAssertTrue(Self.kept.contains(entry), "an Apple symbol: \(entry)")
            }
        }
        XCTAssertEqual(found, Self.kept, "a kept symbol is gone: drop it")
    }

    // MARK: Icons the system draws

    /// A menu row whose image is decorative has no name for VoiceOver, so
    /// the rows, swipe actions and tabs written in these blocks take their
    /// icon from `Label(_:pixel:)` or `Image.pixel(_:label:)`. A menu's own
    /// button, its `label:`, is a plain view and is not concerned.
    static func namelessIcons(in source: String) -> (blocks: Int, found: [String]) {
        let text = withoutComments(source)
        let opened = #"(?:\bMenu|\.contextMenu|\.swipeActions)\b\s*(?:\([^{}\n]*\))?\s*(\{)"#
        let blocks = ranges(opened, in: text, group: 1).map { statement(in: text, from: $0.lowerBound, block: true) }
            // The whole tab: its `label:` is on the line that ends its content.
            + ranges(#"\bTab\("#, in: text).map { statement(in: text, from: $0.lowerBound) }
        let nameless = #"\bPixelIcon\(|\bImage\(decorative:|\bImage\.pixel\((?![^\n]*\blabel:)"#
        return (blocks.count, blocks.map(String.init).flatMap { block in
            ranges(nameless, in: block).map { String(statement(in: block, from: $0.lowerBound)) }
        })
    }

    func testFixtureFindsNamelessIcons() {
        func count(_ s: String) -> Int { Self.namelessIcons(in: s).found.count }
        XCTAssertEqual(count("Menu { Button { a() } label: { PixelIcon(\"copy\") } } label: { Text(\"More\") }"), 1)
        XCTAssertEqual(count("Menu { Label(\"Copy\", pixel: \"copy\") } label: { PixelIcon(\"chevron\") }"), 0)
        XCTAssertEqual(count(".contextMenu {\n    Label { Text(t) } icon: { Image.pixel(\"copy\") }\n}"), 1)
        XCTAssertEqual(count(".contextMenu {\n    Label { Text(t) } icon: { Image.pixel(\"copy\", label: Text(t)) }\n}"), 0)
        XCTAssertEqual(count(".swipeActions(edge: .trailing) {\n    Button { } label: { PixelIcon(\"trash\") }\n}"), 1)
        XCTAssertEqual(count("Tab(value: 1) {\n    Home()\n} label: {\n    PixelIcon(\"gear\")\n}"), 1)
    }

    func testSystemDrawnIconsAreNamed() throws {
        var blocks = 0
        for file in try sources() {
            let scan = Self.namelessIcons(in: file.text)
            blocks += scan.blocks
            XCTAssertEqual(scan.found, [], file.name)
        }
        XCTAssertGreaterThan(blocks, 12, "the scan found too few menus, swipe actions and tabs")
    }

    // MARK: How an icon is drawn

    func testDeliveryIcons() {
        let icons = DeliveryState.ordered.map(\.icon)
        XCTAssertEqual(icons, ["clock", "check", "lifebuoy", "check-double", "warning"])
        XCTAssertEqual(Set(icons).count, icons.count, "each state keeps its own shape")
    }

    /// Every pixel is full or empty: no smoothing, at 2x and 3x, in both
    /// sizes, and whatever the text size around it.
    func testIconsAreNotSmoothed() throws {
        for scale in [2.0, 3.0] {
            for (size, points) in sizes {
                for name in ["gear", "check-double", "lifebuoy"] {
                    let icon = PixelIcon(name, size: size).foregroundStyle(Color.black)
                        .environment(\.dynamicTypeSize, .accessibility5)
                    let renderer = ImageRenderer(content: icon)
                    renderer.scale = scale
                    let cg = try XCTUnwrap(renderer.cgImage)
                    XCTAssertEqual(CGFloat(cg.width), points * scale, "\(name) \(size) keeps its size")
                    XCTAssertEqual(CGFloat(cg.height), points * scale, "\(name) \(size) keeps its size")
                    let data = try XCTUnwrap(cg.dataProvider?.data as Data?)
                    var ink = 0, grey = 0
                    for y in 0..<cg.height { for x in 0..<cg.width {
                        switch data[y * cg.bytesPerRow + x * 4 + 3] {
                        case 0: break
                        case 255: ink += 1
                        default: grey += 1
                        }
                    } }
                    XCTAssertGreaterThan(ink, 0, "\(name) \(size) is drawn")
                    XCTAssertEqual(grey, 0, "\(name) \(size) at \(scale)x is smoothed")
                }
            }
        }
    }

    // MARK: The foundation in the bundle

    func testScenesAndMascotAreBundled() {
        for scene in ["route", "welcome-low", "relay-down", "quiet", "first-key", "words", "words-checked", "key-again",
                      "locked-key", "second-device", "contacts-back", "wake-up", "contacts-copy", "same-code",
                      "media-direct", "invitation"] {
            XCTAssertNotNil(Bundle.main.url(forResource: scene, withExtension: "json"), scene)
        }
        XCTAssertNotNil(UIImage(named: "blanche-sleeping"))
        XCTAssertNotNil(UIImage(named: "blanche-large-locked"))
    }
}
