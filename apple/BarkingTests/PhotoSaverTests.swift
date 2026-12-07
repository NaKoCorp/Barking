import Photos
import XCTest
@testable import Barking

/// Saving to the library (spec partie C): add-only, denied without a call
/// to the library, a failure reported.
final class PhotoSaverTests: XCTestCase {
    private struct Boom: Error {}
    private let url = URL(fileURLWithPath: "/p/a")

    private final class Calls: @unchecked Sendable { var seen: [String] = [] }

    func testAuthorizedSavesWithTheMimeType() async {
        let calls = Calls()
        let outcome = await PhotoSaver.save(fileAt: url, mime: "image/gif", authorize: { .authorized },
                                            perform: { _, mime in calls.seen.append(mime) })
        XCTAssertEqual(outcome, .saved)
        XCTAssertEqual(calls.seen, ["image/gif"])
    }

    func testLimitedCountsAsAuthorized() async {
        let outcome = await PhotoSaver.save(fileAt: url, mime: "image/jpeg", authorize: { .limited },
                                            perform: { _, _ in })
        XCTAssertEqual(outcome, .saved)
    }

    func testDeniedAndRestrictedNeverSave() async {
        for status in [PHAuthorizationStatus.denied, .restricted, .notDetermined] {
            let calls = Calls()
            let outcome = await PhotoSaver.save(fileAt: url, mime: "image/jpeg", authorize: { status },
                                                perform: { _, mime in calls.seen.append(mime) })
            XCTAssertEqual(outcome, .denied, "\(status)")
            XCTAssertTrue(calls.seen.isEmpty, "\(status)")
        }
    }

    func testAThrowingSaveFails() async {
        let outcome = await PhotoSaver.save(fileAt: url, mime: "image/jpeg", authorize: { .authorized },
                                            perform: { _, _ in throw Boom() })
        XCTAssertEqual(outcome, .failed)
    }

    /// Photos checks the resource's extension: the stored file has none.
    func testLibraryCopyHasTheTypesExtension() {
        XCTAssertEqual(PhotoSaver.libraryName(mime: "image/jpeg"), "Photo.jpg")
        XCTAssertEqual(PhotoSaver.libraryName(mime: "image/gif"), "Photo.gif")
    }
}
