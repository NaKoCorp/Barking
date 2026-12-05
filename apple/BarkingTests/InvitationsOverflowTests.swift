import XCTest
@testable import Barking
@testable import BarkingKit

/// A full list of invitations (spec B8, B11): the line at the bottom of the
/// Invitations screen says what was removed or ignored, then goes at the
/// next opening, the counts acknowledged.
@MainActor
final class InvitationsOverflowTests: XCTestCase {
    private func lang(_ code: String) throws -> (bundle: Bundle, locale: Locale) {
        let path = try XCTUnwrap(Bundle.main.path(forResource: code, ofType: "lproj"))
        return (try XCTUnwrap(Bundle(path: path)), Locale(identifier: code))
    }

    /// Opening reads the counts, then acknowledges them: shown this time,
    /// gone the next.
    func testShownThenGoneAtNextOpening() async {
        let d = FakeDevice()
        d.overflow = RequestOverflow(evicted: 1, ignored: 3)
        let m = InvitationsModel(core: CoreService(device: d, runner: DirectRunner()))
        await m.open()
        XCTAssertEqual(m.overflow, RequestOverflow(evicted: 1, ignored: 3))
        XCTAssertEqual(m.overflowLines.count, 2)
        XCTAssertEqual(d.overflowAcks, 1)
        XCTAssertEqual(d.overflow, RequestOverflow(evicted: 0, ignored: 0))
        // A reload while shown keeps the line.
        await m.load()
        XCTAssertEqual(m.overflowLines.count, 2)
        let again = InvitationsModel(core: CoreService(device: d, runner: DirectRunner()))
        await again.open()
        XCTAssertTrue(again.overflowLines.isEmpty)
    }

    /// Nothing happened: no line.
    func testNoLineWithoutOverflow() async {
        let d = FakeDevice()
        let m = InvitationsModel(core: CoreService(device: d, runner: DirectRunner()))
        await m.open()
        XCTAssertTrue(m.overflowLines.isEmpty)
    }

    /// The texts of spec B11, in English and in French (tutoiement, ruling
    /// R50), singular and plural.
    func testTextsInBothLanguagesWithPlurals() throws {
        let en = try lang("en"), fr = try lang("fr")
        func lines(_ evicted: UInt32, _ ignored: UInt32, _ l: (bundle: Bundle, locale: Locale)) -> [String] {
            OverflowLine.texts(RequestOverflow(evicted: evicted, ignored: ignored), bundle: l.bundle, locale: l.locale)
        }
        XCTAssertEqual(lines(1, 0, en), ["The list is full. 1 unopened invitation was removed."])
        XCTAssertEqual(lines(3, 0, en), ["The list is full. 3 unopened invitations were removed."])
        XCTAssertEqual(lines(0, 1, en), ["The list is full. 1 new invitation was ignored. Remove some to receive more."])
        XCTAssertEqual(lines(0, 3, en), ["The list is full. 3 new invitations were ignored. Remove some to receive more."])
        XCTAssertEqual(lines(1, 0, fr), ["La liste est pleine. 1 invitation jamais ouverte a été retirée."])
        XCTAssertEqual(lines(3, 0, fr), ["La liste est pleine. 3 invitations jamais ouvertes ont été retirées."])
        XCTAssertEqual(lines(0, 1, fr),
                       ["La liste est pleine. 1 nouvelle invitation a été ignorée. Retire-en pour en recevoir d’autres."])
        XCTAssertEqual(lines(0, 3, fr),
                       ["La liste est pleine. 3 nouvelles invitations ont été ignorées. Retire-en pour en recevoir d’autres."])
        XCTAssertEqual(lines(3, 1, en), [
            "The list is full. 3 unopened invitations were removed.",
            "The list is full. 1 new invitation was ignored. Remove some to receive more.",
        ])
        XCTAssertTrue(lines(0, 0, en).isEmpty)
    }
}
