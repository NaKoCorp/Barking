import XCTest
@testable import Barking
@testable import BarkingKit

final class GifDetailsTests: XCTestCase {
    /// Blank fields count as absent: no author row, no empty tag.
    func testBlankFieldsAreAbsent() {
        let d = GifDetails(title: "  Wave \n", author: "  ", tags: ["wave", " ", " hi "])
        XCTAssertEqual(d.title, "Wave")
        XCTAssertNil(d.author)
        XCTAssertEqual(d.tags, ["wave", "hi"])
        XCTAssertFalse(d.isEmpty)
        XCTAssertTrue(GifDetails(title: " ", author: nil, tags: [""]).isEmpty)
    }

    /// A loaded GIF hands its details to the sheet; other states have none.
    func testLoadedStateCarriesDetails() {
        let d = GifDetails(title: "Wave", author: "Ana", tags: ["hi"])
        XCTAssertEqual(GifLoad.loaded(Data("MP4".utf8), d).details, d)
        XCTAssertEqual(GifLoad.loaded(Data("MP4".utf8), d).media, Data("MP4".utf8))
        for state: GifLoad in [.off, .tapToLoad, .loading, .failed, .gone, .cannotLoad] {
            XCTAssertNil(state.details, "\(state)")
        }
    }
}
