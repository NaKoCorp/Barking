import XCTest
@testable import Barking
@testable import BarkingKit

final class MediaDetailsTests: XCTestCase {
    /// Blank fields count as absent: no author row, no empty tag.
    func testBlankFieldsAreAbsent() {
        let d = MediaDetails(title: "  Wave \n", author: "  ", tags: ["wave", " ", " hi "])
        XCTAssertEqual(d.title, "Wave")
        XCTAssertNil(d.author)
        XCTAssertEqual(d.tags, ["wave", "hi"])
        XCTAssertFalse(d.isEmpty)
        XCTAssertTrue(MediaDetails(title: " ", author: nil, tags: [""]).isEmpty)
    }

    /// A loaded GIF hands its details to the sheet; other states have none.
    func testLoadedStateCarriesDetails() {
        let d = MediaDetails(title: "Wave", author: "Ana", tags: ["hi"])
        let data = MediaDataInfo(bytes: Data("MP4".utf8), format: .mp4, author: "Ana", title: "Wave", tags: ["hi"])
        XCTAssertEqual(MediaLoad.loaded(data).details, d)
        XCTAssertEqual(MediaLoad.loaded(data).media, Data("MP4".utf8))
        for state: MediaLoad in [.off, .tapToLoad, .loading, .failed, .gone, .cannotLoad] {
            XCTAssertNil(state.details, "\(state)")
        }
    }
}
