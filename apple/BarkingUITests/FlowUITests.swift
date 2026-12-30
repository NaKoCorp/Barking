import XCTest

@MainActor
final class OnboardingUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    func testCreateIdentityAndConfirmPhrase() throws {
        let app = XCUIApplication.fresh()
        app.launch()
        try onboard(app)
        XCTAssertFalse(app.staticTexts["Recovery phrase not confirmed"].exists)
    }

    /// The stamp search starts with the identity: "Preparing your
    /// identity…" sits under the title of the phrase screens (anti-abuse
    /// spec §7.3), at the default size and at AX5.
    func testPhraseScreensShowIdentityPreparation() throws {
        for look in [[], ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"]] {
            let app = XCUIApplication.fresh(extra: ["-BarkingUITestStampPending"] + look)
            app.launch()
            app.buttons["Create my identity"].firstMatch.tap()
            let name = app.textFields["create.name"]
            XCTAssertTrue(name.waitForExistence(timeout: 5))
            name.tap()
            name.typeText("Alice")
            app.buttons["Create my identity"].firstMatch.tap()
            let preparing = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@",
                                                                 "Preparing your identity…")).firstMatch
            XCTAssertTrue(preparing.waitForExistence(timeout: 10), "no progress on the phrase screen with \(look)")
            XCTAssertTrue(preparing.label.contains("30"), preparing.label)
            app.terminate()
        }
    }

    /// A field's footer is its VoiceOver hint, not a second element read
    /// again after the field (UI review B3 carry).
    func testFieldFooterIsReadOnce() throws {
        let app = XCUIApplication.fresh()
        app.launch()
        app.buttons["Create my identity"].firstMatch.tap()
        XCTAssertTrue(app.textFields["create.name"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.staticTexts["Your name travels in your contact card. No phone number, no email."].exists)
        XCTAssertFalse(app.staticTexts["Shown on your other devices, and to your contacts in your card."].exists)
    }

    /// The sky never covers Welcome's header, text or buttons, while it plays
    /// at the default size; at an accessibility size there is none.
    func testWelcomeDotsStayOffTheText() throws {
        // The dots move: animations stay on.
        let app = XCUIApplication.fresh(extra: ["-BarkingUITestKeepAnimations"])
        app.launch()
        XCTAssertTrue(assertNoDotOverWelcomeText(app), "no sky")
        app.terminate()
        let large = XCUIApplication.fresh(extra: ["-BarkingUITestKeepAnimations",
                                                  "-UIPreferredContentSizeCategoryName",
                                                  "UICTContentSizeCategoryAccessibilityXL"])
        large.launch()
        XCTAssertFalse(assertNoDotOverWelcomeText(large), "a sky at an accessibility size")
    }

    /// At the default size Welcome holds on one screen, on every iPhone and
    /// in both languages: the sky, the two buttons, and nothing to scroll.
    func testWelcomeHoldsOnOneScreen() throws {
        for (language, title) in [("en", "How a message travels"), ("fr", "Comment voyage un message")] {
            let app = XCUIApplication.fresh(language: language)
            app.launch()
            XCTAssertTrue(app.images[title].waitForExistence(timeout: 5), "no sky in \(language)")
            XCTAssertTrue(assertNoDotOverWelcomeText(app))
            for id in ["welcome.create", "welcome.existing"] {
                XCTAssertTrue(app.buttons[id].isHittable, "\(id) in \(language)")
            }
            XCTAssertEqual(app.scrollViews.count, 0, "Welcome scrolls in \(language)")
            app.terminate()
        }
    }

    /// "I already have an identity" asks which way back; each choice opens
    /// its screen, and Back returns to the choice.
    func testExistingIdentityAsksWhichWayBack() throws {
        let app = XCUIApplication.fresh()
        app.launch()
        app.buttons["I already have an identity"].tap()
        let device = app.buttons["existing.device"]
        let words = app.buttons["existing.words"]
        XCTAssertTrue(device.waitForExistence(timeout: 5))
        for part in ["I still have my other device", "Your identity and your contacts", "Your history, if you choose it"] {
            XCTAssertTrue(device.label.contains(part), device.label)
        }
        for part in ["I only have my 24 words", "Your contacts, if you had turned on their backup", "Your history does not come back"] {
            XCTAssertTrue(words.label.contains(part), words.label)
        }
        for (choice, field) in [(device, "link.deviceName"), (words, "recover.word.1")] {
            for _ in 0..<4 where !choice.isHittable { app.swipeUp() }
            choice.tap()
            XCTAssertTrue(app.textFields[field].waitForExistence(timeout: 5), field)
            app.navigationBars.buttons.firstMatch.tap()
            XCTAssertTrue(choice.waitForExistence(timeout: 5), "Back does not return to the choice")
        }
        app.navigationBars.buttons.firstMatch.tap()
        XCTAssertTrue(app.buttons["welcome.create"].waitForExistence(timeout: 5))
    }

    /// App Review 1.2: Welcome says that going on accepts the terms and that
    /// abuse is not tolerated, above the buttons, in the app's
    /// language and still at the largest text size (where Welcome scrolls).
    func testWelcomeSaysTheTermsBeforeTheButtons() throws {
        let ax5 = ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"]
        let cases: [(language: String, extra: [String], create: String, words: [String])] = [
            ("en", [], "Create my identity", ["Terms of use", "Privacy policy", "Abusive or illegal content is not tolerated."]),
            ("fr", [], "Créer mon identité", ["Conditions d’utilisation", "Politique de confidentialité",
                                              "Les contenus abusifs ou illégaux ne sont pas tolérés."]),
            ("fr", ax5, "Créer mon identité", ["Conditions d’utilisation", "Politique de confidentialité"]),
        ]
        for c in cases {
            let app = XCUIApplication.fresh(language: c.language, extra: c.extra)
            app.launch()
            let create = app.buttons[c.create].firstMatch
            XCTAssertTrue(create.waitForExistence(timeout: 5), c.create)
            let terms = app.descendants(matching: .any)["welcome.terms"].firstMatch
            XCTAssertTrue(terms.exists, "no terms line (\(c.language))")
            for word in c.words { XCTAssertTrue(terms.label.contains(word), "\(word) not in: \(terms.label)") }
            XCTAssertLessThanOrEqual(terms.frame.maxY, create.frame.minY, "the terms come before the first button")
            let window = app.windows.firstMatch.frame
            XCTAssertGreaterThanOrEqual(terms.frame.minX, window.minX)
            XCTAssertLessThanOrEqual(terms.frame.maxX, window.maxX, "the terms line is cut: \(terms.frame)")
            app.terminate()
        }
    }

    /// Review B4 #1: VoiceOver hears the word typed in a Recover tile.
    func testRecoverTileSaysItsWord() throws {
        let app = XCUIApplication.fresh()
        app.launch()
        chooseExisting("existing.words", in: app)
        let tile = app.textFields["recover.word.1"]
        XCTAssertTrue(tile.waitForExistence(timeout: 5))
        tile.tap()
        tile.typeText("abandon")
        XCTAssertTrue((tile.value as? String ?? "").contains("abandon"), "value: \(tile.value ?? "nil")")
        let second = app.textFields["recover.word.2"]
        second.tap()
        second.typeText("zzzz")
        let value = second.value as? String ?? ""
        XCTAssertTrue(value.contains("zzzz") && value.contains("Not in the word list"), "value: \(value)")
    }

    /// A whole recovery: the words of an identity just made, typed on a fresh
    /// install, then what became of the contacts, before the app opens.
    func testRecoveryEndsOnItsResult() throws {
        let app = XCUIApplication.fresh()
        app.launch()
        createIdentity(app)
        XCTAssertTrue(app.staticTexts["Your recovery phrase"].waitForExistence(timeout: 10))
        let words = (1...24).map { app.staticTexts.matching(identifier: "phrase.word.\($0)").firstMatch.label }
        app.terminate()

        let again = XCUIApplication.fresh()
        again.launch()
        chooseExisting("existing.words", in: again)
        XCTAssertTrue(again.textFields["recover.word.1"].waitForExistence(timeout: 5))
        again.textFields["recover.word.1"].tap()
        for (i, word) in words.enumerated() {
            // Return goes to the next field.
            let field = again.textFields["recover.word.\(i + 1)"]
            XCTAssertTrue(field.waitUntil({ $0.hasKeyboardFocus }), "word \(i + 1)")
            field.typeText(word + "\n")
            if i == 8 {
                XCTAssertTrue(again.buttons["Recover (9/24)"].waitForExistence(timeout: 5))
            }
        }
        let recover = again.buttons["Recover (24/24)"]
        XCTAssertTrue(recover.waitForExistence(timeout: 5))
        recover.tap()
        passLockStep(again)
        // No node answers a UI test: the backup cannot be read.
        XCTAssertTrue(again.staticTexts["restore.message"].waitForExistence(timeout: 20), "no result")
        let without = again.buttons["Continue without"]
        XCTAssertTrue(without.waitForExistence(timeout: 60))
        XCTAssertTrue(again.staticTexts["restore.message"].label.contains("nothing is lost"))
        XCTAssertFalse(again.tabBars.firstMatch.exists, "the app opened before a button")
        without.tap()
        XCTAssertTrue(again.tabBars.buttons["Settings"].waitForExistence(timeout: 10))
    }

    /// The phrase screen shows its checkbox and Continue at once, on every
    /// iPhone: the words above them scroll, they do not. No picture there.
    func testThePhraseBarIsAlwaysInSight() throws {
        for language in ["en", "fr"] {
            let app = XCUIApplication.fresh(language: language)
            app.launch()
            createIdentity(app)
            let wrote = app.descendants(matching: .any)["phrase.wroteItDown"]
            XCTAssertTrue(wrote.waitForExistence(timeout: 10))
            let next = app.buttons["phrase.continue"]
            XCTAssertTrue(wrote.isHittable, "the checkbox in \(language)")
            XCTAssertTrue(next.isHittable, "Continue in \(language)")
            XCTAssertFalse(next.isEnabled, "Continue waits for the checkbox")
            XCTAssertEqual(app.images.matching(NSPredicate(format: "label CONTAINS '24'")).count, 0, "a scene before the words")
            wrote.tap()
            XCTAssertTrue(next.waitUntil({ $0.isEnabled }))
            app.terminate()
        }
    }

    /// With the keyboard up, each field stays in sight, and the card below
    /// follows what is typed.
    func testTheCardFollowsTheFields() throws {
        let app = XCUIApplication.fresh()
        app.launch()
        app.buttons["welcome.create"].tap()
        let name = app.textFields["create.name"]
        XCTAssertTrue(name.waitForExistence(timeout: 5))
        let card = app.descendants(matching: .any)["create.card"].firstMatch
        let create = app.buttons["create.create"]
        XCTAssertFalse(card.label.contains("Alice"))
        for (field, text) in [(name, "Alice"), (app.textFields["create.deviceName"], " de poche")] {
            field.scroll(above: create, in: app)
            field.tap()
            field.typeText(text)
            XCTAssertTrue(field.hasKeyboardFocus)
            XCTAssertTrue(field.isHittable, "\(field) is covered")
            XCTAssertTrue(card.label.contains(text.trimmingCharacters(in: .whitespaces)), card.label)
        }
    }

    /// The last page says what is true, with the check done or put off; the
    /// app opens only from its buttons, or at the next launch.
    func testTheReadyPageEndsCreation() throws {
        for (confirm, phrase) in [(true, "Phrase written down and checked"), (false, "Phrase not checked yet")] {
            let app = XCUIApplication.fresh()
            app.launch()
            try createToReady(app, confirm: confirm)
            for fact in ["Created on this iPhone", phrase, "Protected like the phone’s data"] {
                XCTAssertTrue(app.staticTexts[fact].exists, fact)
            }
            XCTAssertFalse(app.tabBars.firstMatch.exists)
            app.terminate()
            let again = XCUIApplication.isolated()
            again.launchArguments = ["-AppleLanguages", "(en)", "-BarkingUITestNoAnimations"]
            again.launch()
            XCTAssertTrue(again.buttons["New message"].waitForExistence(timeout: 10), "the next launch opens the app")
            again.terminate()
        }
    }

    func testAddAContactFromTheReadyPage() throws {
        let app = XCUIApplication.fresh()
        app.launch()
        try createToReady(app, confirm: false)
        app.buttons["ready.add"].tap()
        XCTAssertTrue(app.navigationBars["Add a contact"].waitForExistence(timeout: 10))
    }

    func testLaterKeepsTheBanner() throws {
        let app = XCUIApplication.fresh()
        app.launch()
        try onboard(app, confirm: false)
        XCTAssertTrue(app.staticTexts["Recovery phrase not confirmed"].exists)
    }

    /// Closing asks first; Cancel keeps it, Hide removes it.
    func testClosingThePhraseBannerWarnsFirst() throws {
        let app = XCUIApplication.fresh()
        app.launch()
        try onboard(app, confirm: false)
        let banner = app.staticTexts["Recovery phrase not confirmed"]
        XCTAssertTrue(banner.exists)
        app.buttons["phraseBanner.close"].tap()
        XCTAssertTrue(app.alerts.firstMatch.waitForExistence(timeout: 5))
        app.alerts.buttons["Cancel"].firstMatch.tap()
        XCTAssertTrue(banner.exists)
        app.buttons["phraseBanner.close"].tap()
        app.alerts.buttons["phraseBanner.hide"].firstMatch.tap()
        XCTAssertTrue(banner.waitForNonExistence(timeout: 5))
    }
}

@MainActor
final class ChatUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    func testAddContactByLinkAndSend() throws {
        // This test is the add: the app starts on the chats with no contact.
        let app = XCUIApplication.seeded(card: nil, extra: ["-BarkingUITestOpenCard", samCard])
        app.launch()
        XCTAssertTrue(app.staticTexts[samDeclared].waitForExistence(timeout: 10))
        app.buttons["Add"].tap()
        // The safety code comes next; Later opens the conversation, which
        // warns that Sam is not verified.
        let later = app.buttons["addContact.later"]
        XCTAssertTrue(later.waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["The numbers match"].exists)
        later.tap()
        let field = app.textFields["Message"]
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        XCTAssertTrue(app.descendants(matching: .any)["conversation.unverified"].waitForExistence(timeout: 5))
        field.tap()
        field.typeText("hello Sam")
        app.buttons["Send"].tap()
        let bubble = app.staticTexts["hello Sam"]
        XCTAssertTrue(bubble.waitForExistence(timeout: 5))
        // The state is the bubble's VoiceOver value (spec Lot M §8): no
        // network in UI tests, so it waits here.
        let value = bubble.value as? String ?? ""
        XCTAssertTrue(value.hasPrefix("Pending since") || value.hasPrefix("On the network since"), "value: \(value)")
    }

    /// The add's confirmation sends an invitation unless turned off (design
    /// decision 5): the switch is on at every add.
    func testAddContactInvitationToggleOnByDefault() throws {
        let app = XCUIApplication.seeded(card: nil, extra: ["-BarkingUITestOpenCard", samCard])
        app.launch()
        XCTAssertTrue(app.staticTexts[samDeclared].waitForExistence(timeout: 10))
        let toggle = app.switches["add.invite"]
        XCTAssertTrue(toggle.waitForExistence(timeout: 5))
        XCTAssertEqual(toggle.value as? String, "1")
    }

    /// Right after an add that sent the invitation, the contact page says so
    /// and the resend waits a day, in words (design decision 6).
    func testContactPageShowsTheSentInvitation() throws {
        let app = XCUIApplication.seeded(card: nil, extra: ["-BarkingUITestOpenCard", samCard])
        app.launch()
        XCTAssertTrue(app.staticTexts[samDeclared].waitForExistence(timeout: 10))
        app.buttons["Add"].tap()
        let state = app.staticTexts["contact.invite.state"]
        XCTAssertTrue(state.waitForExistence(timeout: 5))
        XCTAssertTrue(state.label.hasPrefix("Invitation sent · "), "state: \(state.label)")
        let resend = app.buttons["contact.invite.resend"]
        for _ in 0..<6 where !resend.isHittable { app.swipeUp() }
        XCTAssertFalse(resend.isEnabled)
        XCTAssertEqual(resend.label, "Resend the invitation")
        XCTAssertEqual(resend.value as? String, "Possible in 24 h")
        let shot = XCTAttachment(screenshot: app.screenshot())
        shot.name = "contact-invite"
        shot.lifetime = .keepAlways
        add(shot)
    }

    /// A bubble shows when it sits above the composer, inside the screen.
    private func shows(_ bubble: XCUIElement, above field: XCUIElement) -> Bool {
        bubble.exists && bubble.frame.minY >= 0 && bubble.frame.maxY <= field.frame.minY + 1
    }

    /// At the bottom of a long conversation: the keyboard keeps the last
    /// message in view, and a send shows the new one without moving what was
    /// already in view away.
    func testSendAtTheBottomKeepsTheHistoryInPlace() throws {
        let app = XCUIApplication.seeded("history")
        app.launch()
        let field = openSamChat(app)
        let last = app.staticTexts["History message 40"]
        XCTAssertTrue(last.waitForExistence(timeout: 5))
        XCTAssertTrue(shows(last, above: field), "the conversation opens on its last message")
        field.tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        XCTAssertTrue(last.waitUntil({ _ in self.shows(last, above: field) }), "the keyboard hides the last message")
        field.typeText("one more")
        app.buttons["Send"].tap()
        let sent = app.staticTexts["one more"]
        XCTAssertTrue(sent.waitUntil({ _ in self.shows(sent, above: field) }), "the sent message is not in view")
        // Settled: the core's row has replaced the shown one.
        XCTAssertTrue(sent.waitUntil({ ($0.value as? String ?? "").hasPrefix("Pending since") }))
        XCTAssertTrue(shows(sent, above: field), "the sent message left the view")
        XCTAssertTrue(shows(last, above: field), "the history moved")
    }

    /// Scrolled up in the history, a send brings the new message into view.
    func testSendFromHigherUpShowsTheNewMessage() throws {
        let app = XCUIApplication.seeded("history")
        app.launch()
        let field = openSamChat(app)
        XCTAssertTrue(app.staticTexts["History message 40"].waitForExistence(timeout: 5))
        // Swiped on the messages, just above the field: the screen's centre
        // can fall on the banners above the list (unverified, invitation).
        // In the leading margin, left of the sent bubbles: XCUITest's press
        // then drag, started on a bubble, goes to its context menu (a finger's
        // pan from a bubble scrolls; checked in the simulator).
        let window = app.windows.firstMatch
        let field0 = field.frame.minY / window.frame.height
        for _ in 0..<4 {
            window.coordinate(withNormalizedOffset: CGVector(dx: 0.12, dy: field0 - 0.25))
                .press(forDuration: 0.05, thenDragTo: window.coordinate(withNormalizedOffset: CGVector(dx: 0.12, dy: field0 - 0.02)),
                       withVelocity: .fast, thenHoldForDuration: 0)
        }
        XCTAssertFalse(shows(app.staticTexts["History message 40"], above: field), "still at the bottom")
        field.tap()
        field.typeText("from above")
        app.buttons["Send"].tap()
        let sent = app.staticTexts["from above"]
        XCTAssertTrue(sent.waitUntil({ _ in self.shows(sent, above: field) }), "the sent message is not in view")
    }

    /// Right after the add, a match in the sheet marks Sam verified, closes
    /// the sheet and opens the conversation without the unverified warning.
    func testMatchRightAfterAddingVerifies() throws {
        let app = XCUIApplication.seeded(card: nil, extra: ["-BarkingUITestOpenCard", samCard])
        app.launch()
        XCTAssertTrue(app.staticTexts[samDeclared].waitForExistence(timeout: 10))
        app.buttons["Add"].tap()
        let match = app.buttons["The numbers match"]
        XCTAssertTrue(match.waitForExistence(timeout: 5))
        app.bring(match, above: app.frame.maxY - 40)
        match.tap()
        XCTAssertTrue(app.textFields["Message"].waitForExistence(timeout: 8))
        XCTAssertFalse(app.descendants(matching: .any)["conversation.unverified"].exists)
    }

    /// The mark waits for the core's lock while a sync holds it. The tap is
    /// answered at once (spinner, "They don't match" off), past a second the
    /// screen says why, more taps change nothing, and the mark lands once
    /// the sync ends. The launch sync lasts 20 s here: the six-second default
    /// ended before the second tap on a slow runner, and the mark had landed.
    func testMatchDuringASyncSaysItWaits() throws {
        let app = XCUIApplication.seeded(card: nil, extra: ["-BarkingUITestOpenCard", samCard,
                                                            "-BarkingUITestSlowSync", "20"])
        app.launch()
        XCTAssertTrue(app.staticTexts[samDeclared].waitForExistence(timeout: 10))
        app.buttons["Add"].tap()
        let match = app.buttons["contact.match"]
        XCTAssertTrue(match.waitForExistence(timeout: 5))
        app.bring(match, above: app.frame.maxY - 40)
        match.tap()
        XCTAssertEqual(match.value as? String, "In progress")
        XCTAssertFalse(app.buttons["They don't match"].isEnabled)
        let waiting = app.staticTexts["contact.verify.waiting"]
        XCTAssertTrue(waiting.waitForExistence(timeout: 4))
        let shot = XCTAttachment(screenshot: app.screenshot())
        shot.name = "verify-waiting"
        shot.lifetime = .keepAlways
        add(shot)
        match.tap()
        XCTAssertEqual(match.value as? String, "In progress", "a repeat tap changes nothing")
        XCTAssertTrue(app.textFields["Message"].waitForExistence(timeout: 30))
        XCTAssertFalse(app.descendants(matching: .any)["conversation.unverified"].exists)
    }

    /// Spec Lot M §6.4: a tap on a sent bubble opens its sheet; its delete
    /// asks first (§7.4), then the sheet closes and the bubble leaves. (The
    /// dialog's "Keep" is not exposed: iOS 26 hides the cancel action of an
    /// iPhone confirmation dialog.)
    func testBubbleOpensTheMessageSheet() throws {
        let app = XCUIApplication.seeded()
        app.launch()
        let field = openSamChat(app)
        field.tap()
        field.typeText("sheet test")
        app.buttons["Send"].tap()
        let bubble = app.staticTexts["sheet test"]
        XCTAssertTrue(bubble.waitForExistence(timeout: 5))
        bubble.tap()
        let sealed = app.descendants(matching: .any).matching(
            NSPredicate(format: "label BEGINSWITH %@", "Sealed and saved on this iPhone")).firstMatch
        XCTAssertTrue(sealed.waitForExistence(timeout: 5), "the sheet shows the timeline")
        let delete = app.buttons["sheet.delete"]
        XCTAssertTrue(delete.waitForExistence(timeout: 3))
        delete.tap()
        // No network in UI tests: still on this iPhone, so the pending case (§7.4).
        let text = app.staticTexts["It hasn’t left this iPhone. Sam won’t receive it."]
        XCTAssertTrue(text.waitForExistence(timeout: 3), "the deletion asks first, with the pending text")
        let confirm = app.buttons["Delete and cancel"]
        XCTAssertTrue(confirm.exists)
        confirm.tap()
        XCTAssertTrue(delete.waitUntil({ !$0.exists }), "the sheet closes")
        XCTAssertTrue(bubble.waitUntil({ !$0.exists }), "the bubble leaves")
    }

    /// A tap on a received bubble opens its sheet, with the message's way
    /// ("Delivery" section) in place of a state (spec Lot M §6.4). The
    /// received message and its route are faked: no second device in UI tests.
    func testReceivedBubbleSheetShowsThePath() throws {
        let app = XCUIApplication.seeded(extra: ["-BarkingUITestFakeReceived", "-BarkingUITestFakeRoute"])
        app.launch()
        _ = openSamChat(app)
        let bubble = app.staticTexts["hi from Sam"]
        XCTAssertTrue(bubble.waitForExistence(timeout: 5))
        bubble.tap()
        XCTAssertTrue(app.staticTexts["Delivery"].waitForExistence(timeout: 5), "the path section")
        let relay = app.descendants(matching: .any).matching(
            NSPredicate(format: "label CONTAINS %@", "K7QX2M4A")).firstMatch
        XCTAssertTrue(relay.waitForExistence(timeout: 5), "the stop of the relay it came through")
        XCTAssertTrue(app.buttons["sheet.delete"].exists)
    }

    /// An ephemeral of 60 s which, once the app reports it seen, counts as
    /// seen 55 s ago: the seen report, the reload and the timer erase it
    /// while the conversation is open, without a sync (spec deletion/
    /// ephemeral §5.3, §5.5). Faked: no second device in UI tests.
    func testEphemeralDisappears() throws {
        let app = XCUIApplication.seeded(extra: ["-BarkingUITestEphemeral"])
        app.launch()
        // Not `openSamChat`: its wait for the field can outlast the bubble.
        openSamConversation(app)
        let bubble = app.staticTexts["This one disappears"]
        XCTAssertTrue(bubble.waitForExistence(timeout: 5), "the ephemeral shows first")
        XCTAssertTrue(bubble.waitUntil({ !$0.exists }, timeout: 15), "gone within 15 s")
    }

}

@MainActor
final class SettingsUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    /// The phone's language, with no in-app picker.
    func testFollowsThePhoneLanguage() throws {
        let app = XCUIApplication.fresh(language: "fr")
        app.launch()
        XCTAssertTrue(app.buttons["Créer mon identité"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["Français"].exists)
        XCTAssertFalse(app.buttons["English"].exists)
    }

    /// App Review 5.1.1 and 1.2: Settings links the privacy policy and the
    /// terms of use, and gives the support address. The simulator has no
    /// mail app: the address is then shown, to be copied.
    func testLegalRowsAndSupport() throws {
        let app = XCUIApplication.seeded()
        app.launch()
        XCTAssertTrue(app.tabBars.buttons["Settings"].waitForExistence(timeout: 10))
        app.tabBars.buttons["Settings"].tap()
        let support = app.buttons["settings.support"]
        XCTAssertTrue(support.waitForExistence(timeout: 5))
        for _ in 0..<6 where !support.isHittable { app.swipeUp() }
        XCTAssertTrue(app.buttons["settings.privacy"].exists)
        XCTAssertTrue(app.buttons["settings.privacy"].label.contains("Privacy policy"))
        XCTAssertTrue(app.buttons["settings.terms"].exists)
        XCTAssertTrue(app.buttons["settings.terms"].label.contains("Terms of use"))
        XCTAssertTrue(support.label.contains("support@nakocorp.com"), support.label)
        support.tap()
        XCTAssertTrue(app.alerts.staticTexts["Write to support@nakocorp.com from any mailbox."].waitForExistence(timeout: 5))
        app.alerts.buttons["OK"].tap()
        XCTAssertTrue(support.waitForExistence(timeout: 3))
    }

    /// The theme picked on the welcome screen survives a relaunch.
    func testAppearanceChosenOnWelcomeIsKept() throws {
        let app = XCUIApplication.fresh()
        app.launch()
        let dark = app.buttons["appearance.dark"]
        XCTAssertTrue(dark.waitForExistence(timeout: 5))
        dark.tap()
        XCTAssertTrue(dark.isSelected)
        app.terminate()
        let again = XCUIApplication.isolated()
        again.launchArguments = ["-AppleLanguages", "(en)"]
        again.launch()
        XCTAssertTrue(again.buttons["appearance.dark"].waitForExistence(timeout: 5))
        XCTAssertTrue(again.buttons["appearance.dark"].isSelected)
        again.buttons["appearance.system"].tap()
    }
}

@MainActor
final class NotificationsUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    private func openNotifications(_ app: XCUIApplication) {
        app.tabBars.buttons["Settings"].tap()
        let row = app.buttons["settings.notifications"]
        XCTAssertTrue(row.waitForExistence(timeout: 10), "no Notifications row")
        row.tap()
    }

    /// The choices survive a relaunch that keeps the data.
    func testChoicesAreKeptAfterARelaunch() throws {
        let app = XCUIApplication.seeded(card: nil, extra: ["-BarkingUITestPushAuthorized"])
        app.launch()
        openNotifications(app)
        let nameOnly = app.buttons["notifications.preview.nameOnly"]
        XCTAssertTrue(nameOnly.waitForExistence(timeout: 10))
        nameOnly.tap()
        XCTAssertTrue(nameOnly.waitUntil({ $0.isSelected }, timeout: 5))
        let toggle = app.switches["notifications.instant"]
        XCTAssertTrue(toggle.waitUntil({ $0.isEnabled }, timeout: 10), "the switch stays disabled")
        XCTAssertEqual(toggle.value as? String, "1")
        for _ in 0..<3 where toggle.value as? String == "1" {
            toggle.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
            toggle.waitUntil({ $0.value as? String == "0" }, timeout: 5)
        }
        XCTAssertEqual(toggle.value as? String, "0")
        let invites = app.switches["notifications.invites"]
        XCTAssertTrue(invites.waitForExistence(timeout: 5))
        XCTAssertEqual(invites.value as? String, "1", "on by default")
        for _ in 0..<3 where invites.value as? String == "1" {
            invites.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
            invites.waitUntil({ $0.value as? String == "0" }, timeout: 5)
        }
        XCTAssertEqual(invites.value as? String, "0")
        let shot = XCTAttachment(screenshot: app.screenshot())
        shot.name = "notifications-invites-off"
        shot.lifetime = .keepAlways
        add(shot)
        app.terminate()

        let again = XCUIApplication.isolated()
        again.launchArguments = ["-AppleLanguages", "(en)", "-BarkingUITestNoAnimations", "-BarkingUITestPushAuthorized"]
        again.launch()
        openNotifications(again)
        XCTAssertTrue(again.buttons["notifications.preview.nameOnly"].waitForExistence(timeout: 10))
        XCTAssertTrue(again.buttons["notifications.preview.nameOnly"].isSelected)
        let toggleAgain = again.switches["notifications.instant"]
        XCTAssertTrue(toggleAgain.waitUntil({ $0.value as? String == "0" }, timeout: 10))
        XCTAssertTrue(again.switches["notifications.invites"].waitUntil({ $0.value as? String == "0" }, timeout: 10),
                      "the invitations setting is kept by the core")
    }
}

@MainActor
final class AccessibilityUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    /// Review Focus 5: the largest text size keeps the main buttons whole.
    /// Welcome scrolls at accessibility sizes (UI review B5), so a button
    /// may be a swipe away, never cut.
    func testXXLargeTextKeepsButtonsReadable() throws {
        let app = XCUIApplication.fresh(extra: ["-UIPreferredContentSizeCategoryName",
                                                "UICTContentSizeCategoryAccessibilityXXL"])
        app.launch()
        let window = app.windows.firstMatch.frame
        for title in ["Create my identity", "I already have an identity"] {
            let b = app.buttons[title].firstMatch
            XCTAssertTrue(b.waitForExistence(timeout: 5), title)
            for _ in 0..<4 where !window.contains(b.frame) { app.swipeUp() }
            XCTAssertTrue(window.contains(b.frame), "\(title) off screen: \(b.frame)")
        }
    }

    /// The conversation's banners at the largest text size, in French (the
    /// longer words): unverified and pending invitation stacked, the
    /// disabled "Renvoi possible dans 24 h" wraps inside the screen instead
    /// of being cut. With a third (a failed resend's notice), « Renvoyer »
    /// is still on screen and can be tapped.
    func testPendingInviteBannerWrapsAtAX5() throws {
        let ax5 = ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"]
        let app = XCUIApplication.seeded(language: "fr", extra: ax5)
        app.launch()
        openSamConversation(app)
        let window = app.windows.firstMatch.frame
        XCTAssertTrue(app.descendants(matching: .any)["conversation.unverified"].waitForExistence(timeout: 10),
                      "the unverified banner")
        // H-V2: at accessibility sizes they are rows of the thread, not
        // pinned above it in their own area.
        let thread = app.scrollViews["conversation.thread"]
        XCTAssertTrue(thread.descendants(matching: .any)["conversation.unverified"].exists,
                      "the unverified banner is not in the thread")
        XCTAssertTrue(thread.descendants(matching: .any)["conversation.pendingInvite"].exists,
                      "the pending invitation is not in the thread")
        XCTAssertFalse(app.scrollViews["conversation.banners"].exists, "a pinned banner area at AX5")
        // Just invited: Resend is off and says when it opens, in words.
        let waiting = app.buttons["Renvoyer"].firstMatch
        XCTAssertTrue(waiting.waitForExistence(timeout: 10), "the pending invitation's action")
        XCTAssertFalse(waiting.isEnabled)
        // At accessibility sizes the banners are the thread's first rows:
        // the action is a swipe away within it, never cut.
        reach(waiting, in: app)
        XCTAssertTrue(window.contains(waiting.frame), "the dimmed label is cut: \(waiting.frame) in \(window)")
        // Wrapped over several lines, never truncated to one (44 pt is one).
        XCTAssertGreaterThan(waiting.frame.height, 2 * 44, "one line only: \(waiting.frame)")
        add(XCTAttachment(screenshot: app.screenshot()))
        app.terminate()

        // Resend open (sent 8 days ago) and failing: its notice is a third banner.
        let three = XCUIApplication.seeded(language: "fr", extra: ax5 + ["-BarkingUITestInviteLine", "unanswered",
                                                                         "-BarkingUITestInvite", "failed"])
        three.launch()
        openSamConversation(three)
        let resend = three.buttons["Renvoyer"].firstMatch
        XCTAssertTrue(resend.waitForExistence(timeout: 10))
        XCTAssertTrue(resend.isEnabled)
        reach(resend, in: three)
        XCTAssertTrue(resend.isHittable, "Renvoyer out of reach: \(resend.frame)")
        resend.tap()
        XCTAssertTrue(three.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "Non envoyé. Réessaie dans un instant."))
            .firstMatch.waitForExistence(timeout: 5), "the failed resend's notice")
        XCTAssertTrue(three.descendants(matching: .any)["conversation.unverified"].exists, "still three banners")
        // A failure notice stays pinned above the thread, where the user is.
        let notice = three.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "Non envoyé.")).firstMatch
        XCTAssertFalse(three.scrollViews["conversation.thread"].staticTexts
            .matching(NSPredicate(format: "label CONTAINS %@", "Non envoyé.")).firstMatch.exists,
                       "the notice scrolls with the thread")
        XCTAssertTrue(window.contains(notice.frame), "the notice is off screen: \(notice.frame)")
        reach(resend, in: three)
        XCTAssertTrue(window.contains(resend.frame), "Renvoyer cut with three banners: \(resend.frame)")
        XCTAssertTrue(resend.isHittable, "Renvoyer out of reach with three banners: \(resend.frame)")
        add(XCTAttachment(screenshot: three.screenshot()))
    }

    /// Swipes the thread, whose first rows the invitation and unverified
    /// banners are at accessibility sizes, until `element` is whole on
    /// screen and hittable.
    private func reach(_ element: XCUIElement, in app: XCUIApplication) {
        let window = app.windows.firstMatch.frame
        let area = app.scrollViews["conversation.thread"]
        for _ in 0..<8 where !(element.isHittable && window.contains(element.frame)) {
            guard area.exists else { return }
            let up = element.frame.midY > area.frame.midY
            area.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: up ? 0.7 : 0.3))
                .press(forDuration: 0.05, thenDragTo: area.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)))
        }
    }

    func testStatusesHaveVoiceOverLabels() throws {
        let app = XCUIApplication.seeded()
        app.launch()
        let field = openSamChat(app)
        field.tap()
        field.typeText("status check")
        app.buttons["Send"].tap()
        // One element per bubble: the text as label, the state as value.
        let bubble = app.staticTexts["status check"]
        XCTAssertTrue(bubble.waitForExistence(timeout: 5))
        let value = bubble.value as? String ?? ""
        XCTAssertTrue(value.hasPrefix("Pending since") || value.hasPrefix("On the network since"), "value: \(value)")
    }
}

@MainActor
final class DevicesUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    /// Settings › Transparency: where the data is, and the journal with its
    /// security filter (the seeded identity has only added a contact, so the
    /// journal has little to show and the filter only has to switch).
    func testTransparencyShowsWhereTheDataIs() throws {
        let app = XCUIApplication.seeded(card: nil)
        app.launch()
        XCTAssertTrue(app.tabBars.buttons["Settings"].waitForExistence(timeout: 10))
        app.tabBars.buttons["Settings"].tap()
        let row = app.buttons["settings.transparency"]
        XCTAssertTrue(row.waitForExistence(timeout: 5))
        row.tap()
        // Under the map and its card.
        XCTAssertTrue(app.buttons["transparency.map.relays"].waitForExistence(timeout: 5))
        let nodes = app.staticTexts["Nothing in clear on the nodes"]
        for _ in 0..<4 where !nodes.exists { app.swipeUp() }
        XCTAssertTrue(nodes.exists)
        XCTAssertTrue(app.staticTexts["Journal and paths"].exists)
        // BarkingSegmented: a container of selectable buttons (UI review B2).
        let filter = app.descendants(matching: .any)["transparency.filter"]
        for _ in 0..<6 where !filter.exists { app.swipeUp() }
        XCTAssertTrue(filter.exists)
        XCTAssertTrue(filter.buttons["Everything"].isSelected)
        app.bring(filter.buttons["Keys and devices"], above: app.tabBars.firstMatch.frame.minY)
        filter.buttons["Keys and devices"].tap()
        XCTAssertTrue(filter.buttons["Keys and devices"].isSelected)
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", "Keys and devices: key changes")).firstMatch.exists)
    }

    /// The first code and its button are in sight at once on every iPhone,
    /// the whole code above the button; then the camera's step.
    func testTheLinkSheetShowsItsCodeAndItsButton() throws {
        for (language, linked, link, step) in [
            ("en", "Linked devices", "Link a new device", "Step 1 of 3: 1st code"),
            ("fr", "Appareils liés", "Lier un nouvel appareil", "Étape 1 sur 3\u{a0}: 1er code"),
        ] {
            let app = XCUIApplication.seeded(card: nil, language: language)
            app.launch()
            let settings = app.tabBars.buttons[language == "fr" ? "Réglages" : "Settings"]
            XCTAssertTrue(settings.waitForExistence(timeout: 10))
            settings.tap()
            app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", linked)).firstMatch.tap()
            XCTAssertTrue(app.buttons[link].waitForExistence(timeout: 5))
            app.buttons[link].tap()
            let code = app.images["link.code"]
            XCTAssertTrue(code.waitForExistence(timeout: 10))
            XCTAssertTrue(app.descendants(matching: .any)[step].exists, step)
            let scan = app.buttons[language == "fr" ? "Scanner le code du nouvel appareil" : "Scan the new device's code"]
            XCTAssertTrue(scan.isHittable)
            XCTAssertLessThanOrEqual(code.frame.maxY, scan.frame.minY, "the code is under the button")
            scan.tap()
            XCTAssertTrue(code.waitUntil({ !$0.exists }))
            let camera = language == "fr" ? "Scanne le code que le nouvel appareil affiche." : "Scan the code the new device shows."
            XCTAssertTrue(app.descendants(matching: .any).matching(
                NSPredicate(format: "label CONTAINS %@", camera)).firstMatch.waitForExistence(timeout: 5))
            app.terminate()
        }
    }

    /// A device removed from the account says so, with the way out, on Chats,
    /// Settings and Linked devices; "Reset this device" asks, then erases.
    func testARemovedDeviceIsToldSo() throws {
        let app = XCUIApplication.seeded(card: nil, extra: ["-BarkingUITestRemoved"])
        app.launch()
        let told = app.descendants(matching: .any).matching(
            NSPredicate(format: "label BEGINSWITH %@", "This device was removed from your account")).firstMatch
        let reset = app.buttons["Reset this device"].firstMatch
        XCTAssertTrue(app.tabBars.buttons["Settings"].waitForExistence(timeout: 10))
        XCTAssertTrue(told.waitForExistence(timeout: 5), "Chats")
        XCTAssertTrue(reset.isHittable, "Chats")
        app.tabBars.buttons["Settings"].tap()
        XCTAssertTrue(told.waitUntil { $0.exists && $0.isHittable }, "Settings")
        XCTAssertTrue(reset.isHittable, "Settings")
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "Linked devices")).firstMatch.tap()
        XCTAssertTrue(app.navigationBars["Linked devices"].waitForExistence(timeout: 5))
        XCTAssertTrue(told.waitUntil { $0.exists && $0.isHittable }, "Linked devices")
        XCTAssertFalse(app.buttons["devices.disconnect"].exists, "a removed device has nobody to leave")
        let banner = reset.frame
        reset.tap()
        XCTAssertTrue(app.staticTexts["Its chats and history will be erased."].waitForExistence(timeout: 5))
        // The dialog's button has the banner's name, and iOS lists the two in
        // either order: the one that is not where the banner's is.
        let confirm = try XCTUnwrap(app.buttons.matching(identifier: "Reset this device").allElementsBoundByIndex
            .first { $0.isHittable && $0.frame != banner }, "no button in the dialog")
        confirm.tap()
        XCTAssertTrue(app.buttons["Create my identity"].waitForExistence(timeout: 10))
    }

    /// The administrator alone: "Disconnect this device" is the wipe, with
    /// its warning, and leads back to the welcome screen.
    func testDisconnectingTheOnlyDeviceErasesIt() throws {
        let app = XCUIApplication.seeded(card: nil)
        app.launch()
        XCTAssertTrue(app.tabBars.buttons["Settings"].waitForExistence(timeout: 10))
        app.tabBars.buttons["Settings"].tap()
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "Linked devices")).firstMatch.tap()
        let disconnect = app.buttons["devices.disconnect"]
        XCTAssertTrue(disconnect.waitForExistence(timeout: 5))
        disconnect.tap()
        let warning = app.staticTexts.matching(NSPredicate(
            format: "label BEGINSWITH %@ AND label ENDSWITH %@",
            "Everything on this iPhone will be erased. Your contacts will not be told.",
            "you will need the 24-word phrase.")).firstMatch
        XCTAssertTrue(warning.waitForExistence(timeout: 5))
        app.buttons["Erase"].tap()
        XCTAssertTrue(app.buttons["Create my identity"].waitForExistence(timeout: 10))

        // Nothing is left: a relaunch (without the test reset) is a fresh install.
        app.terminate()
        let again = XCUIApplication.isolated()
        again.launchArguments = ["-AppleLanguages", "(en)"]
        again.launch()
        XCTAssertTrue(again.buttons["Create my identity"].waitForExistence(timeout: 10))
    }

    /// A departure found at launch is said on Chats and Settings, and goes on
    /// without Linked devices being opened.
    func testADepartureFoundAtLaunchIsSaid() throws {
        for (state, text, button) in [
            ("handover", "Handing over to iPad…", nil),
            ("request", "The request has not left this iPhone yet. Nothing was erased: try again.", "Try again"),
        ] as [(String, String, String?)] {
            let app = XCUIApplication.seeded(card: nil, extra: ["-BarkingUITestLeaving", state])
            app.launch()
            let row = app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", text)).firstMatch
            XCTAssertTrue(row.waitForExistence(timeout: 20), "Chats: \(state)")
            if let button { XCTAssertTrue(app.buttons[button].isHittable, "Chats: \(state)") }
            app.tabBars.buttons["Settings"].tap()
            XCTAssertTrue(row.waitUntil { $0.exists && $0.isHittable }, "Settings: \(state)")
            if let button { XCTAssertTrue(app.buttons[button].isHittable, "Settings: \(state)") }
            app.terminate()
        }
    }

    /// Left while it erases, for another tab and a sheet: the welcome screen
    /// comes all the same once it is done.
    func testLeavingTheScreenWhileItErasesEndsOnWelcome() throws {
        let app = XCUIApplication.seeded(card: nil, extra: ["-BarkingUITestHeldErase"])
        app.launch()
        XCTAssertTrue(app.tabBars.buttons["Settings"].waitForExistence(timeout: 10))
        app.tabBars.buttons["Settings"].tap()
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "Linked devices")).firstMatch.tap()
        let disconnect = app.buttons["devices.disconnect"]
        XCTAssertTrue(disconnect.waitForExistence(timeout: 5))
        disconnect.tap()
        XCTAssertTrue(app.buttons["Erase"].waitForExistence(timeout: 5))
        app.buttons["Erase"].tap()
        XCTAssertTrue(app.buttons["Erase"].waitUntil { !$0.exists })
        app.navigationBars["Linked devices"].buttons.firstMatch.tap()
        XCTAssertTrue(app.navigationBars["Linked devices"].waitUntil { !$0.exists })
        app.tabBars.buttons["Chats"].tap()
        app.buttons["New message"].tap()
        XCTAssertTrue(app.buttons["Close"].firstMatch.waitForExistence(timeout: 5))

        // The erase goes on once the app is back.
        XCUIDevice.shared.press(.home)
        app.activate()
        XCTAssertTrue(app.buttons["Create my identity"].waitForExistence(timeout: 15))
        XCTAssertTrue(app.buttons["Create my identity"].isHittable, "the sheet stayed over the welcome screen")
        XCTAssertFalse(app.tabBars.buttons["Settings"].exists)
    }
}

@MainActor
final class PhraseExportUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    /// The PDF needs a strong password; the suggestion unlocks the button.
    func testEncryptedPDFNeedsAStrongPassword() throws {
        let app = XCUIApplication.fresh()
        app.launch()
        app.buttons["Create my identity"].firstMatch.tap()
        let name = app.textFields["create.name"]
        XCTAssertTrue(name.waitForExistence(timeout: 5))
        name.tap()
        name.typeText("Alice")
        app.buttons["Create my identity"].firstMatch.tap()
        let pdf = app.buttons["Encrypted PDF"]
        XCTAssertTrue(pdf.waitForExistence(timeout: 10))
        pdf.scroll(above: app.descendants(matching: .any)["phrase.wroteItDown"], in: app)
        pdf.tap()
        let field = app.secureTextFields["pdf.password"]
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        // Return ends the entry and lowers the keyboard: with it up, the
        // pinned "Create the PDF" button covers the second field (CI).
        field.focusAndType("password1234\n", in: app)
        let confirm = app.secureTextFields["pdf.confirm"]
        XCTAssertTrue(confirm.waitForExistence(timeout: 5))
        confirm.focusAndType("password1234", in: app)
        // The error line is the field's VoiceOver hint (read once, UI review
        // B3), which XCUITest cannot read; the gate is what this checks.
        XCTAssertFalse(app.buttons["pdf.create"].isEnabled)
        app.buttons["pdf.suggest"].tap()
        XCTAssertTrue(app.buttons["pdf.create"].isEnabled)
        app.buttons["pdf.create"].tap()
        // The system share sheet opens on the file.
        XCTAssertTrue(app.otherElements["ActivityListView"].waitForExistence(timeout: 10)
                      || app.navigationBars["UIActivityContentView"].waitForExistence(timeout: 2))
    }
}

@MainActor
final class SecurityUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    private func openSecurity(_ app: XCUIApplication, file: StaticString = #filePath, line: UInt = #line) {
        app.tabBars.buttons["Settings"].tap()
        let row = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "Security")).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 10), "no Security row", file: file, line: line)
        row.tap()
    }

    /// The switch sits at the trailing edge of its row. A tap that lands
    /// while the screen is still settling (slow CI) is tried again.
    private func turnOn(_ toggle: XCUIElement, file: StaticString = #filePath, line: UInt = #line) {
        for _ in 0..<3 where !(toggle.value as? String == "1") {
            toggle.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
            toggle.waitUntil({ $0.value as? String == "1" }, timeout: 5)
        }
        XCTAssertEqual(toggle.value as? String, "1", "the switch did not turn on", file: file, line: line)
    }

    /// UI review B3: a tap does nothing, a 2 s hold opens the confirmation.
    func testEraseNeedsATwoSecondHold() throws {
        let app = XCUIApplication.seeded(card: nil, extra: ["-BarkingUITestNoAutoUnlock"])
        app.launch()
        XCTAssertTrue(app.buttons["New message"].waitForExistence(timeout: 10))
        openSecurity(app)
        let erase = app.buttons["security.erase"]
        XCTAssertTrue(erase.waitForExistence(timeout: 5))
        erase.tap()
        XCTAssertFalse(app.buttons["Erase"].waitForExistence(timeout: 1))
        // Half the hold is not enough either: the threshold is 2 s.
        erase.press(forDuration: 1.0)
        XCTAssertFalse(app.buttons["Erase"].waitForExistence(timeout: 1))
        erase.press(forDuration: 2.1)
        XCTAssertTrue(app.buttons["Erase"].waitForExistence(timeout: 3))
    }

    func testEmergencyWipeReturnsToWelcome() throws {
        let app = XCUIApplication.seeded(card: nil, extra: ["-BarkingUITestNoAutoUnlock"])
        app.launch()
        XCTAssertTrue(app.buttons["New message"].waitForExistence(timeout: 10))
        openSecurity(app)
        let erase = app.buttons["security.erase"]
        XCTAssertTrue(erase.waitForExistence(timeout: 5))
        // A tap is not enough.
        erase.tap()
        XCTAssertFalse(app.buttons["Erase"].waitForExistence(timeout: 1))
        erase.press(forDuration: 2.1)
        let warning = app.staticTexts.matching(NSPredicate(
            format: "label BEGINSWITH %@", "Everything on this iPhone will be erased.")).firstMatch
        XCTAssertTrue(warning.waitForExistence(timeout: 5))
        app.buttons["Erase"].tap()
        XCTAssertTrue(app.buttons["Create my identity"].waitForExistence(timeout: 10))
    }

    func testLockCoversTheAppAndUnlocks() throws {
        let app = XCUIApplication.seeded(card: nil, extra: ["-BarkingUITestNoAutoUnlock"])
        app.launch()
        XCTAssertTrue(app.buttons["New message"].waitForExistence(timeout: 10))
        openSecurity(app)
        let toggle = app.switches["security.lock"]
        XCTAssertTrue(toggle.waitForExistence(timeout: 5))
        turnOn(toggle)
        XCTAssertEqual(toggle.value as? String, "1")
        XCUIDevice.shared.press(.home)
        app.activate()
        XCTAssertTrue(app.staticTexts["Barking is locked"].waitForExistence(timeout: 10))
        app.buttons["Unlock"].tap()
        XCTAssertTrue(app.switches["security.lock"].waitForExistence(timeout: 10))
    }

    /// No Face ID on the way: the lock screen erases on its own.
    func testEmergencyWipeFromTheLockScreen() throws {
        let app = XCUIApplication.seeded(card: nil, extra: ["-BarkingUITestNoAutoUnlock"])
        app.launch()
        XCTAssertTrue(app.buttons["New message"].waitForExistence(timeout: 10))
        openSecurity(app)
        let toggle = app.switches["security.lock"]
        XCTAssertTrue(toggle.waitForExistence(timeout: 5))
        turnOn(toggle)
        XCUIDevice.shared.press(.home)
        app.activate()
        XCTAssertTrue(app.staticTexts["Barking is locked"].waitForExistence(timeout: 10))
        app.buttons["lock.erase"].press(forDuration: 2.1)
        app.buttons["Erase"].tap()
        XCTAssertTrue(app.buttons["Create my identity"].waitForExistence(timeout: 10))
    }

    /// A sheet open above the root stays under the cover, out of reach.
    func testLockCoversASheetOpenAboveTheRoot() throws {
        let app = XCUIApplication.seeded(card: nil, extra: ["-BarkingUITestNoAutoUnlock"])
        app.launch()
        XCTAssertTrue(app.buttons["New message"].waitForExistence(timeout: 10))
        openSecurity(app)
        let toggle = app.switches["security.lock"]
        XCTAssertTrue(toggle.waitForExistence(timeout: 5))
        turnOn(toggle)
        app.tabBars.buttons["Chats"].tap()
        app.buttons["New message"].tap()
        let sheetButton = app.buttons["Close"].firstMatch
        XCTAssertTrue(sheetButton.waitForExistence(timeout: 5))
        XCTAssertTrue(sheetButton.isHittable)
        XCUIDevice.shared.press(.home)
        app.activate()
        XCTAssertTrue(app.staticTexts["Barking is locked"].waitForExistence(timeout: 10))
        XCTAssertFalse(sheetButton.isHittable, "the sheet must be under the cover")
        XCTAssertTrue(app.buttons["Unlock"].isHittable)
        let shot = XCTAttachment(screenshot: app.screenshot())
        shot.name = "10-lock"
        shot.lifetime = .keepAlways
        add(shot)
    }

    /// The lock screen asks for the owner by itself; "Unlock" is the retry.
    func testLockScreenAsksForTheOwnerOnItsOwn() throws {
        let app = XCUIApplication.seeded(card: nil)
        app.launch()
        XCTAssertTrue(app.buttons["New message"].waitForExistence(timeout: 10))
        openSecurity(app)
        let toggle = app.switches["security.lock"]
        XCTAssertTrue(toggle.waitForExistence(timeout: 5))
        turnOn(toggle)
        XCUIDevice.shared.press(.home)
        app.activate()
        XCTAssertTrue(app.switches["security.lock"].waitForExistence(timeout: 10))
        XCTAssertFalse(app.staticTexts["Barking is locked"].exists)
    }
}

@MainActor
final class SafetyCodeUITests: XCTestCase {
    /// The exclusion screens launch the app three times, up to a minute each
    /// on a slow CI runner: more than the UI plan's two minutes.
    override func setUp() {
        continueAfterFailure = false
        executionTimeAllowance = 240
    }

    /// Opens Sam's safety code (Sam is seeded).
    private func openSafetyCode(extra: [String] = []) throws -> XCUIApplication {
        let app = XCUIApplication.seeded(extra: extra)
        app.launch()
        openSamChat(app)
        app.staticTexts["Sam"].firstMatch.tap()
        XCTAssertTrue(app.buttons["The numbers match"].waitForExistence(timeout: 5))
        return app
    }

    /// U-21: a match says "Verified", then goes back to the conversation.
    func testMatchSaysVerifiedThenGoesBack() throws {
        let app = try openSafetyCode()
        app.buttons["The numbers match"].tap()
        XCTAssertTrue(app.staticTexts["Verified"].waitForExistence(timeout: 3))
        XCTAssertTrue(app.textFields["Message"].waitForExistence(timeout: 5))
    }

    /// U-21: a mismatch opens a sheet that says what to do, in true words.
    func testMismatchOpensTheAdvice() throws {
        let app = try openSafetyCode()
        app.buttons["They don't match"].tap()
        XCTAssertTrue(app.staticTexts["Don't send anything sensitive yet. Compare again in person or on a call you trust."]
            .waitForExistence(timeout: 3))
        app.buttons["Close"].tap()
        // The banner keeps the advice (one VoiceOver element: title, then advice).
        let banner = app.descendants(matching: .any).matching(NSPredicate(
            format: "label BEGINSWITH %@ AND label CONTAINS %@", "The numbers do not match", "Don't send anything sensitive yet.")).firstMatch
        XCTAssertTrue(banner.waitForExistence(timeout: 3))
        XCTAssertFalse(app.buttons["Close"].exists)
    }

    /// App Review 1.2: Report sits with Block, says what it does before it
    /// acts, and offers the block. The simulator has no mail app: the
    /// address and the contact's code are shown, and nothing was blocked.
    func testReportAsksThenShowsTheAddress() throws {
        let app = try openSafetyCode()
        let report = app.buttons["contact.report"]
        for _ in 0..<5 where !report.isHittable { app.swipeUp() }
        XCTAssertTrue(report.isHittable)
        report.tap()
        XCTAssertTrue(app.alerts.buttons["Report and block"].waitForExistence(timeout: 3))
        XCTAssertTrue(app.alerts.staticTexts["An e-mail to NakoCorp opens with this contact’s code. Nothing leaves until you send it, and your messages are not attached."].exists)
        app.alerts.buttons["Report"].tap()
        let fallback = app.alerts.staticTexts.matching(NSPredicate(
            format: "label BEGINSWITH %@", "Write to support@nakocorp.com and give this contact’s code: ")).firstMatch
        XCTAssertTrue(fallback.waitForExistence(timeout: 5))
        app.alerts.buttons["OK"].tap()
        // Reported, the renewal of my card is offered (anti-abuse §7.2).
        let later = app.alerts.buttons["renewCard.offer.later"].firstMatch
        XCTAssertTrue(later.waitForExistence(timeout: 5), "no renewal offered after the report")
        XCTAssertTrue(app.alerts.staticTexts["Renew your card too?"].exists)
        later.tap()
        XCTAssertTrue(app.buttons["contact.block"].waitForExistence(timeout: 3), "still on the contact's page: not blocked")
    }

    /// U-2: Delete is an outlined danger button in its own zone, and asks first.
    func testDeleteIsInTheDangerZone() throws {
        let app = try openSafetyCode()
        let delete = app.buttons["contact.delete"]
        for _ in 0..<5 where !delete.isHittable { app.swipeUp() }
        XCTAssertTrue(delete.isHittable)
        delete.tap()
        XCTAssertTrue(app.buttons["Delete"].waitForExistence(timeout: 3))
    }

    // MARK: Exclusion (anti-abuse spec §6.6, §6.7)

    /// Light, dark, and the largest accessibility size.
    private static let looks: [[String]] = [
        ["-barking.appearance", "light"],
        ["-barking.appearance", "dark"],
        ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"],
    ]

    /// An excluded contact: the conversation says since when, pinned above
    /// the thread, and the composer gives way to a note.
    func testExcludedContactShowsTheBannerAndNoComposer() throws {
        for look in Self.looks {
            let app = XCUIApplication.seeded(extra: ["-BarkingUITestExcludedContact"] + look)
            app.launch()
            openSamConversation(app)
            // The date follows the simulator's region: only its words are checked.
            let banner = app.staticTexts["conversation.excluded"]
            XCTAssertTrue(banner.waitForExistence(timeout: 5), "no banner with \(look)")
            XCTAssertTrue(banner.label.hasPrefix("NakoCorp excluded this identity from Barking on "), banner.label)
            XCTAssertTrue(banner.label.contains("2026"), banner.label)
            XCTAssertTrue(app.staticTexts["You can no longer send messages to this contact."].exists, "\(look)")
            XCTAssertFalse(app.textFields["Message"].exists, "the composer is gone with \(look)")
            XCTAssertTrue(app.windows.firstMatch.frame.contains(banner.frame), "banner off screen with \(look)")
            app.terminate()
        }
    }

    /// My identity excluded: its screen opens by itself once, says since
    /// when and what still works, and Contest opens the e-mail (here, no
    /// mail app: the address instead). Closed, the banner stays on the
    /// chats and in Settings, and its Details opens the screen again.
    func testOwnExclusionOffersToContest() throws {
        for look in Self.looks {
            let app = XCUIApplication.seeded(extra: ["-BarkingUITestExcluded"] + look)
            app.launch()
            let screen = app.descendants(matching: .any)["excluded.screen"]
            XCTAssertTrue(screen.waitForExistence(timeout: 10), "the screen did not open by itself with \(look)")
            // The day in words, whatever the simulator's region writes first.
            let lead = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@",
                                                            "NakoCorp excluded it from Barking on ")).firstMatch
            XCTAssertTrue(lead.exists && lead.label.contains("December") && lead.label.contains("2026"),
                          "\(lead.label) with \(look)")
            XCTAssertTrue(app.staticTexts["You still receive messages"].exists, "\(look)")
            let contest = app.buttons["excluded.contest"]
            XCTAssertTrue(contest.isHittable, "Contest under the bar with \(look)")
            contest.tap()
            XCTAssertTrue(app.alerts.staticTexts["Write to support@nakocorp.com from any mailbox."].waitForExistence(timeout: 5),
                          "\(look)")
            app.alerts.buttons["OK"].tap()
            app.buttons["excluded.close"].tap()
            XCTAssertTrue(screen.waitForNonExistence(timeout: 5), "\(look)")
            XCTAssertTrue(app.staticTexts["NakoCorp excluded your identity from Barking"].waitForExistence(timeout: 5),
                          "no banner on the chats with \(look)")
            app.tabBars.buttons["Settings"].tap()
            let details = app.buttons["Details"].firstMatch
            XCTAssertTrue(details.waitForExistence(timeout: 5), "no banner in Settings with \(look)")
            for _ in 0..<4 where !details.isHittable { app.swipeUp() }
            details.tap()
            XCTAssertTrue(screen.waitForExistence(timeout: 5), "Details did not open the screen with \(look)")
            app.buttons["excluded.close"].tap()
            app.terminate()
        }
    }

    /// The Network tab shows the bulletin's age.
    func testNetworkShowsTheBulletinAge() throws {
        for look in Self.looks {
            let app = XCUIApplication.seeded(extra: ["-BarkingUITestBulletin"] + look)
            app.launch()
            app.tabBars.buttons["Network"].tap()
            // With the technical details, which are folded.
            let details = app.buttons["network.details"]
            XCTAssertTrue(details.waitForExistence(timeout: 10), "no details with \(look)")
            for _ in 0..<10 where !details.isHittable { app.swipeUp(velocity: .slow) }
            details.tap()
            let line = app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@",
                                                                            "Moderation list updated ")).firstMatch
            XCTAssertTrue(line.waitForExistence(timeout: 10), "no bulletin age with \(look)")
            XCTAssertTrue(line.label.contains(" ago"), line.label)
            app.terminate()
        }
    }

    // MARK: Renew my card, preparing the identity (anti-abuse spec §7.2, §7.3)

    /// Settings › Renew my card warns before it acts, then says it is done;
    /// at the default size and the largest accessibility size.
    func testRenewMyCardWarnsFirst() throws {
        for look in [[], ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"]] {
            let app = XCUIApplication.seeded(extra: look)
            app.launch()
            XCTAssertTrue(app.tabBars.buttons["Settings"].waitForExistence(timeout: 10))
            app.tabBars.buttons["Settings"].tap()
            let row = app.buttons["settings.renewCard"]
            XCTAssertTrue(row.waitForExistence(timeout: 5))
            for _ in 0..<10 where !row.isHittable { app.swipeUp() }
            row.tap()
            XCTAssertTrue(app.alerts.staticTexts["Renew your card?"].waitForExistence(timeout: 5), "\(look)")
            XCTAssertTrue(app.alerts.staticTexts.matching(NSPredicate(format: "label == %@",
                "Whoever saw your card can no longer send you invitations. The QR codes and links you already shared stop working. Your contacts get the new card.")).firstMatch.exists)
            app.alerts.buttons["Renew my card"].firstMatch.tap()
            XCTAssertTrue(row.waitUntil({ $0.label.contains("Renewed: your contacts get the new card.") }), row.label)
            app.terminate()
        }
    }

    /// While the stamp is searched, the chats show it in "Getting Barking
    /// ready" and the add-contact screen in its banner, with the progress;
    /// at the largest accessibility size too.
    func testPreparingYourIdentityShowsTheProgress() throws {
        for look in [[], ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"]] {
            // No contact yet: the chats offer "Add a contact".
            let app = XCUIApplication.seeded(card: nil, extra: ["-BarkingUITestStampPending"] + look)
            app.launch()
            let card = app.descendants(matching: .any)["setup.card"].firstMatch
            XCTAssertTrue(card.waitForExistence(timeout: 10), "no setup card on the chats with \(look)")
            XCTAssertTrue(card.label.contains("Getting Barking ready"), card.label)
            XCTAssertTrue(card.label.contains("Identity"), card.label)
            // "30%", or "30 %" where the region puts a space before the sign.
            XCTAssertNotNil(card.label.range(of: #"30\s?%"#, options: .regularExpression), card.label)
            let add = app.buttons["Add a contact"].firstMatch
            for _ in 0..<6 where !add.isHittable { app.swipeUp() }
            add.tap()
            XCTAssertTrue(app.staticTexts["Preparing your identity…"].firstMatch.waitForExistence(timeout: 5),
                          "no banner on the add-contact screen with \(look)")
            let bar = app.progressIndicators["Preparing your identity…"].firstMatch
            XCTAssertTrue(bar.exists)
            XCTAssertEqual(bar.value as? String, "30 percent")
            app.terminate()
        }
    }

    // MARK: Report sheet (anti-abuse spec §5.1)

    /// From a contact's page: the reason, the messages (none chosen), the
    /// recap gated by the consent, then (no mail account here) the share
    /// sheet's fallback.
    func testReportSheetFromAContact() throws { try report() }

    /// The same at the largest text size, where the button's bar takes half
    /// of a small iPhone.
    func testReportSheetAtTheLargestTextSize() throws {
        try report(["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"])
    }

    private func report(_ look: [String] = []) throws {
        let app = try openSafetyCode(extra: ["-BarkingUITestModerationKey"] + look)
        let report = app.buttons["contact.report"]
        for _ in 0..<8 where !report.isHittable { app.swipeUp() }
        report.tap()
        XCTAssertTrue(app.staticTexts["Why are you reporting?"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["Child sexual abuse, or someone in danger now?"].exists, "emergency first")
        let next = app.buttons["report.continue"]
        XCTAssertFalse(next.isEnabled, "no reason chosen yet")
        XCTAssertEqual(next.value as? String, "Choose a reason to continue", "the disabled button says why")
        let harassment = app.buttons["report.category.1"]
        for _ in 0..<6 where !harassment.isHittable { app.swipeUp() }
        harassment.tap()
        XCTAssertTrue(next.isEnabled)
        next.tap()
        XCTAssertTrue(app.staticTexts["Messages to attach"].waitForExistence(timeout: 5))
        let photo = app.buttons["report.message.9002"]
        XCTAssertTrue(photo.waitForExistence(timeout: 5))
        // The decimal separator follows the simulator's region.
        XCTAssertTrue(photo.label.contains("Photo · 2") && photo.label.hasSuffix("MB · not attached"), photo.label)
        XCTAssertFalse(photo.isSelected, "none chosen by default")
        let threat = app.buttons["report.message.9001"]
        threat.tap()
        XCTAssertTrue(threat.isSelected)
        next.tap()
        XCTAssertTrue(app.staticTexts["What leaves"].waitForExistence(timeout: 5))
        let recap = app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@",
                                                                         "1 message in clear, with its date")).firstMatch
        XCTAssertTrue(recap.waitForExistence(timeout: 5), "the recap counts the chosen message")
        XCTAssertFalse(next.isEnabled, "the consent gates the e-mail")
        XCTAssertEqual(next.value as? String, "Turn on the agreement to open the e-mail")
        let consent = app.switches["report.consent"]
        // At AX5 the recap runs several screens long, and XCUI calls the
        // switch hittable while the button bar still covers it.
        app.bring(consent, above: next.frame.minY)
        // The knob sits at the trailing edge; a tap that lands while the
        // swipe still scrolls is lost, so one more try.
        for _ in 0..<2 where !next.isEnabled {
            _ = consent.waitUntilStill()
            consent.coordinate(withNormalizedOffset: CGVector(dx: 0.92, dy: 0.5)).tap()
            _ = next.waitUntil({ $0.isEnabled }, timeout: 3)
        }
        XCTAssertTrue(next.isEnabled, "the consent turns the e-mail on")
        next.tap()
        XCTAssertTrue(app.buttons["report.share"].waitForExistence(timeout: 5), "no mail account: the share fallback")
        app.buttons["report.fallback.done"].tap()
        // Sent without the block: the renewal is offered.
        let later = app.alerts.buttons["renewCard.offer.later"].firstMatch
        XCTAssertTrue(later.waitForExistence(timeout: 5))
        later.tap()
    }
}

/// The Network tab when no relay answers: it says whether the connection or
/// the relays are at fault (`-BarkingUITestRescue`).
@MainActor
final class NetworkTroubleUITests: XCTestCase {
    /// It solves the identity puzzle, which the core checks.
    private static let relay = "RU5BSFBEW6TLG4MHDVARRZNWHZHA23JZR2IJCDTAVMNF7V6CA2IQ"

    override func setUp() { continueAfterFailure = false }

    private func openNetwork(_ observed: String, language: String = "en", look: [String] = []) -> XCUIApplication {
        let app = XCUIApplication.seeded(language: language, extra: ["-BarkingUITestRescue", observed] + look)
        app.launch()
        let tab = app.tabBars.buttons[language == "fr" ? "Réseau" : "Network"]
        XCTAssertTrue(tab.waitForExistence(timeout: 10))
        tab.tap()
        return app
    }

    private func says(_ app: XCUIApplication, _ text: String) -> XCUIElement {
        app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", text)).firstMatch
    }

    private func keep(_ app: XCUIApplication, _ name: String) {
        let shot = XCTAttachment(screenshot: app.screenshot())
        shot.name = name
        shot.lifetime = .keepAlways
        add(shot)
    }

    /// The relays are silent: another try, then the scan of a relay. "Try
    /// again" shows the search, then what it found.
    func testSilentRelaysOfferTheScan() throws {
        let app = openNetwork("relaysSilent")
        XCTAssertTrue(says(app, "Internet works, but no relay answers.").waitForExistence(timeout: 10))
        let scan = app.buttons["network.scan"], again = app.buttons["Try again"]
        XCTAssertTrue(scan.exists)
        XCTAssertLessThan(again.frame.midY, scan.frame.minY, "another try comes first")
        XCTAssertTrue(app.buttons["network.add"].exists)
        XCTAssertEqual(app.staticTexts["network.state"].label, "No relay")

        scan.tap()
        XCTAssertTrue(app.buttons["relay.paste"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.textFields["relay.id"].exists, "no form")
        app.buttons["Cancel"].tap()
        XCTAssertTrue(app.buttons["relay.paste"].waitForNonExistence(timeout: 5))

        again.tap()
        XCTAssertTrue(says(app, "Looking for other relays").waitForExistence(timeout: 5))
        XCTAssertFalse(scan.exists, "no action during the search")
        XCTAssertTrue(scan.waitForExistence(timeout: 10))
        XCTAssertFalse(says(app, "Looking for other relays").exists)
    }

    /// A relay read from the scan's sheet (pasted here: the simulator has no
    /// camera) is asked about, without the form, then added.
    func testAScannedRelayIsAskedAbout() throws {
        let link = "barking://node#\(Self.relay)@203.0.113.7:4433"
        let app = openNetwork("relaysSilent", look: ["-BarkingUITestPasteboard", link])
        let scan = app.buttons["network.scan"]
        XCTAssertTrue(scan.waitForExistence(timeout: 10))
        scan.tap()
        let paste = app.buttons["relay.paste"]
        XCTAssertTrue(paste.waitForExistence(timeout: 5))
        paste.tap()
        XCTAssertTrue(app.alerts.staticTexts["Add this relay?"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.textFields["relay.id"].exists, "no form")
        app.alerts.buttons["relay.confirm"].firstMatch.tap()
        let line = says(app, "Relay added. No relay answers for now, check your connection.")
        XCTAssertTrue(line.waitForExistence(timeout: 15))
        XCTAssertTrue(line.isHittable, "the outcome is off screen: \(line.frame)")
    }

    /// The connection may be at fault: never the scan. Without a network,
    /// nothing to do but wait.
    func testAConnectionProblemOffersNoScan() throws {
        for (observed, text, again) in [("siteUnreachable", "Check your connection", true),
                                        ("offline", "No internet connection", false)] {
            let app = openNetwork(observed)
            XCTAssertTrue(says(app, text).waitForExistence(timeout: 10), observed)
            XCTAssertEqual(app.buttons["Try again"].exists, again, observed)
            XCTAssertFalse(app.buttons["network.scan"].exists, observed)
            XCTAssertTrue(app.buttons["network.add"].exists, observed)
            app.terminate()
        }
    }

    /// A relay added while nobody answers is kept, and not accused.
    func testARelayAddedWhileNobodyAnswersIsKept() throws {
        let app = openNetwork("siteUnreachable")
        let add = app.buttons["network.add"]
        XCTAssertTrue(add.waitForExistence(timeout: 10))
        app.bring(add, above: app.tabBars.firstMatch.frame.minY)
        add.tap()
        let id = app.textFields["relay.id"]
        XCTAssertTrue(id.waitForExistence(timeout: 5))
        id.tap()
        id.typeText(Self.relay)
        app.textFields["relay.addr"].tap()
        app.textFields["relay.addr"].typeText("203.0.113.7:4433")
        app.navigationBars.buttons["Add"].tap()
        let checking = app.descendants(matching: .any)["network.checking"]
        XCTAssertTrue(checking.waitForExistence(timeout: 5), "nothing says the relay is being asked")
        XCTAssertTrue(checking.isHittable, "off screen: \(checking.frame)")
        let line = says(app, "Relay added. No relay answers for now, check your connection.")
        XCTAssertTrue(line.waitForExistence(timeout: 15))
        XCTAssertTrue(line.isHittable, "the outcome is off screen: \(line.frame)")
        XCTAssertTrue(app.buttons["node.\(Self.relay)"].exists, "the relay is in the list")
        keep(app, "relay-added")
    }

    /// "Backup relay list" is on until turned off, and is read as off from
    /// then on. The screenshots are for the review.
    func testTheBackupListSwitch() throws {
        for (language, network, chats) in [("en", "Network", "Chats"), ("fr", "Réseau", "Discussions")] {
            let app = openNetwork("siteUnreachable", language: language)
            let toggle = app.switches["network.listWeb"]
            XCTAssertTrue(toggle.waitUntil({ $0.exists && $0.isEnabled }, timeout: 10), language)
            app.bring(toggle, above: app.tabBars.firstMatch.frame.minY)
            XCTAssertEqual(toggle.value as? String, "1", language)
            app.swipeUp()
            keep(app, "backup-list-\(language)-on")
            app.bring(toggle, above: app.tabBars.firstMatch.frame.minY)
            toggle.switches.firstMatch.tap()
            XCTAssertTrue(toggle.waitUntil({ $0.value as? String == "0" }, timeout: 5), language)
            keep(app, "backup-list-\(language)-off")
            app.tabBars.buttons[chats].tap()
            app.tabBars.buttons[network].tap()
            XCTAssertTrue(toggle.waitUntil({ $0.value as? String == "0" }, timeout: 5), language)
            app.terminate()
        }
    }

    /// Light, dark, and French at the largest text size: the whole text, and
    /// both actions within reach. The screenshots are for the review.
    func testTroubleAtEveryLook() throws {
        let ax5 = ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"]
        let looks: [(name: String, language: String, look: [String])] = [
            ("light", "en", ["-barking.appearance", "light"]), ("dark", "en", ["-barking.appearance", "dark"]),
            ("fr-light", "fr", ["-barking.appearance", "light"]), ("fr-ax5", "fr", ax5)]
        for observed in ["relaysSilent", "siteUnreachable"] {
            for (name, language, look) in looks {
                let app = openNetwork(observed, language: language, look: look + ["-BarkingUITestNetwork", "relays=2,messages=1"])
                let again = app.buttons[language == "fr" ? "Réessayer" : "Try again"]
                XCTAssertTrue(again.waitForExistence(timeout: 10), "\(observed) \(name)")
                keep(app, "\(observed)-\(name)-1")
                let window = app.windows.firstMatch.frame
                var actions = [again]
                if observed == "relaysSilent" { actions.append(app.buttons["network.scan"]) }
                for (i, action) in actions.enumerated() {
                    app.bring(action, above: app.tabBars.firstMatch.frame.minY)
                    XCTAssertTrue(action.isHittable, "\(observed) \(name) \(i)")
                    XCTAssertTrue(action.frame.minX >= 0 && action.frame.maxX <= window.width, "\(action.frame)")
                    keep(app, "\(observed)-\(name)-\(i + 2)")
                }
                app.terminate()
            }
        }
    }
}
