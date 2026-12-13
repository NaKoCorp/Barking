import XCTest

/// Contact requests in the chats (`-BarkingUITestRequests`): “Alice” in the
/// list, “Bob” hidden and new behind the Invitations entry.
@MainActor
final class RequestsUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    private func launch() -> XCUIApplication {
        let app = XCUIApplication.seeded(extra: ["-BarkingUITestRequests"])
        app.launch()
        return app
    }

    /// The row reads as an invitation, never as a chat; a tap opens the
    /// request page and its safety code.
    func testRequestRowShowsTagAndOpens() throws {
        let app = launch()
        let row = app.buttons["chats.request.a11ce000"]
        XCTAssertTrue(row.waitForExistence(timeout: 10), "Alice's request row")
        XCTAssertTrue(row.label.contains("Alice"), row.label)
        XCTAssertTrue(row.label.contains("Invitation"), row.label)
        XCTAssertFalse(app.buttons["chats.request.b0b00000"].exists, "a hidden request stays out of the list")

        row.tap()
        XCTAssertTrue(app.staticTexts["Safety code"].waitForExistence(timeout: 5), "the request page")
        let code = app.descendants(matching: .any)["contact.safetyCode"]
        XCTAssertTrue(code.exists, "the safety code grid")
        XCTAssertTrue(code.label.contains("12345"), code.label)
        XCTAssertTrue(app.buttons["request.accept"].exists)
    }

    /// Accepting replaces the page with the new contact's conversation,
    /// which says it is not verified; back, the request is gone from the list.
    func testAcceptOpensConversation() throws {
        let app = launch()
        let row = app.buttons["chats.request.a11ce000"]
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        row.tap()
        let accept = app.buttons["request.accept"]
        XCTAssertTrue(accept.waitForExistence(timeout: 5))
        accept.tap()

        XCTAssertTrue(app.descendants(matching: .any)["conversation.unverified"].waitForExistence(timeout: 10),
                      "the conversation's not verified banner")
        XCTAssertFalse(app.buttons["request.accept"].exists, "the request page is gone")
        app.navigationBars.buttons.element(boundBy: 0).tap()
        XCTAssertTrue(app.buttons["chats.invitations"].waitForExistence(timeout: 5), "back on the chats")
        XCTAssertTrue(row.waitUntil({ !$0.exists }), "the request row left the list")
    }

    /// Refusing asks first; confirmed, it goes back to a list without the row.
    func testRefuseAsksConfirmation() throws {
        let app = launch()
        let row = app.buttons["chats.request.a11ce000"]
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        row.tap()
        let refuse = app.buttons["request.refuse"]
        XCTAssertTrue(refuse.waitForExistence(timeout: 5))
        refuse.tap()

        let confirm = app.buttons["request.refuse.confirm"].firstMatch
        XCTAssertTrue(confirm.waitForExistence(timeout: 5), "a confirmation, not an immediate refusal")
        // The dialog says whom it refuses and what follows (§11.2).
        XCTAssertTrue(app.staticTexts["Decline \u{201C}\u{2068}Alice\u{2069}\u{201D}\u{2019}s invitation?"].exists, "the confirmation's title")
        XCTAssertTrue(app.staticTexts["They aren’t told. If they invite you again, the invitation will come back here."]
            .exists, "the confirmation's message")
        confirm.tap()

        XCTAssertTrue(app.buttons["chats.invitations"].waitForExistence(timeout: 5), "back on the chats")
        XCTAssertTrue(row.waitUntil({ !$0.exists }), "the request row left the list")
        XCTAssertFalse(app.buttons["request.refuse"].exists)
    }

    /// The entry counts the hidden request and says one is new; the screen
    /// shows it under Hidden; coming back, it is new no more.
    func testInvitationsEntryCountsHidden() throws {
        let app = launch()
        let entry = app.buttons["chats.invitations"]
        XCTAssertTrue(entry.waitForExistence(timeout: 10))
        XCTAssertTrue(entry.label.contains("1"), entry.label)
        XCTAssertTrue((entry.value as? String ?? "").contains("new"), "\(String(describing: entry.value))")
        entry.tap()

        let bob = app.buttons["invitations.row.b0b00000"]
        XCTAssertTrue(bob.waitForExistence(timeout: 5))
        XCTAssertTrue(bob.label.contains("Bob"), bob.label)
        let hidden = app.staticTexts["Hidden"]
        XCTAssertTrue(hidden.exists, "the Hidden section")
        XCTAssertLessThan(hidden.frame.minY, bob.frame.minY, "Bob is under Hidden")
        XCTAssertTrue(app.buttons["invitations.row.a11ce000"].exists, "the visible request is listed too")

        app.navigationBars.buttons.element(boundBy: 0).tap()
        XCTAssertTrue(entry.waitForExistence(timeout: 5))
        XCTAssertTrue(entry.waitUntil({ !(($0.value as? String) ?? "").contains("new") }),
                      "the new dot is gone: \(String(describing: entry.value))")
    }

    /// Contacts leads to every invitation (§11.2): with no contact, the
    /// entry sits above "No contacts yet", counts the three requests and
    /// says one is new. Its screen opens their pages; accepting opens the
    /// conversation under Chats, and the accepted page is gone from Contacts.
    func testInvitationsEntryOpensFromContactsTab() throws {
        let app = XCUIApplication.seeded(card: nil, extra: ["-BarkingUITestRequests"])
        app.launch()
        XCTAssertTrue(app.tabBars.buttons["Contacts"].waitForExistence(timeout: 10))
        app.tabBars.buttons["Contacts"].tap()
        let entry = app.buttons["contacts.invitations"]
        XCTAssertTrue(entry.waitForExistence(timeout: 10), "the Invitations entry under Contacts")
        XCTAssertTrue(entry.label.contains("3"), "every request, hidden or not: \(entry.label)")
        XCTAssertTrue((entry.value as? String ?? "").contains("new"), "\(String(describing: entry.value))")
        let empty = app.staticTexts["No contacts yet"]
        XCTAssertTrue(empty.waitForExistence(timeout: 5), "the empty state stays")
        XCTAssertLessThan(entry.frame.minY, empty.frame.minY, "the entry is above the empty state")

        entry.tap()
        XCTAssertTrue(app.buttons["invitations.row.b0b00000"].waitForExistence(timeout: 5), "the hidden one too")
        let alice = app.buttons["invitations.row.a11ce000"]
        XCTAssertTrue(alice.exists)
        alice.tap()
        let accept = app.buttons["request.accept"]
        XCTAssertTrue(accept.waitForExistence(timeout: 5), "the request page")
        accept.tap()
        XCTAssertTrue(app.descendants(matching: .any)["conversation.unverified"].waitForExistence(timeout: 10),
                      "the new contact's conversation")

        // The conversation hides the tab bar: back to the chats first.
        app.navigationBars.buttons.element(boundBy: 0).tap()
        XCTAssertTrue(app.tabBars.buttons["Contacts"].waitForExistence(timeout: 5))
        app.tabBars.buttons["Contacts"].tap()
        XCTAssertTrue(app.buttons["invitations.row.b0b00000"].waitForExistence(timeout: 5),
                      "back on the Invitations screen")
        XCTAssertFalse(app.buttons["request.accept"].exists, "the accepted request's page is gone")
        XCTAssertFalse(app.buttons["invitations.row.a11ce000"].exists, "and so is its row")
    }

    /// A 64-character declared name: the row still reads as an invitation
    /// (the tour's shots show the name cut and the tag whole).
    func testLongNameRowReadsAsInvitation() throws {
        let app = launch()
        let row = app.buttons["chats.request.c0ffee00"]
        XCTAssertTrue(row.waitForExistence(timeout: 10), "the long-name request row")
        XCTAssertTrue(row.label.contains("Maximilienne"), row.label)
        XCTAssertTrue(row.label.contains("Invitation"), row.label)
    }

    /// Blocked from its invitation, the requester is no contact, yet
    /// Settings › Blocked contacts lists it (its fingerprint's start for a
    /// name) and unblocks it: no dead end.
    func testBlockedRequesterUnblockedFromSettings() throws {
        let app = launch()
        let row = app.buttons["chats.request.a11ce000"]
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        row.tap()
        let block = app.buttons["request.block"]
        XCTAssertTrue(block.waitForExistence(timeout: 5))
        for _ in 0..<8 where !block.isHittable { app.swipeUp() }
        block.tap()
        let confirm = app.buttons["request.block.confirm"].firstMatch
        XCTAssertTrue(confirm.waitForExistence(timeout: 5))
        confirm.tap()
        // Blocked, the renewal of my card is offered (anti-abuse §7.2).
        let later = app.alerts.buttons["renewCard.offer.later"].firstMatch
        XCTAssertTrue(later.waitForExistence(timeout: 5), "no renewal offered after the block")
        later.tap()
        XCTAssertTrue(row.waitUntil({ !$0.exists }), "the request row left the list")

        XCTAssertTrue(app.tabBars.buttons["Settings"].waitForExistence(timeout: 10))
        app.tabBars.buttons["Settings"].tap()
        let blocked = app.buttons["settings.blocked"]
        XCTAssertTrue(blocked.waitForExistence(timeout: 5))
        for _ in 0..<6 where !blocked.isHittable { app.swipeUp() }
        blocked.tap()
        let unblock = app.buttons["blocked.unblock"]
        XCTAssertTrue(unblock.waitForExistence(timeout: 10), "the blocked requester's row")
        XCTAssertTrue(unblock.label.contains("a11ce000"), unblock.label)
        unblock.tap()
        XCTAssertTrue(app.staticTexts["No blocked contacts"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["blocked.unblock"].exists)
    }

    /// App Review 1.2: a requester can be reported, and blocked with it.
    /// The simulator has no mail app: the address and the code are shown,
    /// then the block asked for is done.
    func testReportAndBlock() throws {
        let app = launch()
        let row = app.buttons["chats.request.a11ce000"]
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        row.tap()
        let report = app.buttons["request.report"]
        XCTAssertTrue(report.waitForExistence(timeout: 5))
        for _ in 0..<8 where !report.isHittable { app.swipeUp() }
        report.tap()
        XCTAssertTrue(app.buttons["request.report.confirm"].firstMatch.waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["Report \u{201C}\u{2068}Alice\u{2069}\u{201D}?"].exists, "the confirmation's title")
        app.buttons["request.report.block"].firstMatch.tap()
        let fallback = app.alerts.staticTexts.matching(NSPredicate(
            format: "label BEGINSWITH %@ AND label CONTAINS %@",
            "Write to support@nakocorp.com and give this contact’s code: ", "a11c e000")).firstMatch
        XCTAssertTrue(fallback.waitForExistence(timeout: 5))
        app.alerts.buttons["OK"].tap()
        let later = app.alerts.buttons["renewCard.offer.later"].firstMatch
        XCTAssertTrue(later.waitForExistence(timeout: 5), "no renewal offered after the block")
        later.tap()
        XCTAssertTrue(app.buttons["chats.invitations"].waitForExistence(timeout: 5), "back on the chats")
        XCTAssertTrue(row.waitUntil({ !$0.exists }), "the blocked requester's row left the list")
    }

    /// A contact who changed device: its conversation says so in a quiet
    /// line, built in the app's language (§7.7).
    func testChangedDeviceLine() throws {
        let app = XCUIApplication.seeded(extra: ["-BarkingUITestDeviceChanged"])
        app.launch()
        // Sam has no message yet: no conversation under Chats, so the
        // conversation opens from his page under Contacts.
        XCTAssertTrue(app.tabBars.buttons["Contacts"].waitForExistence(timeout: 10))
        app.tabBars.buttons["Contacts"].tap()
        let sam = app.staticTexts["Sam"].firstMatch
        XCTAssertTrue(sam.waitForExistence(timeout: 10))
        sam.tap()
        let message = app.buttons["contact.message"]
        XCTAssertTrue(message.waitForExistence(timeout: 5))
        message.tap()
        let line = app.staticTexts["conversation.deviceChanged"]
        XCTAssertTrue(line.waitForExistence(timeout: 10), "the changed-device line")
        XCTAssertTrue(line.label.hasPrefix("Sam changed device · "), line.label)
    }

    /// The report sheet from a request (anti-abuse spec §5.1): no message
    /// step, the recap names the requester's card, "Block this contact too"
    /// blocks it once the report is handed over.
    func testReportSheetFromARequest() throws {
        let app = XCUIApplication.seeded(extra: ["-BarkingUITestRequests", "-BarkingUITestModerationKey"])
        app.launch()
        let row = app.buttons["chats.request.a11ce000"]
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        row.tap()
        let report = app.buttons["request.report"]
        XCTAssertTrue(report.waitForExistence(timeout: 5))
        for _ in 0..<8 where !report.isHittable { app.swipeUp() }
        report.tap()
        XCTAssertTrue(app.staticTexts["Step 1 of 2"].waitForExistence(timeout: 5))
        app.buttons["report.category.3"].tap()
        app.buttons["report.continue"].tap()
        XCTAssertTrue(app.staticTexts["What leaves"].waitForExistence(timeout: 5))
        let card = app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@",
            "Their card, with the name they declare, and the proof of their invitation")).firstMatch
        XCTAssertTrue(card.exists)
        let consent = app.switches["report.consent"]
        for _ in 0..<8 where !consent.isHittable { app.swipeUp() }
        consent.switches.firstMatch.tap()
        app.switches["report.block"].switches.firstMatch.tap()
        app.buttons["report.continue"].tap()
        XCTAssertTrue(app.buttons["report.share"].waitForExistence(timeout: 5))
        app.buttons["report.fallback.done"].tap()
        let later = app.alerts.buttons["renewCard.offer.later"].firstMatch
        XCTAssertTrue(later.waitForExistence(timeout: 5), "blocked: the renewal is offered")
        later.tap()
        XCTAssertTrue(row.waitUntil({ !$0.exists }), "the blocked requester's row left the list")
    }
}
