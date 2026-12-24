import SwiftUI
import UIKit
import XCTest
@testable import Barking
@testable import BarkingKit

/// The drawing of a message's path: its shapes, its words, what VoiceOver
/// reads, and how it plays. What it may say is `PathSkyTests`.
@MainActor
final class PathSkyViewTests: XCTestCase {
    private let en = Locale(identifier: "en_US")
    private let fr = Locale(identifier: "fr_FR")
    private let nodes = ["K7QX2M4A", "P3WN8T6C", "H5RD9V2B"]
    /// Every text size at which a sky is drawn.
    private let sizes = DynamicTypeSize.allCases.filter { !$0.isAccessibilitySize }
    private let longName = "Maximilienne-Alexandrine de La Tour du P"

    private func sky(_ relays: Int, keeps: Bool = false, arrived: Bool = false, others: Int = 0,
                     _ direction: PathSky.Direction = .sent, notes: [PathSky.Note] = []) -> PathSky {
        let drawn = nodes.prefix(relays).map { PathSky.Relay(node: $0, keeps: keeps) }
        let counted: [PathSky.Note] = others > 0 ? [.others(others)] : []
        return PathSky(direction: direction, relays: drawn, others: others, arrived: arrived, notes: counted + notes)
    }

    /// Each line of the table, by name.
    private var table: [(name: String, sky: PathSky)] {
        var all: [(name: String, sky: PathSky)] = [
            ("sealed", sky(0)),
            ("not recorded", sky(0, notes: [.relayNotRecorded])),
            ("received, not recorded", sky(0, arrived: true, notes: [.relayNotRecorded, .pickupUnknown])),
            ("opened here, not recorded", sky(0, arrived: true, .received, notes: [.relayNotRecorded, .senderRelaysUnknown])),
        ]
        // Sent again: the relay of the failed sending, then the new one's.
        let again = [PathSky.Relay(node: nodes[0], keeps: false), PathSky.Relay(node: nodes[1], keeps: true)]
        all.append(("sent again", PathSky(direction: .sent, relays: again, others: 0, arrived: false, notes: [])))
        for n in 1...3 {
            all.append(("kept at \(n)", sky(n, keeps: true)))
            all.append(("left at \(n)", sky(n)))
            all.append(("received from \(n)", sky(n, arrived: true, notes: [.pickupUnknown])))
            all.append(("fetched from \(n)", sky(n, arrived: true, .received, notes: [.senderRelaysUnknown])))
        }
        return all
    }

    // MARK: Shapes

    private func places(_ dots: [SkyDrawing.Dot], _ kinds: SkyKind...) -> Set<SkyDrawing.Place> {
        Set(dots.filter { kinds.contains($0.kind) }.map { SkyDrawing.Place(x: $0.x, y: $0.y) })
    }

    private func around(_ p: SkyDrawing.Place, _ offsets: [(Int, Int)]) -> Set<SkyDrawing.Place> {
        Set(offsets.map { SkyDrawing.Place(x: p.x + $0.0, y: p.y + $0.1) })
    }

    private let plus = [(0, 0), (0, -1), (-1, 0), (1, 0), (0, 1)]
    private let block = [(-1, -1), (0, -1), (1, -1), (-1, 0), (0, 0), (1, 0), (-1, 1), (0, 1), (1, 1)]
    private let shine = [(0, -2), (-2, 0), (2, 0), (0, 2)]

    /// The centres of the shapes drawn in one kind, checked dot for dot.
    private func centres(_ kind: SkyKind, _ shape: [(Int, Int)], in dots: [SkyDrawing.Dot],
                         _ name: String, line: UInt = #line) -> [SkyDrawing.Place] {
        let lit = places(dots, kind)
        let found = lit.filter { around($0, shape).isSubset(of: lit) }.sorted { ($0.y, $0.x) < ($1.y, $1.x) }
        let whole = found.reduce(into: Set<SkyDrawing.Place>()) { $0.formUnion(around($1, shape)) }
        XCTAssertEqual(whole, lit, "\(name): stray \(kind.rawValue) dots", line: line)
        return found
    }

    func testTheSkyIsSeventyTwoByTwentyNine() {
        for (name, sky) in table {
            let drawing = SkyDrawing.path(sky)
            XCTAssertEqual([drawing.cols, drawing.rows], [72, 29], name)
            for dot in drawing.still() {
                XCTAssertTrue((0..<72).contains(dot.x) && (0..<29).contains(dot.y), "\(name): out of the sky")
            }
        }
    }

    /// One to three relays, centred in height, each in its own look.
    func testRelaysAreCentredAndShineOnlyWhenTheyMayHoldIt() {
        for (name, sky) in table {
            let still = SkyDrawing.path(sky).still()
            let plain = centres(.relay, plus, in: still, name)
            let kept = centres(.kept, plus + shine, in: still, name)
            let keeps = sky.relays.filter(\.keeps).count
            XCTAssertEqual(kept.count, keeps, name)
            XCTAssertEqual(plain.count, sky.relays.count - keeps, name)
            let rows = (kept + plain).map(\.y).sorted()
            XCTAssertEqual(rows, rows.reversed().map { 28 - $0 }, "\(name): not centred")
            XCTAssertLessThanOrEqual(Set((kept + plain).map(\.x)).count, 1, "\(name): not in a column")
        }
    }

    /// A fourth relay is never drawn, whatever the value holds.
    func testAtMostThreeRelays() {
        let four = (nodes + ["ZZZZ9999"]).map { PathSky.Relay(node: $0, keeps: true) }
        let sky = PathSky(direction: .sent, relays: four, others: 0, arrived: false, notes: [])
        XCTAssertEqual(centres(.kept, plus + shine, in: SkyDrawing.path(sky).still(), "four").count, 3)
        XCTAssertEqual(PathSkyView.plates(sky, contact: "Sam", locale: en, typeSize: .large).count, 5)
    }

    /// This iPhone and the contact: who has the message shines, on the side
    /// where it was sent to.
    func testThePhones() throws {
        for (name, sky) in table {
            let still = SkyDrawing.path(sky).still()
            let plain = centres(.phone, block, in: still, name)
            let lit = centres(.received, block + shine, in: still, name)
            XCTAssertEqual(plain.count, sky.arrived ? 1 : 2, name)
            XCTAssertEqual(lit.count, sky.arrived ? 1 : 0, name)
            XCTAssertEqual(Set((plain + lit).map(\.y)), [14], "\(name): not at mid height")
            // On the right: the contact of a message sent, me for one received.
            if let lit = lit.first { XCTAssertGreaterThan(lit.x, 36, name) }
        }
    }

    /// The cells a line may use, from the phone that holds this iPhone's side
    /// to the relays; everything else between the shapes is dark, at every
    /// moment of the story.
    func testNoDotBetweenARelayAndTheContact() throws {
        for (name, sky) in table {
            let drawing = SkyDrawing.path(sky)
            let still = drawing.still()
            let relays = centres(.relay, plus, in: still, name) + centres(.kept, plus + shine, in: still, name)
            let phones = (centres(.phone, block, in: still, name) + centres(.received, block + shine, in: still, name))
                .map(\.x).sorted()
            let (left, right) = (try XCTUnwrap(phones.first), try XCTUnwrap(phones.last))
            let column = relays.first?.x
            // The contact is on the right of what I send, on the left of what I receive.
            let gap: Range<Int> = sky.direction == .sent
                ? (column.map { $0 + 3 } ?? left + 3)..<(right - 2)
                : (left + 3)..<(column.map { $0 - 2 } ?? right - 2)
            XCTAssertGreaterThan(gap.count, 10, name)
            for time in [0] + drawing.instants + [.infinity] {
                let stray = drawing.dots(at: time).filter { $0.kind != .off && gap.contains($0.x) }
                XCTAssertEqual(stray, [], "\(name) at \(time)")
            }
        }
    }

    /// The field tells nothing: no star beside a shape, whose form it would
    /// change, and no bright one, dark as the message, between the shapes.
    func testStarsKeepAway() {
        for (name, sky) in table {
            let drawing = SkyDrawing.path(sky)
            let shapes = places(drawing.still(), .phone, .received, .relay, .kept)
            let columns = shapes.map(\.x)
            let between = (columns.min() ?? 0)...(columns.max() ?? 0)
            for star in drawing.field(width: 90) where star.kind != .off {
                let at = SkyDrawing.Place(x: star.x, y: star.y)
                XCTAssertTrue(around(at, block).isDisjoint(with: shapes), "\(name): a star at \(star.x), \(star.y)")
                let inside = between.contains(star.x) && (3...25).contains(star.y)
                XCTAssertFalse(star.kind == .bright && inside, "\(name): a bright star at \(star.x), \(star.y)")
            }
        }
    }

    /// A lit path from this iPhone to each relay, without a hole.
    func testEachRelayHasItsPath() throws {
        for (name, sky) in table {
            let still = SkyDrawing.path(sky).still()
            var free = places(still, .route)
            if sky.relays.isEmpty { XCTAssertEqual(free, [], name) }
            let me = try XCTUnwrap((centres(.phone, block, in: still, name) + centres(.received, block + shine, in: still, name))
                .sorted { $0.x < $1.x }.dropFirst(sky.direction == .sent ? 0 : 1).first)
            free.formUnion(places(still, .relay, .kept, .received))
            free.formUnion(around(me, block))
            var reached: Set<SkyDrawing.Place> = [me]
            var edge = [me]
            while let at = edge.popLast() {
                for next in around(at, block) where free.contains(next) && reached.insert(next).inserted { edge.append(next) }
            }
            XCTAssertEqual(free.subtracting(reached), places(still, .received).subtracting(reached), "\(name): a path with a hole")
            XCTAssertTrue(places(still, .relay, .kept).isSubset(of: reached), "\(name): a relay without its path")
        }
    }

    // MARK: The story

    /// Copies leave together and light their paths; no path is dim before,
    /// and the contact lights after the relays have been reached.
    func testTheStory() throws {
        for (name, sky) in table {
            let drawing = SkyDrawing.path(sky)
            for time in [0] + drawing.instants + [.infinity] {
                XCTAssertEqual(places(drawing.dots(at: time), .ahead, .relayDown), [], "\(name): a dim path at \(time)")
            }
            XCTAssertEqual(places(drawing.dots(at: 0), .route, .kept, .received, .message), [], "\(name): told at once")
            XCTAssertEqual(places(drawing.still(), .message), [], "\(name): a copy left on its way")
            XCTAssertLessThanOrEqual(drawing.instants.last ?? 0, DotSky.sceneMax, name)
            if sky.relays.isEmpty, !sky.arrived { XCTAssertEqual(drawing.instants, [], name) }
            guard !sky.relays.isEmpty else { continue }
            let moving = drawing.instants.first { !places(drawing.dots(at: $0), .message).isEmpty }
            let copies = places(drawing.dots(at: try XCTUnwrap(moving, name)), .message)
            XCTAssertFalse(copies.isEmpty, name)
            if sky.arrived, sky.direction == .sent {
                let lit = try XCTUnwrap(drawing.instants.first { !places(drawing.dots(at: $0), .received).isEmpty }, name)
                XCTAssertEqual(places(drawing.dots(at: lit), .route), places(drawing.still(), .route), name)
                XCTAssertEqual(places(drawing.dots(at: lit), .message), [], name)
            }
        }
    }

    // MARK: Plates

    /// At every text size at which the sky is drawn, on the narrowest sheet:
    /// no plate meets another, covers a shape or leaves the sky.
    func testPlatesNeverMeet() {
        let names = ["Sam", longName, "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW", "👩‍👩‍👧‍👦 família de São João", "", "A\nB"]
        for (state, sky) in table {
            let drawing = SkyDrawing.path(sky)
            for contact in names {
                for locale in [en, fr] {
                    for size in sizes {
                        let plates = PathSkyView.plates(sky, contact: contact, locale: locale, typeSize: size)
                        let what = "\(state), \(contact), \(locale.identifier), \(size)"
                        XCTAssertEqual(plates.count, sky.relays.count + 2, what)
                        let width = SkyPlate.width(for: plates.map(\.frame), over: drawing)
                        XCTAssertLessThanOrEqual(width ?? .infinity, 335, what)
                    }
                }
            }
        }
    }

    func testALongNameIsCutAtItsEnd() throws {
        for direction in [PathSky.Direction.sent, .received] {
            let sky = sky(3, arrived: true, direction)
            for size in sizes {
                let plates = PathSkyView.plates(sky, contact: longName, locale: fr, typeSize: size)
                let cut = try XCTUnwrap(plates.first { $0.text.hasSuffix("…") }, "\(size)").text
                XCTAssertTrue(longName.hasPrefix(cut.dropLast()), cut)
                XCTAssertGreaterThanOrEqual(cut.count, 4, "\(size)")
                for node in nodes { XCTAssertTrue(plates.contains { $0.text == node }, "\(node) at \(size)") }
            }
            let short = PathSkyView.plates(sky, contact: "Alexandrine", locale: fr, typeSize: .large).map(\.text)
            XCTAssertEqual(Set(short), Set(nodes + ["toi", "Alexandrine"]))
        }
        let nobody = PathSkyView.plates(sky(3), contact: " ", locale: en, typeSize: .large).map(\.text)
        XCTAssertEqual(Set(nobody), Set(nodes + ["you", "your contact"]))
    }

    /// Each plate is beside the shape it names.
    func testPlatesNameTheirShape() throws {
        for direction in [PathSky.Direction.sent, .received] {
            let sky = sky(3, arrived: true, direction)
            let still = SkyDrawing.path(sky).still()
            let relays = centres(.relay, plus, in: still, "relays")
            let plates = PathSkyView.plates(sky, contact: "Sam", locale: en, typeSize: .large)
            for (node, relay) in zip(nodes, relays) {
                let frame = try XCTUnwrap(plates.first { $0.text == node }).frame
                XCTAssertEqual(frame.midY, (CGFloat(relay.y) + 0.5) * DotSky.pitch, accuracy: 1, node)
            }
            let me = try XCTUnwrap(plates.first { $0.text == "you" }).frame
            let sam = try XCTUnwrap(plates.first { $0.text == "Sam" }).frame
            XCTAssertEqual(me.midX < sam.midX, direction == .sent)
        }
    }

    // MARK: Words

    /// The key names each kind of shape drawn, at any time of the story,
    /// once, and nothing else.
    func testTheKeyNamesWhatIsDrawn() {
        for (name, sky) in table {
            let entries = PathSkyView.key(sky, locale: en)
            let drawing = SkyDrawing.path(sky)
            var drawn = Set<SkyKind>()
            for time in [0] + drawing.instants + [.infinity] { drawn.formUnion(drawing.dots(at: time).map(\.kind)) }
            drawn.remove(.off)
            XCTAssertEqual(Set(entries.map(\.kind)), drawn, name)
            XCTAssertEqual(entries.count, drawn.count, name)
        }
        // A deposit says that the relay took it, not that it has it now.
        let words = [en, fr].map { locale in PathSkyView.key(sky(1, keeps: true), locale: locale).first { $0.kind == .kept }?.text }
        XCTAssertEqual(words, ["relay where the message was left", "relais où le message a été laissé"])
        let copies = [en, fr].map { locale in PathSkyView.key(sky(1), locale: locale).first { $0.kind == .message }?.text }
        XCTAssertEqual(copies, ["message", "message"])
    }

    // MARK: What VoiceOver reads

    private func view(_ sky: PathSky, contact: String = "Sam", _ size: DynamicTypeSize = .large) -> some View {
        PathSkyView(sky: sky, contact: contact).environment(\.locale, en).environment(\.scenePhase, .active)
            .dynamicTypeSize(size)
    }

    func testTheSkyIsOneImage() throws {
        let sky = sky(3, keeps: true, others: 2)
        let host = AccessibilityProbe.host(view(sky))
        let image = try XCTUnwrap(AccessibilityProbe.find("Path of the message", in: host))
        XCTAssertTrue(image.accessibilityTraits.contains(.image))
        XCTAssertFalse(image.accessibilityTraits.contains(.button))
        XCTAssertEqual(image.accessibilityValue, sky.description(contact: "Sam", locale: en))
        let spoken = try XCTUnwrap(image.accessibilityAttributedValue)
        for node in nodes {
            let at = (spoken.string as NSString).range(of: node)
            XCTAssertNotNil(spoken.attribute(.accessibilitySpeechSpellOut, at: at.location, effectiveRange: nil), node)
        }
        for word in nodes + ["you", "Sam", "phone", "path taken"] {
            XCTAssertNil(AccessibilityProbe.find(word, in: host), "\(word) is read twice")
        }
        XCTAssertNotNil(AccessibilityProbe.find("2 other relays are in the list below.", in: host))
    }

    /// Every time a relay is named it is spelled out, and never the contact,
    /// though their name be that of a relay.
    func testEveryIdentifierIsSpelledOut() {
        let again = [PathSky.Relay(node: nodes[0], keeps: true), PathSky.Relay(node: nodes[1], keeps: false)]
        let skies = [PathSky(direction: .sent, relays: again, others: 0, arrived: false, notes: []),
                     sky(2), sky(1, arrived: true), sky(3, arrived: true, .received)]
        for sky in skies {
            for contact in ["Sam", nodes[0], " "] {
                for locale in [en, fr] {
                    let text = PathSkyView.spoken(sky, contact: contact, locale: locale)
                    let whole = sky.description(contact: contact, locale: locale)
                    XCTAssertEqual(String(text.characters), whole)
                    let spelled = text.runs.filter { $0.accessibilitySpeechSpellsOutCharacters == true }
                        .map { String(text[$0.range].characters) }
                    let named = sky.description(contact: "Sam", locale: locale)
                    let count = sky.relays.map { named.components(separatedBy: $0.node).count - 1 }.reduce(0, +)
                    XCTAssertEqual(spelled.count, count, whole)
                    XCTAssertTrue(spelled.allSatisfy { word in sky.relays.contains { $0.node == word } }, whole)
                    guard contact == nodes[0] else { continue }
                    let name = text.range(of: contact)
                    XCTAssertNil(name.flatMap { text[$0].accessibilitySpeechSpellsOutCharacters }, whole)
                }
            }
        }
    }

    /// No sky at the accessibility sizes: the notes stay, but for the relays
    /// "other" than those of a drawing that is not there.
    func testTheNotesStayWithoutTheSky() throws {
        let sky = sky(3, arrived: true, others: 1, notes: [.pickupUnknown])
        let note = "Your iPhone does not know which relay it was picked up from."
        for size in [DynamicTypeSize.large, .accessibility1, .accessibility5] {
            let host = AccessibilityProbe.host(view(sky, size))
            let drawn = !size.isAccessibilitySize
            XCTAssertNotNil(AccessibilityProbe.find(note, in: host), "\(size)")
            XCTAssertEqual(AccessibilityProbe.find("Path of the message", in: host) != nil, drawn, "\(size)")
            XCTAssertEqual(AccessibilityProbe.find("1 other relay is in the list below.", in: host) != nil, drawn, "\(size)")
        }
        let nothing = UIHostingController(rootView: view(self.sky(1, keeps: true), .accessibility1))
        XCTAssertEqual(nothing.sizeThatFits(in: CGSize(width: 335, height: 1000)).height, 0, "room for nothing")
    }

    // MARK: On a screen

    @Observable @MainActor final class Shown {
        var sky: PathSky
        init(_ sky: PathSky) { self.sky = sky }
    }

    private struct Live: View {
        let shown: Shown
        var body: some View { PathSkyView(sky: shown.sky, contact: "Sam") }
    }

    private func window(_ root: some View) throws -> UIWindow {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let window = UIWindow(windowScene: try XCTUnwrap(scenes.first))
        // Its height is that of the picture: nothing under it is compared.
        window.frame = CGRect(x: 0, y: 0, width: 335, height: 29 * DotSky.pitch)
        let top = Color.surface.overlay(alignment: .top) { root.padding(.top, -Space.section) }.ignoresSafeArea()
        window.rootViewController = UIHostingController(rootView: top.environment(\.locale, en).environment(\.scenePhase, .active))
        window.makeKeyAndVisible()
        window.layoutIfNeeded()
        return window
    }

    private func picture(_ sky: PathSky, _ time: TimeInterval) throws -> UIWindow {
        let plates = PathSkyView.plates(sky, contact: "Sam", locale: en, typeSize: .large)
        return try window(SkyPicture(drawing: .path(sky), time: time, play: .once, plates: plates).padding(.top, Space.section))
    }

    private func look(_ window: UIWindow, _ first: UIWindow, _ last: UIWindow) throws -> ScreenLook {
        ScreenLook(try XCTUnwrap(ScreenPixels(window)), first: try XCTUnwrap(ScreenPixels(first)),
                   last: try XCTUnwrap(ScreenPixels(last)))
    }

    /// Waits for a picture; `never` is one that must not be seen meanwhile.
    private func until(_ window: UIWindow, shows answer: ScreenLook.Answer, never: ScreenLook.Answer? = nil,
                       _ first: UIWindow, _ last: UIWindow, _ failure: String,
                       file: StaticString = #filePath, line: UInt = #line) async throws {
        let deadline = Date().addingTimeInterval(30)
        while true {
            let now = try look(window, first, last)
            if now.answer == answer { return }
            if now.answer == never { return XCTFail("\(failure): \(now)", file: file, line: line) }
            if Date() > deadline { return XCTFail("\(failure): \(now)", file: file, line: line) }
            try await Task.sleep(for: .seconds(0.02))
        }
    }

    /// It plays when it appears; a state that changes while it is open shows
    /// in one step, never from the beginning.
    func testANewStateShowsInOneStep() async throws {
        try XCTSkipIf(UIAccessibility.isReduceMotionEnabled || ProcessInfo.processInfo.isLowPowerModeEnabled)
        let (left, arrived) = (sky(2, keeps: true), sky(3, arrived: true))
        let shown = Shown(left)
        let live = try window(Live(shown: shown))
        let (first, last) = (try picture(left, 0), try picture(left, .infinity))
        let (newFirst, newLast) = (try picture(arrived, 0), try picture(arrived, .infinity))
        defer { for window in [live, first, last, newFirst, newLast] { window.isHidden = true } }
        try await until(live, shows: .last, first, last, "it does not end on its still")
        XCTAssertEqual(try look(live, newFirst, newLast).answer, .neither, "the two states look alike")
        shown.sky = arrived
        try await until(live, shows: .last, never: .first, newFirst, newLast, "it plays again")
    }

    /// A receipt that comes while the copies are still on their way: the new
    /// state at once, and the story is not told from the beginning.
    func testAReceiptInTheMiddleOfTheStory() async throws {
        try XCTSkipIf(UIAccessibility.isReduceMotionEnabled || ProcessInfo.processInfo.isLowPowerModeEnabled)
        let (left, arrived) = (sky(1, keeps: true), sky(3, arrived: true))
        let shown = Shown(left)
        let live = try window(Live(shown: shown))
        let (first, last) = (try picture(left, 0), try picture(left, .infinity))
        let (newFirst, newLast) = (try picture(arrived, 0), try picture(arrived, .infinity))
        defer { for window in [live, first, last, newFirst, newLast] { window.isHidden = true } }
        try await begun(live, first, last)
        XCTAssertNotEqual(try look(live, first, last).answer, .last, "too slow to see the middle")
        shown.sky = arrived
        try await until(live, shows: .last, never: .first, newFirst, newLast, "it plays again")
    }

    /// Waits for the first dot that moves.
    private func begun(_ window: UIWindow, _ first: UIWindow, _ last: UIWindow, line: UInt = #line) async throws {
        let deadline = Date().addingTimeInterval(30)
        while true {
            let now = try look(window, first, last)
            if now.toFirst > now.apart / 20 { return }
            if Date() > deadline { return XCTFail("nothing moves: \(now)", line: line) }
            try await Task.sleep(for: .seconds(0.02))
        }
    }

    /// The sheet's own switch: no sky while the details cannot be read.
    private struct Sheet: View {
        let model: MessageSheetModel
        var body: some View { if model.content == .sent { MessagePathSky(model: model) } }
    }

    /// Reads that fail take the sky away; the next good one brings it back as
    /// it was, over, whether the story had ended or not.
    func testTheStoryIsToldOnceInASheet() async throws {
        try XCTSkipIf(UIAccessibility.isReduceMotionEnabled || ProcessInfo.processInfo.isLowPowerModeEnabled)
        let expected = sky(3)
        let (first, last) = (try picture(expected, 0), try picture(expected, .infinity))
        defer { for window in [first, last] { window.isHidden = true } }
        for ended in [false, true] {
            let (model, d) = sheet()
            await model.load()
            XCTAssertEqual(model.pathSky(now: .now), expected)
            let live = try window(Sheet(model: model))
            defer { live.isHidden = true }
            if ended {
                try await until(live, shows: .last, first, last, "it does not end on its still")
            } else {
                try await begun(live, first, last)
            }
            d.deliveryError = BarkingError.Storage(detail: "x")
            await model.load()
            XCTAssertEqual(model.content, .unavailable)
            try await until(live, shows: .neither, first, last, "the sky stays")
            d.deliveryError = nil
            await model.load()
            try await until(live, shows: .last, never: .first, first, last, "told again, ended: \(ended)")
        }
    }

    /// A message left at the three relays, that failed.
    private func sheet() -> (MessageSheetModel, FakeDevice) {
        let d = FakeDevice()
        let at: UInt64 = 1_800_000_000
        let failed = Delivery(state: .notDelivered, sealedAt: at, depositedAt: at + 10, receivedAt: nil,
                              expiredAt: at + 604_800, devices: 1, devicesReceived: 0, devicesLeft: 1,
                              devicesTried: 0, devicesPending: 0)
        let hops = nodes.enumerated().map { RelayHop(node: $1, at: at + 10 + UInt64($0), size: 1024) }
        d.messageList = ["a": [Message(id: 7, outgoing: true, body: "Hi", at: at, delivery: .state(.notDelivered))]]
        d.messageDeliveries[7] = MessageDelivery(messageId: 7, delivery: failed, devices: [], relays: hops,
                                                 ownCopies: OwnCopies(total: 0, left: 0, waiting: 0))
        return (MessageSheetModel(core: CoreService(device: d, runner: DirectRunner()), messageId: 7,
                                  contact: "a", contactName: "Sam"), d)
    }
}
