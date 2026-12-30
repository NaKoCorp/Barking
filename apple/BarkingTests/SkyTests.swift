import SwiftUI
import UIKit
import XCTest
@testable import Barking

/// The sky scenes of `design/sky`: the files, what is drawn at a time, when
/// a scene plays, and where its words and its Pause button go.
@MainActor
final class SkyTests: XCTestCase {
    private static let scenes = ["route", "welcome-low", "relay-down", "quiet", "first-key", "words", "words-checked",
                                 "key-again", "locked-key", "second-device", "contacts-back",
                                 "wake-up", "contacts-copy", "same-code", "media-direct", "invitation"]
    private let en = Locale(identifier: "en_US")
    private let fr = Locale(identifier: "fr_FR")

    private func scene(_ id: String, line: UInt = #line) throws -> SkyScene {
        try XCTUnwrap(SkyScene.load(id), id, line: line)
    }

    private struct Cell: Hashable, CustomStringConvertible {
        let x, y: Int
        init(_ x: Int, _ y: Int) { self.x = x; self.y = y }
        var description: String { "(\(x), \(y))" }
    }

    private func kinds(_ dots: [SkyDrawing.Dot]) -> [Cell: SkyKind] {
        Dictionary(uniqueKeysWithValues: dots.map { (Cell($0.x, $0.y), $0.kind) })
    }

    // MARK: The files

    func testEverySceneDecodes() throws {
        for id in Self.scenes {
            let scene = try scene(id)
            XCTAssertEqual(scene.id, id)
            for locale in [en, fr] {
                XCTAssertFalse(scene.title(locale).isEmpty, id)
                XCTAssertFalse(scene.description(locale).isEmpty, id)
            }
        }
    }

    /// The app's French says « tu »; a scene without it falls back to the
    /// French of the file, and any other language reads English.
    func testWordsFollowTheLanguage() throws {
        let scene = try scene("first-key")
        XCTAssertEqual(scene.title(fr), "Ta clé se crée sur ton iPhone")
        XCTAssertEqual(scene.title(en), "Your key is made on your iPhone")
        XCTAssertEqual(scene.title(Locale(identifier: "de")), "Your key is made on your iPhone")
        let plain = try JSONDecoder().decode(SkyWords.self, from: Data(#"{"en": "Hello", "fr": "Bonjour"}"#.utf8))
        XCTAssertEqual(plain.text(fr), "Bonjour")
    }

    func testABrokenFileGivesNil() throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("sky-\(UUID().uuidString).bundle")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let bundle = try XCTUnwrap(Bundle(url: folder))
        let url = try XCTUnwrap(Bundle.main.url(forResource: "route", withExtension: "json"))
        let good = try String(contentsOf: url, encoding: .utf8)
        func load(_ id: String, _ text: String) throws -> SkyScene? {
            try text.write(to: folder.appendingPathComponent("\(id).json"), atomically: true, encoding: .utf8)
            return SkyScene.load(id, bundle: bundle)
        }
        XCTAssertNotNil(try load("good", good))
        XCTAssertNil(try load("cut", String(good.prefix(good.count / 2))))
        XCTAssertNil(try load("kind", good.replacingOccurrences(of: #""kind": "kept""#, with: #""kind": "ghost""#)))
        XCTAssertNil(try load("layout", good.replacingOccurrences(of: #""compact": {"#, with: #""small": {"#)))
        XCTAssertNil(SkyScene.load("missing", bundle: bundle))
    }

    // MARK: The field

    private struct Fixture: Decodable {
        struct Region: Decodable { let cols, rows, left: Int }
        struct Star: Decodable { let x, y: Int; let kind: SkyKind }
        struct Hash: Decodable { let text: String; let hash: UInt32 }
        let region: Region
        let hashes: [Hash]
        let covered: [[Int]]
        let stars: [Star]
    }

    private func fixture() throws -> Fixture {
        let url = try XCTUnwrap(Bundle(for: Self.self).url(forResource: "SkyFixture", withExtension: "json"))
        return try JSONDecoder().decode(Fixture.self, from: Data(contentsOf: url))
    }

    func testStarHashIsTheFoundations() throws {
        let hashes = try fixture().hashes
        XCTAssertEqual(hashes.count, 4)
        for entry in hashes {
            let parts = entry.text.split(separator: ":").compactMap { Int($0) }
            XCTAssertEqual(SkyDrawing.starHash(seed: parts[0], x: parts[1], y: parts[2]), entry.hash, entry.text)
        }
    }

    func testFieldIsTheWebs() throws {
        let fixture = try fixture()
        let field = try scene("route").drawing.field(width: fixture.region.cols)
        let stars = field.filter { $0.kind != .off }
        XCTAssertEqual(stars.map { "\($0.x) \($0.y) \($0.kind)" }.sorted(),
                       fixture.stars.map { "\($0.x) \($0.y) \($0.kind)" }.sorted())
        // Every other cell of the region is off, but for the covered ones.
        let covered = Set(fixture.covered.map { Cell($0[0], $0[1]) })
        let cells = Set(field.map { Cell($0.x, $0.y) })
        XCTAssertEqual(cells.count, field.count, "a cell is drawn twice")
        XCTAssertTrue(cells.isDisjoint(with: covered))
        XCTAssertEqual(cells.count + covered.count, fixture.region.cols * fixture.region.rows)
        XCTAssertEqual(cells.map(\.x).min(), -fixture.region.left)
    }

    // MARK: The story

    /// The centres of the relays (a plus) and phones (a block) that shine:
    /// every dot of the shape, and one more on each side.
    private func shining(_ kind: SkyKind, _ dots: [SkyDrawing.Dot]) -> [Cell] {
        let lit = Set(kinds(dots).filter { $0.value == kind }.keys)
        let side = [(0, -2), (-2, 0), (2, 0), (0, 2)]
        let plus = [(0, 0), (0, -1), (-1, 0), (1, 0), (0, 1)]
        let block = plus + [(-1, -1), (1, -1), (-1, 1), (1, 1)]
        let shape = kind == .kept ? plus : block
        // A path that leaves later keeps its own dot beside the shape.
        let path = Set(kinds(dots).filter { $0.value == .route }.keys)
        return lit.filter { c in
            shape.allSatisfy { lit.contains(Cell(c.x + $0.0, c.y + $0.1)) }
                && side.allSatisfy { lit.union(path).contains(Cell(c.x + $0.0, c.y + $0.1)) }
        }.sorted { $0.x < $1.x }
    }

    func testRouteStartsWithNothingKept() throws {
        let start = try scene("route").drawing.dots(at: 0)
        XCTAssertFalse(start.contains { $0.kind == .kept || $0.kind == .received })
        XCTAssertEqual(start.filter { $0.kind == .relay }.count, 15, "three relays wait")
        XCTAssertEqual(start.filter { $0.kind == .phone }.count, 18, "two phones wait")
        XCTAssertGreaterThan(start.filter { $0.kind == .ahead }.count, 80, "the paths are ahead")
    }

    func testRouteEndsReceived() throws {
        let still = try scene("route").drawing.still()
        XCTAssertEqual(shining(.kept, still).count, 3)
        XCTAssertEqual(still.filter { $0.kind == .kept }.count, 26, "three relays and their shine, but the dot of the path that leaves")
        let received = shining(.received, still)
        XCTAssertEqual(received.count, 1)
        XCTAssertEqual(still.filter { $0.kind == .received }.count, 13)
        // Léa's phone is beside her plate, not by "you".
        let lea = try XCTUnwrap(try scene("route").plates.first { $0.text.text(en) == "Léa" })
        XCTAssertLessThan(abs(received[0].x - (lea.x + lea.w / 2)), 6)
        XCTAssertFalse(still.contains { $0.kind == .message || $0.kind == .ahead }, "the message is inside the phone")
    }

    /// Three copies leave together, each a 2 × 2 block.
    func testCopiesLeaveTogether() throws {
        let drawing = try scene("welcome-low").drawing
        XCTAssertEqual(drawing.dots(at: 0.2).filter { $0.kind == .message }.count, 12)
        // Between the deposit and the pick-up nothing moves.
        XCTAssertEqual(drawing.dots(at: 1.8).filter { $0.kind == .message }.count, 0)
        XCTAssertEqual(drawing.dots(at: 2.1).filter { $0.kind == .message }.count, 4)
    }

    /// A relay keeps its centre until it goes down, then loses it, and the
    /// path through it dims.
    func testRelayGoesDown() throws {
        let drawing = try scene("relay-down").drawing
        let after = kinds(drawing.still())
        let arms = after.filter { $0.value == .relayDown }.keys
        XCTAssertEqual(arms.count, 4)
        let centre = try XCTUnwrap(after.first { $0.value == .off }?.key)
        XCTAssertTrue(arms.allSatisfy { abs($0.x - centre.x) + abs($0.y - centre.y) == 1 })
        let before = kinds(drawing.dots(at: 0))
        XCTAssertEqual(before[centre], .relay)
        XCTAssertTrue(arms.allSatisfy { before[$0] == .relay })
        // Lit dots of the abandoned path fall back to "ahead".
        let fallen = after.filter { $0.value == .ahead }.keys
        XCTAssertTrue(drawing.instants.contains { time in
            let then = kinds(drawing.dots(at: time))
            let lit = fallen.filter { cell in then[cell] == .route }
            return lit.count >= 10
        }, "the path was never travelled")
    }

    func testPictogramLights() throws {
        let drawing = try scene("words").drawing
        XCTAssertEqual(drawing.instants, [0.9])
        let before = drawing.dots(at: 0.899)
        XCTAssertEqual(before.filter { $0.kind == .pictoDim }.count, 43)
        XCTAssertEqual(before.filter { $0.kind == .picto }.count, 46)
        XCTAssertEqual(drawing.dots(at: 0.9).filter { $0.kind == .pictoDim }.count, 0)
    }

    func testInstantsTellTheWholeStory() throws {
        for id in Self.scenes {
            let drawing = try scene(id).drawing
            XCTAssertEqual(drawing.instants, Array(Set(drawing.instants)).sorted(), id)
            XCTAssertLessThanOrEqual(drawing.instants.last ?? 0, DotSky.sceneMax, id)
            XCTAssertEqual(drawing.dots(at: drawing.instants.last ?? 0), drawing.still(), "\(id) ends on its still")
            // Nothing changes between two instants: no redraw is missing.
            for (now, next) in zip(drawing.instants, drawing.instants.dropFirst()) {
                XCTAssertEqual(drawing.dots(at: now), drawing.dots(at: (now + next) / 2), "\(id) at \(now)")
            }
            // Each route steps at 40 ms or more.
            for block in drawing.blocks {
                for (a, b) in zip(block.steps, block.steps.dropFirst()) { XCTAssertGreaterThanOrEqual(b.t - a.t, 40, id) }
            }
        }
        for id in ["second-device", "contacts-back"] { // one route
            let instants = try scene(id).drawing.instants
            for (a, b) in zip(instants, instants.dropFirst()) { XCTAssertGreaterThan(b - a, 0.0399, id) }
        }
    }

    /// One star at a time, only while a repeating scene runs.
    func testTwinkle() throws {
        let drawing = try scene("quiet").drawing
        let lit = try XCTUnwrap(drawing.twinkle(at: 0.2))
        XCTAssertEqual(lit.kind, .bright)
        XCTAssertTrue(drawing.field(width: drawing.cols).contains { $0.x == lit.x && $0.y == lit.y && $0.kind == .star })
        XCTAssertNil(drawing.twinkle(at: 0.5))
        XCTAssertNil(drawing.twinkle(at: .infinity))
    }

    /// A drawing built from values, as one from a file: a phone, a path to a
    /// relay, a copy that goes into it, a plate and a key.
    func testADrawingFromValues() async throws {
        let cells: [SkyDrawing.Cell] = [
            .init(x: 10, y: 5, kind: .phone, before: nil, t: nil, u: nil),
            .init(x: 11, y: 5, kind: .route, before: nil, t: 40, u: nil),
            .init(x: 12, y: 5, kind: .route, before: nil, t: 80, u: nil),
            .init(x: 14, y: 5, kind: .kept, before: .relay, t: nil, u: 120),
        ]
        let copy = SkyDrawing.Block(steps: [.init(x: 11, y: 5, t: 40, hidden: nil), .init(x: 12, y: 5, t: 80, hidden: nil)],
                                    arrivals: [120])
        let drawing = SkyDrawing(cols: 24, rows: 11, cells: cells, blocks: [copy],
                                 covered: Set(cells.map { SkyDrawing.Place(x: $0.x, y: $0.y) }), seed: 1, density: 0)
        XCTAssertEqual(drawing.instants, [0.04, 0.08, 0.12])
        XCTAssertEqual(kinds(drawing.dots(at: 0)),
                       [Cell(10, 5): .phone, Cell(11, 5): .ahead, Cell(12, 5): .ahead, Cell(14, 5): .relay])
        XCTAssertEqual(drawing.dots(at: 0.08).filter { $0.kind == .message }.count, 4)
        XCTAssertEqual(kinds(drawing.still()),
                       [Cell(10, 5): .phone, Cell(11, 5): .route, Cell(12, 5): .route, Cell(14, 5): .kept])
        XCTAssertEqual(drawing.field(width: 24).count, 24 * 11 - 4)

        let size = SkyPlate.size(of: "Léa", typeSize: .large)
        let plate = SkyPlate(text: "Léa", frame: CGRect(x: 36, y: 28, width: size.width + 12, height: 16))
        XCTAssertNil(SkyPlate.width(for: [plate.frame.offsetBy(dx: 0, dy: -12)], over: drawing), "over the phone")
        XCTAssertEqual(SkyPlate.width(for: [plate.frame], over: drawing), 96)
        func sky(_ plates: [SkyPlate]) -> some View {
            VStack {
                SkyPicture(drawing: drawing, time: .infinity, play: .once, plates: plates)
                SkyKey(entries: [.init(kind: .kept, name: nil, text: "relay"), .init(kind: .picto, name: "key", text: "key")])
            }
        }
        let with = try window(sky([plate]), width: 200, height: 160)
        let (without, again) = (try window(sky([]), width: 200, height: 160), try window(sky([]), width: 200, height: 160))
        defer { for window in [with, without, again] { window.isHidden = true } }
        // More than two renderings of the same sky differ.
        var (plated, noise): (Float, Float) = (0, 0)
        try await until("the plate is not drawn") {
            let bare = try self.pixels(without)
            plated = try self.pixels(with).distance(to: bare)
            noise = try self.pixels(again).distance(to: bare)
            return plated > 3 * noise
        }
        XCTAssertGreaterThan(plated, 3 * noise)
    }

    /// Blanche blinks in a cycle that repeats, in her own pose only.
    func testBlancheBlinksOnlyWhenRepeating() throws {
        let mascot = try XCTUnwrap(try scene("route").mascot)
        XCTAssertEqual(mascot.drawing(at: 2.05, play: .repeats, pose: nil), "sitting-blink")
        XCTAssertEqual(mascot.drawing(at: 2.7, play: .repeats, pose: "sitting"), "sitting-wag")
        XCTAssertEqual(mascot.drawing(at: 2.05, play: .once, pose: nil), "sitting")
        XCTAssertEqual(mascot.drawing(at: 2.05, play: .repeats, pose: "worried"), "worried")
        XCTAssertEqual(mascot.drawing(at: .infinity, play: .repeats, pose: nil), "sitting")
    }

    // MARK: Colours

    func testKindsUseTheirToken() {
        let small: Set<SkyKind> = [.off, .star, .bright, .ahead, .relayDown, .provider, .pictoDim]
        for kind in SkyKind.allCases {
            XCTAssertEqual(kind.share, small.contains(kind) ? 0.6 : 0.76, "\(kind)")
        }
        let tokens: [(SkyKind, Color)] = [
            (.off, DotSkyColor.off), (.star, DotSkyColor.star), (.bright, DotSkyColor.lit), (.relay, DotSkyColor.node),
            (.relayDown, DotSkyColor.ahead), (.kept, DotSkyColor.lit), (.phone, DotSkyColor.route),
            (.route, DotSkyColor.route), (.ahead, DotSkyColor.ahead), (.message, DotSkyColor.lit),
            (.received, DotSkyColor.lit), (.sealed, DotSkyColor.lit), (.provider, DotSkyColor.ahead),
            (.ble, DotSkyColor.ble), (.wifi, DotSkyColor.wifi), (.lora, DotSkyColor.lora), (.net, DotSkyColor.net),
            (.picto, DotSkyColor.node), (.pictoDim, DotSkyColor.ahead),
        ]
        XCTAssertEqual(tokens.count, SkyKind.allCases.count)
        for (kind, color) in tokens { XCTAssertEqual(kind.color, color, "\(kind)") }
    }

    // MARK: The clock

    private let start = Date(timeIntervalSinceReferenceDate: 800_000_000.123)
    private func at(_ seconds: TimeInterval) -> Date { start.addingTimeInterval(seconds) }

    func testOnceEndsOnTheStill() {
        var clock = SkyClock()
        clock.run(true, at: start)
        XCTAssertEqual(clock.time(at: at(1.5), play: .once, story: 3), 1.5, accuracy: 0.001)
        for later in [3, 9.9, 10, 10.5, 3600] {
            XCTAssertEqual(clock.time(at: at(later), play: .once, story: 3), .infinity, "\(later)")
        }
    }

    func testRepeatsStartAgain() {
        var clock = SkyClock()
        clock.run(true, at: start)
        for (elapsed, shown) in [(1.5, 1.5), (9.9, 9.9), (10, 0), (11.5, 1.5), (31.5, 1.5)] {
            XCTAssertEqual(clock.time(at: at(elapsed), play: .repeats, story: 3), shown, accuracy: 0.001, "\(elapsed)")
        }
    }

    /// A scene that has played once does not play again when its view comes
    /// back; one cut short goes on from where it was.
    func testOnceNeverPlaysAgain() {
        var clock = SkyClock()
        clock.run(true, at: start)
        clock.run(false, at: at(1))
        XCTAssertEqual(clock.time(at: at(500), play: .once, story: 3), 1, accuracy: 0.001, "nothing advances")
        clock.run(true, at: at(500))
        XCTAssertEqual(clock.time(at: at(500.5), play: .once, story: 3), 1.5, accuracy: 0.001)
        clock.run(false, at: at(504))
        clock.run(true, at: at(600))
        XCTAssertEqual(clock.time(at: at(600), play: .once, story: 3), .infinity)
        XCTAssertEqual(clock.time(at: at(600.5), play: .once, story: 3), .infinity)
    }

    /// A story cut short stays on its still, whatever runs after it.
    func testAFinishedStoryStaysOnItsStill() {
        var clock = SkyClock()
        XCTAssertFalse(clock.hasBegun)
        clock.run(true, at: start)
        clock.run(false, at: at(1))
        XCTAssertTrue(clock.hasBegun)
        clock.finish()
        clock.run(true, at: at(5))
        XCTAssertNil(clock.origin)
        XCTAssertEqual(clock.time(at: at(5.1), play: .once, story: 3), .infinity)
    }

    /// Pause shows the still at once; Play starts from the beginning.
    func testPauseShowsTheStill() {
        var clock = SkyClock()
        clock.run(true, at: start)
        clock.pause()
        XCTAssertTrue(clock.isPaused)
        XCTAssertEqual(clock.time(at: at(1), play: .repeats, story: 3), .infinity)
        clock.run(false, at: at(1))
        clock.run(true, at: at(2))
        XCTAssertEqual(clock.time(at: at(3), play: .repeats, story: 3), .infinity, "only Play ends a pause")
        clock.play()
        clock.run(true, at: at(20))
        XCTAssertEqual(clock.time(at: at(21), play: .repeats, story: 3), 1, accuracy: 0.001)
    }

    func testNothingRunsUnseenOrUnderReducedMotion() {
        XCTAssertTrue(SkyStage(shown: true, seen: true, active: true).runs)
        XCTAssertFalse(SkyStage(shown: false, seen: true, active: true).runs)
        XCTAssertFalse(SkyStage(shown: true, seen: false, active: true).runs)
        XCTAssertFalse(SkyStage(shown: true, seen: true, active: false).runs)
        XCTAssertFalse(SkyStage(shown: true, seen: true, active: true, waits: true).runs, "another scene plays")
        let stills = [SkyStage(shown: true, seen: true, active: true, reduceMotion: true),
                      SkyStage(shown: true, seen: true, active: true, lowPower: true),
                      SkyStage(shown: true, seen: true, active: true, testsOff: true)]
        for stage in stills {
            XCTAssertTrue(stage.isStill, "\(stage)")
            XCTAssertFalse(stage.runs, "\(stage)")
        }
        XCTAssertFalse(SkyStage(shown: false, seen: false, active: false).isStill, "out of sight is not a still")
    }

    /// At least half of the sky in the scroll view.
    func testHalfASkyIsSeen() {
        let sky = CGSize(width: 300, height: 100)
        XCTAssertTrue(SkyStage.sees(sky, in: nil), "no scroll view")
        XCTAssertTrue(SkyStage.sees(sky, in: CGRect(x: 0, y: 50, width: 300, height: 600)))
        XCTAssertFalse(SkyStage.sees(sky, in: CGRect(x: 0, y: 51, width: 300, height: 600)))
        XCTAssertFalse(SkyStage.sees(sky, in: CGRect(x: 0, y: 400, width: 300, height: 600)))
        for bounds in [nil, CGRect(x: 0, y: 0, width: 300, height: 600)] {
            XCTAssertFalse(SkyStage.sees(.zero, in: bounds), "it did not fit: nothing is drawn")
        }
    }

    // MARK: The schedule

    func testScheduleRedrawsOnlyAtTheInstants() {
        var clock = SkyClock()
        let rest = SkySchedule(clock: clock, play: .once, offsets: [0.9])
        XCTAssertEqual(Array(rest.entries(from: at(5), mode: .normal)), [at(5)], "a clock that does not run draws once")
        clock.run(true, at: start)
        func offsets(_ play: SkyPlay, from: TimeInterval, _ count: Int) -> [TimeInterval] {
            SkySchedule(clock: clock, play: play, offsets: [0.04, 0.9]).entries(from: at(from), mode: .normal)
                .prefix(count).map { ($0.timeIntervalSince(start) * 1000).rounded() / 1000 }
        }
        XCTAssertEqual(offsets(.once, from: 0, 9), [0, 0.04, 0.9, 0.94], "then one date more, which is not drawn")
        XCTAssertEqual(offsets(.repeats, from: 0, 7), [0, 0.04, 0.9, 10, 10.04, 10.9, 20])
        // Asked in the middle, it begins with what shows then.
        XCTAssertEqual(offsets(.repeats, from: 10.5, 3), [10.04, 10.9, 20])
        XCTAssertEqual(offsets(.once, from: 0.9, 9), [0.9, 0.94])
    }

    /// An instant drawn at its own date shows its own dots: the rounding of
    /// dates never leaves a redraw one step behind.
    func testEveryRedrawShowsItsInstant() throws {
        let drawing = try scene("route").drawing
        var clock = SkyClock()
        clock.run(true, at: start)
        let schedule = SkySchedule(clock: clock, play: .repeats, offsets: drawing.instants)
        let dates = Array(schedule.entries(from: at(40), mode: .normal).prefix(drawing.instants.count))
        XCTAssertEqual(dates.count, drawing.instants.count)
        for (date, instant) in zip(dates, drawing.instants) {
            XCTAssertEqual(drawing.dots(at: clock.time(at: date, play: .repeats, story: 3)), drawing.dots(at: instant), "\(instant)")
        }
    }

    // MARK: Plates

    func testPlatesFitAtTheDefaultSize() throws {
        for id in Self.scenes {
            let scene = try scene(id)
            for locale in [en, fr] {
                let plates = SkyPlate.placed(of: scene, locale: locale, typeSize: .large)
                XCTAssertEqual(SkyPlate.width(for: plates.map(\.frame), over: scene.drawing), 288, "\(id) \(locale.identifier)")
            }
        }
    }

    /// The size read from the font is the size `Text` takes.
    func testPlatesAreMeasured() throws {
        let scene = try scene("second-device")
        for (size, category) in [(DynamicTypeSize.large, UIContentSizeCategory.large), (.xxxLarge, .extraExtraExtraLarge)] {
            for word in scene.plates.map({ $0.text.text(fr) }) {
                let host = UIHostingController(rootView: Text(verbatim: word).font(.bMeta).environment(\.dynamicTypeSize, size))
                host.traitOverrides.preferredContentSizeCategory = category
                let text = host.sizeThatFits(in: CGSize(width: 1000, height: 1000))
                let measured = SkyPlate.size(of: word, typeSize: size)
                XCTAssertEqual(measured.width, text.width, accuracy: 1, "\(word) \(size)")
                XCTAssertEqual(measured.height, text.height, accuracy: 1, "\(word) \(size)")
            }
        }
    }

    func testPlatesGiveWay() throws {
        let drawing = try scene("quiet").drawing // nothing but stars
        func width(_ frames: CGRect...) -> CGFloat? { SkyPlate.width(for: frames, over: drawing) }
        XCTAssertEqual(width(CGRect(x: 10, y: 0, width: 60, height: 20)), 288)
        // Past the composition: a wider sky takes it.
        XCTAssertEqual(width(CGRect(x: 240, y: 0, width: 56, height: 20)), 300)
        XCTAssertNil(width(CGRect(x: 10, y: 150, width: 60, height: 20)), "under the sky")
        XCTAssertNil(width(CGRect(x: 10, y: 0, width: 60, height: 20), CGRect(x: 69, y: 10, width: 60, height: 20)), "one on another")
        XCTAssertEqual(width(CGRect(x: 10, y: 0, width: 60, height: 20), CGRect(x: 70, y: 0, width: 60, height: 20)), 288)
        // Grown over a shape, a plate would hide what it names.
        let route = try scene("route")
        let relay = try XCTUnwrap(SkyPlate.placed(of: route, locale: en, typeSize: .large).first { $0.text == "relay" }).frame
        XCTAssertNil(SkyPlate.width(for: [relay.union(relay.offsetBy(dx: 0, dy: 12))], over: route.drawing))
    }

    /// The plates kept from one `body` to the next follow what they are for.
    func testMeasuredPlatesFollowTheirScene() throws {
        let (words, route) = (try scene("words"), try scene("route"))
        let measured = SkyMeasuredPlates<String>()
        let asked: [(SkyScene, Locale, DynamicTypeSize)] = [(words, en, .large), (words, en, .large), (words, fr, .large),
                                                            (words, fr, .xxxLarge), (route, fr, .xxxLarge), (route, fr, .large)]
        for (scene, locale, size) in asked {
            let (plates, width) = measured.plates(of: scene, locale: locale, typeSize: size)
            let fresh = SkyPlate.placed(of: scene, locale: locale, typeSize: size)
            XCTAssertEqual(plates.map(\.text), fresh.map(\.text), "\(scene.id) \(size)")
            XCTAssertEqual(plates.map(\.frame), fresh.map(\.frame), "\(scene.id) \(size)")
            XCTAssertEqual(width, SkyPlate.width(for: fresh.map(\.frame), over: scene.drawing), "\(scene.id) \(size)")
        }
    }

    /// Measured once for the same subject, language and text size.
    func testPlatesAreMeasuredOnce() {
        let measured = SkyMeasuredPlates<Int>()
        var count = 0
        func ask(_ id: Int, _ locale: Locale, _ size: DynamicTypeSize) {
            _ = measured.plates(of: id, locale: locale, typeSize: size) { count += 1; return ([], nil) }
        }
        for _ in 0..<3 { ask(1, en, .large) }
        XCTAssertEqual(count, 1)
        ask(2, en, .large)
        ask(2, Locale(identifier: "fr_FR"), .large)
        ask(2, Locale(identifier: "fr_FR"), .small)
        XCTAssertEqual(count, 4)
    }

    // MARK: Pause

    /// The button's plate hides no shape, no word and no Blanche, on every
    /// width an iPhone gives a sky and at every text size that keeps plates.
    func testPauseHasAClearCorner() throws {
        let sizes: [DynamicTypeSize] = [.xSmall, .small, .medium, .large, .xLarge, .xxLarge, .xxxLarge]
        for id in ["route", "welcome-low", "relay-down"] {
            let scene = try scene(id)
            for size in sizes {
                for locale in [en, fr] { checkPause(scene, locale, size) }
            }
        }
    }

    private func checkPause(_ scene: SkyScene, _ locale: Locale, _ size: DynamicTypeSize) {
        let drawing = scene.drawing
        var plates = SkyPlate.placed(of: scene, locale: locale, typeSize: size).map(\.frame)
        let needed = SkyPlate.width(for: plates, over: drawing)
        if needed == nil { plates = [] } // the key names the shapes
        for cols in 81...110 where CGFloat(cols) * DotSky.pitch >= needed ?? 0 {
            let corner = SkyCorner.clear(of: drawing, plates: plates, cols: cols)
            let left = CGFloat(SkyDrawing.left(cols: cols, of: drawing.cols))
            let plate = corner.plate(cols: cols, rows: drawing.rows).offsetBy(dx: -left, dy: 0)
            let points = plate.applying(CGAffineTransform(scaleX: DotSky.pitch, y: DotSky.pitch))
            let from = "\(scene.id) \(locale.identifier) \(size), \(cols) cells, \(corner)"
            XCTAssertFalse(drawing.covered.contains { plate.contains(CGPoint(x: $0.x, y: $0.y)) }, from)
            XCTAssertFalse(plates.contains(where: points.intersects), from)
        }
    }

    /// With no room beside the drawing, Léa's plate and Blanche hold the
    /// right corners of `route`.
    func testPauseLeavesATakenCorner() throws {
        XCTAssertEqual(SkyCorner.clear(of: try scene("route").drawing, plates: [], cols: 72), .topLeading)
    }

    func testPauseNames() {
        XCTAssertEqual(SkyView.pauseName(paused: false, title: "A quiet sky", locale: en), "Pause: A quiet sky")
        XCTAssertEqual(SkyView.pauseName(paused: true, title: "A quiet sky", locale: en), "Play: A quiet sky")
        XCTAssertEqual(SkyView.pauseName(paused: false, title: "Un ciel calme", locale: fr), "Pause\u{a0}: Un ciel calme")
        XCTAssertEqual(SkyView.pauseName(paused: true, title: "Un ciel calme", locale: fr), "Lecture\u{a0}: Un ciel calme")
    }

    // MARK: What VoiceOver reads

    private func screen(_ scene: SkyScene, _ play: SkyPlay, key: Bool = true, size: DynamicTypeSize = .large) -> some View {
        SkyView(scene, play: play, showsKey: key)
            .environment(\.scenePhase, .active)
            .environment(\.locale, fr)
            .dynamicTypeSize(size)
    }

    func testASceneIsOneImage() throws {
        let scene = try scene("route")
        let image = try XCTUnwrap(AccessibilityProbe.element(labelled: scene.title(fr), in: screen(scene, .repeats)))
        XCTAssertEqual(image.accessibilityValue, scene.description(fr))
        XCTAssertTrue(image.accessibilityTraits.contains(.image))
        for word in ["toi", "relais", "Léa", "chemin parcouru"] {
            XCTAssertNil(AccessibilityProbe.element(labelled: word, in: screen(scene, .repeats)), "\(word) is read twice")
        }
        let large = screen(scene, .repeats, size: .accessibility1)
        XCTAssertNil(AccessibilityProbe.element(labelled: scene.title(fr), in: large), "drawn at an accessibility size")
    }

    func testOnlyARepeatingSceneHasPause() throws {
        try XCTSkipIf(UIAccessibility.isReduceMotionEnabled || ProcessInfo.processInfo.isLowPowerModeEnabled)
        let scene = try scene("route")
        let name = SkyView.pauseName(paused: false, title: scene.title(fr), locale: fr)
        let button = try XCTUnwrap(AccessibilityProbe.element(labelled: name, in: screen(scene, .repeats)))
        XCTAssertTrue(button.accessibilityTraits.contains(.button))
        XCTAssertGreaterThanOrEqual(button.accessibilityFrame.width, 44)
        XCTAssertGreaterThanOrEqual(button.accessibilityFrame.height, 44)
        XCTAssertNil(AccessibilityProbe.element(labelled: name, in: screen(scene, .once)))
    }

    /// A press shows the still and offers Play; another plays again.
    func testPauseAndPlay() async throws {
        try XCTSkipIf(UIAccessibility.isReduceMotionEnabled || ProcessInfo.processInfo.isLowPowerModeEnabled)
        let scene = try scene("route")
        let names = [false, true].map { SkyView.pauseName(paused: $0, title: scene.title(fr), locale: fr) }
        // The probe also switches accessibility on for the process.
        XCTAssertNotNil(AccessibilityProbe.element(labelled: names[0], in: screen(scene, .repeats)))
        let window = try window(screen(scene, .repeats), width: 335, height: 200)
        defer { window.isHidden = true }
        for (now, next) in [(names[0], names[1]), (names[1], names[0])] {
            try await until("no \(now)") { AccessibilityProbe.find(now, in: window) != nil }
            let button = try XCTUnwrap(AccessibilityProbe.find(now, in: window), now)
            XCTAssertNil(AccessibilityProbe.find(next, in: window))
            XCTAssertTrue(button.accessibilityActivate())
        }
        try await until("it does not play again") { AccessibilityProbe.find(names[0], in: window) != nil }
    }

    // MARK: On a screen

    /// Without a window scene nothing is drawn.
    private func window(_ root: some View, phase: ScenePhase = .active, width: CGFloat = 335, height: CGFloat = 120) throws -> UIWindow {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let window = UIWindow(windowScene: try XCTUnwrap(scenes.first))
        window.frame = CGRect(x: 0, y: 0, width: width, height: height)
        window.rootViewController = UIHostingController(rootView: root.environment(\.scenePhase, phase).ignoresSafeArea())
        window.makeKeyAndVisible()
        window.layoutIfNeeded()
        return window
    }

    private func pixels(_ view: UIView, line: UInt = #line) throws -> ScreenPixels {
        try XCTUnwrap(ScreenPixels(view), "nothing is drawn", line: line)
    }

    /// Which of the two references a window shows now.
    private func look(_ window: UIWindow, _ first: UIWindow, _ last: UIWindow, line: UInt = #line) throws -> ScreenLook {
        ScreenLook(try pixels(window, line: line), first: try pixels(first, line: line), last: try pixels(last, line: line))
    }

    /// Waits until a window shows a reference. The distances are in the log
    /// either way: they tell how alike two renderings are on that machine.
    private func until(_ window: UIWindow, shows answer: ScreenLook.Answer, _ first: UIWindow, _ last: UIWindow,
                       _ failure: String, file: StaticString = #filePath, line: UInt = #line) async throws {
        let deadline = Date().addingTimeInterval(30)
        var now = try look(window, first, last, line: line)
        while now.answer != answer {
            if Date() > deadline { return XCTFail("\(failure): \(now)", file: file, line: line) }
            try await Task.sleep(for: .seconds(0.05))
            now = try look(window, first, last, line: line)
        }
        print("Sky, line \(line): \(now)")
    }

    /// Waits for a slow machine. Asleep, not in a nested run loop: a timeline
    /// does not advance there.
    private func until(_ failure: String, file: StaticString = #filePath, line: UInt = #line, _ condition: () throws -> Bool) async throws {
        let deadline = Date().addingTimeInterval(30)
        while try !condition() {
            if Date() > deadline { return XCTFail(failure, file: file, line: line) }
            try await Task.sleep(for: .seconds(0.05))
        }
    }

    /// Increase Contrast: no off dot and no star, only what means something.
    func testIncreaseContrastDropsTheField() async throws {
        let quiet = SkyCanvas(drawing: try scene("quiet").drawing, time: 0.2, twinkles: true)
        let (sky, starry) = (try window(quiet, height: 200), try window(quiet, height: 200))
        let bare = try window(Color.surface.frame(height: 41 * DotSky.pitch), height: 200)
        defer { for window in [sky, starry, bare] { window.isHidden = true } }
        try await until(sky, shows: .first, starry, bare, "no star is drawn")
        for window in [sky, bare] { window.rootViewController?.traitOverrides.accessibilityContrast = .high }
        // One star left would weigh little in a distance: no pixel may differ.
        var peak = Float.infinity
        try await until("the field stays") {
            peak = try self.pixels(sky).peak(to: try self.pixels(bare))
            return peak <= Self.flat
        }
        XCTAssertLessThanOrEqual(peak, Self.flat)
    }

    /// What two renderings of one plain colour may differ by, in levels.
    private static let flat: Float = 2

    /// The comparison itself: a slight noise changes nothing, and what is not
    /// one of the two pictures is neither.
    func testAPictureIsToldByWhatItShows() async throws {
        let (scene, first, last) = try words(endingAt: 500)
        let others: [(String, UIWindow)] = [
            ("blank", try window(Color.surface)),
            ("another scene", try window(SkyCanvas(drawing: try self.scene("route").drawing, time: 0))),
            ("no plate", try window(SkyPicture(drawing: scene.drawing, time: 0, play: .once, plates: []))),
            ("another size", try window(Color.surface, width: 300)),
        ]
        defer { for window in [first, last] + others.map(\.1) { window.isHidden = true } }
        try await until(first, shows: .first, first, last, "the references are alike")
        let (start, end) = (try pixels(first), try pixels(last))
        XCTAssertEqual(ScreenLook(end, first: start, last: end).answer, .last)
        for (name, window) in others {
            let look = ScreenLook(try pixels(window), first: start, last: end)
            print("Sky, \(name): \(look)")
            XCTAssertEqual(look.answer, .neither, "\(name): \(look)")
        }
        XCTAssertEqual(ScreenLook(start, first: start, last: start).answer, .neither, "the references are one picture")
        for (picture, answer) in [(start, ScreenLook.Answer.first), (end, .last)] {
            let look = ScreenLook(noisy(picture), first: start, last: end)
            print("Sky, noise: \(look)")
            XCTAssertGreaterThan(min(look.toFirst, look.toLast), 0, "no noise")
            XCTAssertEqual(look.answer, answer, "\(look)")
        }
    }

    /// Up to a level and a half more or less in every colour of every pixel, the same at each run.
    private func noisy(_ picture: ScreenPixels) -> ScreenPixels {
        var picture = picture
        var state: UInt32 = 1
        for i in picture.levels.indices {
            state = state &* 1_664_525 &+ 1_013_904_223
            picture.levels[i] += Float(state >> 16 & 3) - 1.5
        }
        return picture
    }

    /// `words`, whose sheet lights at `end` milliseconds and nothing else
    /// moves, and its first and last pictures.
    private func words(endingAt end: Int) throws -> (scene: SkyScene, first: UIWindow, last: UIWindow) {
        let scene = try words(end)
        let plates = SkyPlate.placed(of: scene, locale: en, typeSize: .large)
        func picture(_ time: TimeInterval) throws -> UIWindow {
            try window(SkyPicture(drawing: scene.drawing, time: time, play: .once, plates: plates))
        }
        return (scene, try picture(0), try picture(.infinity))
    }

    private func words(_ end: Int, id: String = "words") throws -> SkyScene {
        let url = try XCTUnwrap(Bundle.main.url(forResource: "words", withExtension: "json"))
        let text = try String(contentsOf: url, encoding: .utf8).replacingOccurrences(of: #""at": 900"#, with: #""at": \#(end)"#)
            .replacingOccurrences(of: #""id": "words""#, with: #""id": "\#(id)""#)
        let scene = try JSONDecoder().decode(SkyScene.self, from: Data(text.utf8))
        XCTAssertEqual(scene.drawing.instants, [SkyDrawing.seconds(end)])
        XCTAssertEqual(scene.id, id)
        return scene
    }

    /// The real view plays, ends on its still, and stays there when it goes
    /// and comes back.
    func testASceneOnScreenPlaysOnce() async throws {
        try XCTSkipIf(UIAccessibility.isReduceMotionEnabled || ProcessInfo.processInfo.isLowPowerModeEnabled)
        let (scene, first, last) = try words(endingAt: 4000)
        let live = try window(SkyView(scene, play: .once, showsKey: false).environment(\.locale, en))
        defer { for window in [first, last, live] { window.isHidden = true } }
        try await until(live, shows: .first, first, last, "the story does not begin")
        try await until(live, shows: .last, first, last, "it does not end on its still")
        // The same view leaves the window and returns: its first picture never does.
        let host = live.rootViewController
        live.rootViewController = UIViewController()
        try await Task.sleep(for: .seconds(0.2))
        live.rootViewController = host
        for _ in 0..<10 {
            let now = try look(live, first, last)
            XCTAssertNotEqual(now.answer, .first, "it plays again: \(now)")
            try await Task.sleep(for: .seconds(0.05))
        }
        try await until(live, shows: .last, first, last, "the still is gone")
    }

    @Observable @MainActor final class Showing {
        var scene: SkyScene
        init(_ scene: SkyScene) { self.scene = scene }
    }

    private struct Swapped: View {
        let showing: Showing
        var body: some View { SkyView(showing.scene, play: .once, showsKey: false) }
    }

    /// Another scene in the place of one that is over tells its own story,
    /// from its first picture.
    func testASceneSwappedInPlacePlays() async throws {
        try XCTSkipIf(UIAccessibility.isReduceMotionEnabled || ProcessInfo.processInfo.isLowPowerModeEnabled)
        let (scene, first, last) = try words(endingAt: 500)
        let showing = Showing(scene)
        let live = try window(Swapped(showing: showing).environment(\.locale, en))
        defer { for window in [first, last, live] { window.isHidden = true } }
        try await until(live, shows: .last, first, last, "it does not end on its still")
        showing.scene = try words(4000, id: "next")
        try await until(live, shows: .first, first, last, "the next one does not begin")
        try await until(live, shows: .last, first, last, "the next one does not end")
    }

    /// Behind another app, nothing advances.
    func testASceneWaitsInTheBackground() async throws {
        try XCTSkipIf(UIAccessibility.isReduceMotionEnabled || ProcessInfo.processInfo.isLowPowerModeEnabled)
        let (scene, first, last) = try words(endingAt: 500)
        let live = try window(SkyView(scene, play: .once, showsKey: false).environment(\.locale, en), phase: .background)
        defer { for window in [first, last, live] { window.isHidden = true } }
        try await until(live, shows: .first, first, last, "it is not drawn")
        try await Task.sleep(for: .seconds(1.5))
        let now = try look(live, first, last)
        XCTAssertEqual(now.answer, .first, "it plays unseen: \(now)")
    }

    /// Two scenes on one screen: the second stands on its first picture until
    /// the first is over, then plays. Its own story is the shorter: did it
    /// not wait, it would end long before.
    func testASceneWaitsForAnother() async throws {
        try XCTSkipIf(UIAccessibility.isReduceMotionEnabled || ProcessInfo.processInfo.isLowPowerModeEnabled)
        let (scene, first, last) = try words(endingAt: 500)
        let turn = Turn()
        let before = try window(SkyView(try words(4000), play: .once, showsKey: false, onEnd: { turn.ended = true }).environment(\.locale, en))
        let after = try window(Waiting(scene: scene, turn: turn).environment(\.locale, en))
        defer { for window in [first, last, before, after] { window.isHidden = true } }
        try await until(after, shows: .first, first, last, "it is not drawn")
        XCTAssertFalse(turn.ended, "too slow to see the second one wait")
        try await until("the end is not told") {
            let now = try self.look(after, first, last)
            if !turn.ended { XCTAssertEqual(now.answer, .first, "both move: \(now)") }
            return turn.ended
        }
        try await until(before, shows: .last, first, last, "the first does not end on its still")
        try await until(after, shows: .last, first, last, "it never plays")
    }

    /// A scene that cannot be drawn has no story to wait for, and leaves no
    /// gap where it would be.
    func testASceneThatDoesNotFitGivesItsTurnAndItsRoom() async throws {
        let turn = Turn()
        let scene = try scene("route")
        func sky(_ width: CGFloat) -> some View {
            SkyView(scene, play: .once, showsKey: false, gap: 12, onEnd: { turn.ended = true }).frame(width: width)
        }
        let narrow = try window(sky(200))
        defer { narrow.isHidden = true }
        try await until("the turn is kept") { turn.ended }
        let size = CGSize(width: 1000, height: 1000)
        XCTAssertEqual(UIHostingController(rootView: sky(200)).sizeThatFits(in: size).height, 0)
        XCTAssertEqual(UIHostingController(rootView: sky(335)).sizeThatFits(in: size).height, 164 + 12)
    }

    /// Scrolled away in the middle of its story, a scene is over: the other
    /// one has its turn, and nothing moves in the first on the way back.
    /// Behind another app it only waits.
    func testASceneScrolledAwayIsOver() async throws {
        try XCTSkipIf(UIAccessibility.isReduceMotionEnabled || ProcessInfo.processInfo.isLowPowerModeEnabled)
        let scene = try words(600_000)
        let turn = Turn()
        let plates = SkyPlate.placed(of: scene, locale: en, typeSize: .large)
        func picture(_ time: TimeInterval) throws -> UIWindow {
            try window(Scrolled(turn: turn) { SkyPicture(drawing: scene.drawing, time: time, play: .once, plates: plates) })
        }
        let (first, last) = (try picture(0), try picture(.infinity))
        let screen = try window(Scrolled(turn: turn) {
            SkyView(scene, play: .once, showsKey: false, onEnd: { turn.ended = true }).environment(\.locale, en)
        })
        defer { for window in [first, last, screen] { window.isHidden = true } }
        try await until(screen, shows: .first, first, last, "the story does not begin")
        try await Task.sleep(for: .seconds(0.3))
        turn.phase = .background
        try await Task.sleep(for: .seconds(0.3))
        turn.phase = .active
        try await Task.sleep(for: .seconds(0.3))
        XCTAssertFalse(turn.ended, "the background ends it")
        let now = try look(screen, first, last)
        XCTAssertEqual(now.answer, .first, "it moves: \(now)")
        let scroll = try XCTUnwrap(scrollView(in: screen))
        scroll.setContentOffset(CGPoint(x: 0, y: 400), animated: false)
        try await until("the turn is kept") { turn.ended }
        scroll.setContentOffset(.zero, animated: false)
        try await until(screen, shows: .last, first, last, "it is not on its still")
    }

    private func scrollView(in view: UIView) -> UIScrollView? {
        view as? UIScrollView ?? view.subviews.lazy.compactMap { self.scrollView(in: $0) }.first
    }

    private struct Scrolled<Sky: View>: View {
        let turn: Turn
        @ViewBuilder let sky: Sky
        var body: some View {
            ScrollView {
                VStack(spacing: 0) {
                    sky
                    Color.clear.frame(height: 800)
                }
            }
            .scrollIndicators(.hidden)
            // Its blur would cover half of so low a window.
            .scrollEdgeEffectHidden()
            .environment(\.scenePhase, turn.phase)
        }
    }

    @Observable @MainActor final class Turn {
        var ended = false
        var phase = ScenePhase.active
    }

    private struct Waiting: View {
        let scene: SkyScene
        let turn: Turn
        var body: some View { SkyView(scene, play: .once, showsKey: false, waits: !turn.ended) }
    }

    /// The explanation of a relay's reliability shows one going offline; the
    /// other explanations have no scene.
    func testOnlyReliabilityHasAScene() {
        XCTAssertEqual(NodeExplainSheet.scene(for: .reliability)?.id, "relay-down")
        for topic in [ExplainTopic.latency, .origin, .fill, .subscriptions, .pushLink, .mySubscriptions] {
            XCTAssertNil(NodeExplainSheet.scene(for: topic), topic.rawValue)
        }
    }
}
