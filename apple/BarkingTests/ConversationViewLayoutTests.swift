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

    /// Fix round 1 (controller ruling, review Important 1 / Minor 1): only
    /// the persistent, non-urgent banners scroll with the thread. A failure
    /// notice and "key changed" stay pinned above it at every size, where
    /// the user is.
    func testOnlyPersistentBannersScroll() {
        typealias Kind = ConversationView.BannerKind
        for size in [DynamicTypeSize.accessibility1, .accessibility3, .accessibility5] {
            XCTAssertTrue(ConversationView.scrollsWithThread(.unverified, at: size))
            XCTAssertTrue(ConversationView.scrollsWithThread(.pendingInvite, at: size))
            XCTAssertTrue(ConversationView.scrollsWithThread(.noInvitation, at: size))
            XCTAssertFalse(ConversationView.scrollsWithThread(.keyChanged, at: size))
            XCTAssertFalse(ConversationView.scrollsWithThread(.notice, at: size))
        }
        for kind in Kind.allCases {
            XCTAssertFalse(ConversationView.scrollsWithThread(kind, at: .xxxLarge), "\(kind) pinned below AX")
        }
    }
}
