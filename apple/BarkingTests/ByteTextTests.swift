import XCTest
@testable import Barking

/// Sizes in the bubbles (plan, Decisions "units"): binary, the locale's
/// separator, the total's unit and precision for a progress pair.
final class ByteTextTests: XCTestCase {
    private func bundle(_ lang: String) throws -> Bundle {
        let path = try XCTUnwrap(Bundle.main.path(forResource: lang, ofType: "lproj"))
        return try XCTUnwrap(Bundle(path: path))
    }

    private func size(_ bytes: UInt64, _ lang: String) throws -> String {
        ByteText.size(bytes, bundle: try bundle(lang), locale: Locale(identifier: lang))
    }

    private func progress(_ done: UInt64, _ total: UInt64, _ lang: String) throws -> String {
        ByteText.progress(done: done, total: total, bundle: try bundle(lang), locale: Locale(identifier: lang))
    }

    func testEnglishSizes() throws {
        XCTAssertEqual(try size(500, "en"), "1 KB")
        XCTAssertEqual(try size(2_411_725, "en"), "2.3 MB")
        XCTAssertEqual(try size(50_331_648, "en"), "48 MB")
    }

    func testFrenchSizes() throws {
        XCTAssertEqual(try size(2_411_725, "fr"), "2,3 Mo")
        XCTAssertEqual(try size(50_331_648, "fr"), "48 Mo")
        XCTAssertEqual(try size(839_680, "fr"), "820 Ko")
    }

    func testRoundingEdges() throws {
        XCTAssertEqual(try size(0, "en"), "1 KB", "at least 1")
        XCTAssertEqual(try size(1025, "en"), "2 KB", "rounded up")
        XCTAssertEqual(try size(1 << 20, "en"), "1.0 MB")
        XCTAssertEqual(try size(10_443_000, "en"), "10 MB", "9.96 MiB reads 10, not 10.0")
    }

    /// Above 1023 KiB a size reads in MB (F4): rounded up, it would read
    /// "1024 KB". Every reading switches at the same byte. Whole KiB group
    /// their thousands as the locale does.
    func testKilobytesEndAt1023() throws {
        let en = try bundle("en"), loc = Locale(identifier: "en")
        XCTAssertEqual(try size(1_047_552, "en"), "1,023 KB")
        XCTAssertEqual(try size(1_048_000, "en"), "1.0 MB", "1023.44 KiB, never 1024 KB")
        XCTAssertEqual(try size(1_048_000, "fr"), "1,0 Mo")
        XCTAssertEqual(ByteText.spoken(1_047_552, bundle: en, locale: loc), "1,023 kilobytes")
        XCTAssertEqual(ByteText.spoken(1_048_000, bundle: en, locale: loc), "1.0 megabytes")
        XCTAssertEqual(try progress(1_047_552, 1_047_552, "en"), "1,023 / 1,023 KB")
        XCTAssertEqual(try progress(1_048_000, 1_048_000, "en"), "1.0 / 1.0 MB")
        XCTAssertEqual(try progress(0, 1_048_000, "en"), "0.0 / 1.0 MB")
        XCTAssertEqual(ByteText.spokenProgress(done: 1_047_552, total: 1_047_552, bundle: en, locale: loc),
                       "1,023 of 1,023 KB")
        XCTAssertEqual(ByteText.spokenProgress(done: 1_048_000, total: 1_048_000, bundle: en, locale: loc),
                       "1.0 of 1.0 MB")
    }

    func testProgressUsesTheTotalsUnit() throws {
        XCTAssertEqual(try progress(12 << 20, 48 << 20, "fr"), "12 / 48 Mo")
        XCTAssertEqual(try progress(400 << 10, 2_411_725, "fr"), "0,3 / 2,3 Mo", "0.39 MiB done, rounded down")
        XCTAssertEqual(try progress(100 << 10, 300 << 10, "en"), "100 / 300 KB")
    }

    /// Nothing sent yet reads 0, never the size's "at least 1"; part of a
    /// KiB is not counted before it is done; done reads the total.
    func testProgressStartsAtZero() throws {
        XCTAssertEqual(try progress(0, 33 << 10, "en"), "0 / 33 KB")
        XCTAssertEqual(try progress(1_000, 33 << 10, "en"), "0 / 33 KB")
        XCTAssertEqual(try progress(33_500, 33_500, "en"), "33 / 33 KB")
        XCTAssertEqual(try progress(0, 48 << 20, "fr"), "0 / 48 Mo")
        XCTAssertEqual(ByteText.spokenProgress(done: 0, total: 33 << 10, bundle: try bundle("en"),
                                               locale: Locale(identifier: "en")), "0 of 33 KB")
    }

    /// The MiB side counts what is done, rounded down: it reads the total
    /// only once all of it is, even when the total itself rounds down.
    func testProgressInMegabytesReadsTheTotalOnlyWhenDone() throws {
        let total: UInt64 = 50_331_648 // 48.0 MiB
        XCTAssertEqual(try progress(total - 1, total, "en"), "47 / 48 MB")
        XCTAssertEqual(try progress(total - (total / 100), total, "en"), "47 / 48 MB", "47.5 MiB is not 48 yet")
        XCTAssertEqual(try progress(total, total, "en"), "48 / 48 MB")
        let odd: UInt64 = 50_750_000 // 48.4 MiB reads 48
        XCTAssertEqual(try progress(odd - 100_000, odd, "en"), "47 / 48 MB", "48.3 MiB done is not 48 of 48")
        XCTAssertEqual(try progress(odd, odd, "en"), "48 / 48 MB")
        let small: UInt64 = 2_411_725 // 2.3 MiB
        XCTAssertEqual(try progress(2_400_000, small, "en"), "2.2 / 2.3 MB", "2.29 MiB is not 2.3")
        XCTAssertEqual(try progress(1_350_000, small, "en"), "1.2 / 2.3 MB", "1.29 MiB rounded down, not up")
        XCTAssertEqual(try progress(small, small, "en"), "2.3 / 2.3 MB")
        XCTAssertEqual(ByteText.spokenProgress(done: total - 1, total: total, bundle: try bundle("en"),
                                               locale: Locale(identifier: "en")), "47 of 48 MB")
    }

    func testSpokenProgress() throws {
        XCTAssertEqual(ByteText.spokenProgress(done: 12 << 20, total: 48 << 20, bundle: try bundle("fr"),
                                               locale: Locale(identifier: "fr")), "12 sur 48 Mo")
        XCTAssertEqual(ByteText.spokenProgress(done: 12 << 20, total: 48 << 20, bundle: try bundle("en"),
                                               locale: Locale(identifier: "en")), "12 of 48 MB")
    }
}
