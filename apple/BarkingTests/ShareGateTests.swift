import XCTest
@testable import BarkingKit

/// What the share sheet shows first (spec partie G, ruling "Verrouiller
/// Barking"): the locked view while the app lock holds, "Open Barking to get
/// started" without a device or during a wipe, else the sheet. Nothing past
/// the lock is read while it holds.
final class ShareGateTests: XCTestCase {
    func testLockedDefaultsGiveLocked() {
        var readPastLock = false
        let state = ShareGate.state(isLocked: { true },
                                    allowsContent: { readPastLock = true; return true },
                                    hasKey: { readPastLock = true; return true })
        XCTAssertEqual(state, .locked)
        XCTAssertFalse(readPastLock, "nothing is read before the owner check")
    }

    func testUnlockedByTheOwnerCheckGoesPastTheLock() {
        let state = ShareGate.state(unlocked: true, isLocked: { true }, allowsContent: { true }, hasKey: { true })
        XCTAssertEqual(state, .open)
    }

    func testWipePendingGivesNotReady() {
        XCTAssertEqual(ShareGate.state(isLocked: { false }, allowsContent: { false }, hasKey: { true }), .notReady)
        XCTAssertEqual(ShareGate.state(unlocked: true, isLocked: { true }, allowsContent: { false }, hasKey: { true }),
                       .notReady)
    }

    func testNoKeyGivesNotReady() {
        XCTAssertEqual(ShareGate.state(isLocked: { false }, allowsContent: { true }, hasKey: { false }), .notReady)
    }

    func testUnreadableKeyGivesNotReady() {
        XCTAssertEqual(ShareGate.state(isLocked: { false }, allowsContent: { true },
                                       hasKey: { throw KeyStore.Locked() }), .notReady)
    }

    func testOtherwiseOpen() {
        XCTAssertEqual(ShareGate.state(isLocked: { false }, allowsContent: { true }, hasKey: { true }), .open)
    }

    /// The live lock reader is the extension's (group defaults).
    func testLiveLockIsTheExtensionsReader() {
        XCTAssertEqual(ShareGate.liveIsLocked(), AppLock.isLockedForExtension)
    }
}
