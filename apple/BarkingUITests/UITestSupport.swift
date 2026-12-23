import UIKit
import XCTest

extension XCUIApplication {
    /// A fresh install state (database, key and flags removed by the app).
    static func fresh(language: String = "en", extra: [String] = []) -> XCUIApplication {
        let app = XCUIApplication.isolated()
        app.launchArguments = ["-BarkingUITestReset", "-AppleLanguages", "(\(language))"] + noAnimations(extra) + extra
        return app
    }

    /// The app kept off the network its build was configured with
    /// (`UITestNetwork` in the app): every launch of a UI test, relaunches too.
    static func isolated() -> XCUIApplication {
        let app = XCUIApplication()
        app.launchEnvironment["BARKING_UI_TEST"] = "1"
        return app
    }

    /// A ready identity made by the app at launch (Alice, with Sam as a
    /// contact when `card` is given), starting on the chats: no onboarding.
    static func seeded(_ scenario: String = "ready", card: String? = samCard, language: String = "en",
                       extra: [String] = []) -> XCUIApplication {
        var seed = ["-BarkingUITestSeed", scenario]
        if let card { seed += ["-BarkingUITestSeedCard", card] }
        return fresh(language: language, extra: seed + extra)
    }

    /// Animations are off unless the test keeps them (`-BarkingUITestKeepAnimations`).
    private static func noAnimations(_ extra: [String]) -> [String] {
        extra.contains("-BarkingUITestKeepAnimations") ? [] : ["-BarkingUITestNoAnimations"]
    }
}

extension XCUIElement {
    /// Polls `predicate` on this element until it holds or `timeout` runs out.
    /// The run loop keeps turning between polls, so this is not a fixed pause.
    @discardableResult
    func waitUntil(_ predicate: @escaping (XCUIElement) -> Bool, timeout: TimeInterval = 10) -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if predicate(self) { return true }
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
        }
        return predicate(self)
    }
}

extension XCUIElement {
    /// Waits until the element's frame has stopped moving: a scroll that has
    /// settled, so the screenshot that follows is of the final position.
    /// False when the element is missing or never settles.
    @discardableResult
    func waitUntilStill(timeout: TimeInterval = 5) -> Bool {
        guard waitForExistence(timeout: timeout) else { return false }
        let deadline = Date().addingTimeInterval(timeout)
        var last = frame
        var calm = 0
        var reads = 0
        // On a slow machine one read takes seconds: the time alone would
        // end before enough of them to tell.
        while Date() < deadline || reads < 6 {
            reads += 1
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
            guard exists else { return false }
            let now = frame
            calm = now == last ? calm + 1 : 0
            last = now
            if calm >= 3 { return true }
        }
        return false
    }
}

extension XCUIElement {
    /// Taps this bubble's control slot (a `side` square, `padding` in from
    /// its leading edge, vertically centred), which is no element of its
    /// own. First waits until the bubble is hittable and two frame reads in
    /// a row match (the list done scrolling, the row laid out: a cold first
    /// run can still be moving), then builds the point from that frame
    /// right before the tap. On failure the tree is printed, and a long
    /// press read as such (its menu's "Details") fails the test.
    func tapControlSlot(padding: CGFloat, side: CGFloat, in app: XCUIApplication,
                        file: StaticString = #filePath, line: UInt = #line) {
        // Cold first run (a freshly booted simulator): the banners above
        // the list arrive late and can leave a short thread drawn below
        // the list's visible part, out of reach, until the list is
        // scrolled. A drag brings it back; the tap stays the subject here.
        if !waitUntil({ $0.isHittable }, timeout: 5) {
            print("SLOTTREE (not hittable, list dragged)>>>\n\(app.debugDescription)\n<<<SLOTTREE")
            app.scrollViews.firstMatch.swipeUp()
        }
        let ready = waitUntil({ $0.isHittable }, timeout: 5) && waitUntilSteady()
        if !ready { print("SLOTTREE>>>\n\(app.debugDescription)\n<<<SLOTTREE") }
        XCTAssertTrue(ready, "\(self) is not hittable and still", file: file, line: line)
        coordinate(withNormalizedOffset: .zero)
            .withOffset(CGVector(dx: padding + side / 2, dy: frame.height / 2))
            .tap()
        if app.buttons["Details"].exists {
            print("SLOTTREE>>>\n\(app.debugDescription)\n<<<SLOTTREE")
            XCTFail("the slot tap opened the message's menu", file: file, line: line)
        }
    }

    /// True once two consecutive frame reads match, within `timeout`.
    private func waitUntilSteady(timeout: TimeInterval = 5) -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        var last = frame
        while Date() < deadline {
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
            guard exists else { return false }
            let now = frame
            if now == last, !now.isEmpty { return true }
            last = now
        }
        return false
    }
}

extension XCUIElement {
    /// Scrolls until this element is whole above the pinned `bar`: half under
    /// it, it is said hittable and the bar takes the tap. The drag starts high,
    /// where neither the bar nor the keyboard is.
    func scroll(above bar: XCUIElement, in app: XCUIApplication) {
        for _ in 0..<12 where frame.maxY > bar.frame.minY {
            let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.35))
            start.press(forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.1)))
            waitUntilStill()
        }
    }

    var hasKeyboardFocus: Bool { (value(forKey: "hasKeyboardFocus") as? Bool) ?? false }

    /// Scrolls the field out from under the keyboard's call-to-action bar,
    /// taps it until it holds the keyboard, then types. With the software
    /// keyboard up (CI has no hardware keyboard), a field low in a form can
    /// sit under the pinned button, which then takes the tap.
    func focusAndType(_ text: String, in app: XCUIApplication,
                      file: StaticString = #filePath, line: UInt = #line) {
        // The scroll view holding this field: under a sheet, the first one
        // in the app may be the screen behind it.
        let scroll = app.scrollViews.containing(elementType, identifier: identifier).firstMatch
        for _ in 0..<3 where !hasKeyboardFocus {
            for _ in 0..<3 where !isHittable { (scroll.exists ? scroll : app).swipeUp() }
            tap()
            waitUntil({ $0.hasKeyboardFocus }, timeout: 3)
        }
        XCTAssertTrue(hasKeyboardFocus, "\(self) never got the keyboard", file: file, line: line)
        typeText(text)
    }
}

/// From a seeded app, opens the conversation with Sam through his page
/// under Contacts, without waiting for anything in it. Chats lists only
/// conversations with a message: a freshly seeded Sam is under Contacts only.
@MainActor
func openSamConversation(_ app: XCUIApplication, file: StaticString = #filePath, line: UInt = #line) {
    let contacts = app.tabBars.buttons["Contacts"]
    XCTAssertTrue(contacts.waitForExistence(timeout: 10), "no Contacts tab", file: file, line: line)
    contacts.tap()
    let sam = app.staticTexts["Sam"].firstMatch
    XCTAssertTrue(sam.waitForExistence(timeout: 10), "Sam is not in the contacts", file: file, line: line)
    sam.tap()
    let message = app.buttons["contact.message"]
    XCTAssertTrue(message.waitForExistence(timeout: 5), "no Send a message on Sam's page", file: file, line: line)
    message.tap()
}

/// From a seeded app, opens the conversation with Sam and returns its
/// message field.
@MainActor
@discardableResult
func openSamChat(_ app: XCUIApplication, file: StaticString = #filePath, line: UInt = #line) -> XCUIElement {
    openSamConversation(app, file: file, line: line)
    let field = app.textFields["Message"]
    XCTAssertTrue(field.waitForExistence(timeout: 5), "no message field", file: file, line: line)
    return field
}

/// Creates an identity through the onboarding and lands on the chats.
@MainActor
func onboard(_ app: XCUIApplication, confirm: Bool = true) throws {
    try createToReady(app, confirm: confirm)
    app.buttons["ready.later"].tap()
    XCTAssertTrue(app.buttons["New message"].waitForExistence(timeout: 10))
}

/// From Welcome to the phrase screen, in any language.
@MainActor
func createIdentity(_ app: XCUIApplication) {
    app.buttons["welcome.create"].tap()
    let name = app.textFields["create.name"]
    XCTAssertTrue(name.waitForExistence(timeout: 5))
    name.tap()
    name.typeText("Alice")
    app.buttons["create.create"].tap()
}

/// Creates an identity up to the last page of the onboarding.
@MainActor
func createToReady(_ app: XCUIApplication, confirm: Bool = true) throws {
    createIdentity(app)
    XCTAssertTrue(app.staticTexts["Your recovery phrase"].waitForExistence(timeout: 10))
    var words: [Int: String] = [:]
    for i in 1...24 {
        let index = app.staticTexts.matching(identifier: "phrase.word.\(i)").firstMatch
        if index.exists { words[i] = index.label }
    }
    XCTAssertEqual(words.count, 24)
    app.descendants(matching: .any)["phrase.wroteItDown"].tap()
    app.buttons["Continue"].tap()
    if confirm {
        for q in 0..<3 {
            let label = app.staticTexts.matching(identifier: "quiz.question.\(q)").firstMatch
            XCTAssertTrue(label.waitForExistence(timeout: 5))
            let n = Int(label.value as? String ?? "") ?? 0
            app.buttons["quiz.\(q).\(words[n] ?? "")"].tap()
        }
        app.buttons["Confirm"].tap()
    } else {
        app.buttons["Later"].tap()
    }
    passLockStep(app)
    XCTAssertTrue(app.buttons["ready.later"].waitForExistence(timeout: 10), "no ready page")
}

/// The lock step after the phrase (create and recover): the UI tests run
/// without a protection key, so it shows Continue; a device with one shows
/// "Use Face ID" and its system prompt.
@MainActor
func passLockStep(_ app: XCUIApplication) {
    let cont = app.buttons["lock.continue"]
    let use = app.buttons["lock.use"]
    if cont.waitForExistence(timeout: 10) { cont.tap() } else if use.exists { use.tap() }
}

/// The way back Welcome offers: "I already have an identity", then one of
/// its two choices (`existing.device` or `existing.words`).
@MainActor
func chooseExisting(_ choice: String, in app: XCUIApplication, file: StaticString = #filePath, line: UInt = #line) {
    app.buttons["welcome.existing"].firstMatch.tap()
    let button = app.buttons[choice]
    XCTAssertTrue(button.waitForExistence(timeout: 5), "no \(choice)", file: file, line: line)
    // At the largest text sizes, the second one is a few screens down.
    for _ in 0..<8 where !button.isHittable { app.swipeUp() }
    button.tap()
}

/// No dot of the sky lies over Welcome's header, text or buttons: the sky's
/// frame, which clips its dots, stays between them. Passes where there is no
/// sky (accessibility sizes); returns whether there is one.
@MainActor
@discardableResult
func assertNoDotOverWelcomeText(_ app: XCUIApplication, file: StaticString = #filePath, line: UInt = #line) -> Bool {
    let header = app.descendants(matching: .any)["welcome.header"].firstMatch
    let text = app.descendants(matching: .any)["welcome.text"].firstMatch
    XCTAssertTrue(text.waitForExistence(timeout: 5), "no welcome.text", file: file, line: line)
    let sky = app.descendants(matching: .any)["welcome.sky"].firstMatch
    guard sky.exists else { return false }
    XCTAssertGreaterThanOrEqual(sky.frame.minY, header.frame.maxY, "the sky covers the header", file: file, line: line)
    XCTAssertLessThanOrEqual(sky.frame.maxY, text.frame.minY, "the sky covers the text", file: file, line: line)
    XCTAssertGreaterThanOrEqual(app.buttons["welcome.create"].frame.minY, text.frame.maxY, file: file, line: line)
    return true
}

extension XCUIApplication {
    /// Scrolls the middle of `element`, where it is tapped, between the
    /// navigation bar and what stands from `bottom` down. A swipe does not: it
    /// flings past, and scrolls nothing when it starts on a bar that takes
    /// half of a small screen. The finger goes on the page's margin, between
    /// the bars, slowly: a faster one still flings to twice its length.
    @MainActor
    func bring(_ element: XCUIElement, above bottom: CGFloat) {
        let top = navigationBars.allElementsBoundByIndex.map(\.frame.maxY).max() ?? 0
        let origin = coordinate(withNormalizedOffset: .zero)
        let reach = bottom - top - 40
        for _ in 0..<12 {
            _ = element.waitUntilStill()
            let middle = element.frame.midY
            if middle > top + 30, middle < bottom - 30 { return }
            let away = min(max(middle - (top + bottom) / 2, -reach), reach)
            let start = away > 0 ? bottom - 20 : top + 20
            origin.withOffset(CGVector(dx: 10, dy: start))
                .press(forDuration: 0.05, thenDragTo: origin.withOffset(CGVector(dx: 10, dy: start - away)),
                       withVelocity: .slow, thenHoldForDuration: 0.3)
        }
    }
}
