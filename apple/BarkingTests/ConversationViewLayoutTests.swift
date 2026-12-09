import SwiftUI
import XCTest
@testable import Barking

/// The conversation at accessibility text sizes (spec partie H, Dynamic
/// Type; plan Decision "AX3 banners", H-V2): from `.accessibility1` the
/// banners scroll with the thread, as its first rows, so they no longer
/// take half the screen above it; below, they stay pinned.
final class ConversationViewLayoutTests: XCTestCase {
    func testBannersScrollAtAccessibilitySizes() {
        XCTAssertFalse(ConversationView.bannersScroll(.large))
        XCTAssertFalse(ConversationView.bannersScroll(.xxxLarge))
        XCTAssertTrue(ConversationView.bannersScroll(.accessibility1))
        XCTAssertTrue(ConversationView.bannersScroll(.accessibility3))
        XCTAssertTrue(ConversationView.bannersScroll(.accessibility5))
    }
}
