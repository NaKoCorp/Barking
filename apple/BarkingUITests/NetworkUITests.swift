import XCTest

/// The Network page in the states of `-BarkingUITestNetwork`: what its first
/// screen holds, what it never shows, and the page without a relay.
@MainActor
final class NetworkUITests: XCTestCase {
    /// The text of every message that `-BarkingUITestNetwork` puts in the queue.
    private static let body = "Bring the blue bag"

    override func setUp() { continueAfterFailure = false }

    private func open(_ network: String, language: String = "en", extra: [String] = []) -> XCUIApplication {
        let app = XCUIApplication.seeded(card: nil, language: language, extra: ["-BarkingUITestNetwork", network] + extra)
        app.launch()
        let tab = app.tabBars.buttons[language == "fr" ? "Réseau" : "Network"]
        XCTAssertTrue(tab.waitForExistence(timeout: 20))
        tab.tap()
        return app
    }

    private func texts(_ app: XCUIApplication, containing text: String) -> XCUIElement {
        app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@ OR value CONTAINS %@", text, text)).firstMatch
    }

    /// The state, "Sync now" and the first message that waits, without a
    /// scroll; and no text of a message anywhere on the page.
    func testTheFirstScreen() throws {
        for language in ["en", "fr"] {
            let app = open("relays=4,messages=4,sync=3,up", language: language)
            let state = app.staticTexts["network.state"]
            XCTAssertTrue(state.waitUntil({ $0.exists && $0.label == (language == "fr" ? "Le réseau répond" : "The network answers") }))
            let sync = app.buttons[language == "fr" ? "Synchroniser" : "Sync now"]
            let first = app.descendants(matching: .any).matching(identifier: "network.waiting").firstMatch
            XCTAssertTrue(first.waitForExistence(timeout: 5))
            XCTAssertTrue(first.label.contains("Sam"), first.label)
            for (name, element) in [("the state", state), ("Sync now", sync), ("the first message", first)] {
                XCTAssertTrue(element.exists, name)
                XCTAssertLessThanOrEqual(element.frame.maxY, app.tabBars.firstMatch.frame.minY, "\(language): \(name)")
                XCTAssertGreaterThanOrEqual(element.frame.minY, app.navigationBars.firstMatch.frame.minY, "\(language): \(name)")
            }
            XCTAssertGreaterThanOrEqual(sync.frame.height, 44)
            XCTAssertEqual(app.descendants(matching: .any).matching(identifier: "network.waiting").count, 3)
            XCTAssertFalse(texts(app, containing: Self.body).exists, "the text of a message")
            app.terminate()
        }
    }

    func testWhoSeesWhatOpensAtTheRelays() throws {
        let app = open("relays=1,up")
        let who = app.buttons["network.who"]
        XCTAssertTrue(who.waitForExistence(timeout: 10))
        for _ in 0..<5 where !who.isHittable { app.swipeUp(velocity: .slow) }
        who.tap()
        let relays = app.buttons.matching(NSPredicate(format: "label CONTAINS 'elays' AND selected == true")).firstMatch
        XCTAssertTrue(relays.waitForExistence(timeout: 10), "the relays are not selected")
    }

    /// Nothing can leave: what to do comes first, and no sync is offered.
    func testWithoutARelay() throws {
        let app = open("relays=0,messages=1")
        XCTAssertTrue(app.staticTexts["network.state"].waitUntil({ $0.exists && $0.label == "No relay" }))
        XCTAssertFalse(app.buttons["Sync now"].exists)
        XCTAssertEqual(app.buttons["network.pending"].label, "1 message waiting")
        XCTAssertFalse(app.buttons["+ Add a relay"].exists, "offered twice")
        app.buttons["network.add"].tap()
        XCTAssertTrue(app.textFields["relay.id"].waitForExistence(timeout: 5))
    }

    /// Some are known and none is in use: a sync is still offered, and the
    /// page of such a relay does not show it as one that answers.
    func testNoRelayInUse() throws {
        let app = open("relays=0,known=2,up")
        XCTAssertTrue(app.staticTexts["network.state"].waitUntil({ $0.exists && $0.label == "No relay in use" }))
        XCTAssertTrue(app.buttons["Sync now"].exists)
        openKnownRelay(app)
        let sky = app.images["network.sky"]
        XCTAssertTrue(sky.waitUntil({ $0.exists && ($0.value as? String ?? "").contains("a relay it does not use") }))
    }

    private func openKnownRelay(_ app: XCUIApplication) {
        let others = app.buttons["network.others"]
        for _ in 0..<8 where !(others.exists && others.isHittable) { app.swipeUp(velocity: .slow) }
        others.tap()
        let relay = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'node.'")).firstMatch
        XCTAssertTrue(relay.waitForExistence(timeout: 5))
        relay.tap()
    }

    /// A sync stopped on this iPhone: neither the page nor Chats says that
    /// the relays do not answer.
    func testASyncStoppedOnThisIPhone() throws {
        for (language, state, tried, button, chats) in [
            ("en", "Could not sync just now", "last try", "Sync now", "Chats"),
            ("fr", "Synchro impossible pour l’instant", "dernier essai", "Synchroniser", "Discussions"),
        ] {
            let app = open("relays=4,messages=1,broken", language: language)
            XCTAssertTrue(app.staticTexts["network.state"].waitUntil({ $0.exists && $0.label == state }), language)
            app.buttons[button].tap()
            XCTAssertTrue(app.staticTexts["network.result"].waitUntil({ $0.exists && $0.label.hasPrefix(tried) }), language)
            for blame in ["No relay", "nreachable", "Aucun relais", "njoignable"] {
                XCTAssertFalse(texts(app, containing: blame).exists, "\(language): \(blame)")
            }
            app.tabBars.buttons[chats].tap()
            XCTAssertTrue(texts(app, containing: "\(state).").waitForExistence(timeout: 10), language)
            XCTAssertFalse(texts(app, containing: language == "fr" ? "Aucun relais" : "No relay").exists, language)
            app.terminate()
        }
    }

    /// Nothing read: neither "No relay" nor "nothing waits".
    func testUnreadable() throws {
        let app = open("unreadable,up")
        XCTAssertTrue(app.staticTexts["network.state"].waitUntil({ $0.exists && $0.label == "Relays unavailable" }))
        XCTAssertTrue(app.buttons["network.pending"].waitUntil({ $0.label == "What waits could not be read" }))
        XCTAssertFalse(app.buttons["network.add"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["network.loadFailed"].exists)
        XCTAssertTrue(app.buttons["Sync now"].exists)
    }

    /// The details are folded; a bulletin out of date is said outside.
    func testTheDetailsAreFolded() throws {
        let app = open("relays=4,up")
        app.buttons["Sync now"].tap()
        XCTAssertTrue(app.staticTexts["network.result"].waitForExistence(timeout: 10))
        let details = app.buttons["network.details"]
        XCTAssertTrue(details.waitForExistence(timeout: 10))
        for _ in 0..<5 where !details.isHittable { app.swipeUp(velocity: .slow) }
        XCTAssertFalse(app.descendants(matching: .any)["network.bulletin"].exists)
        details.tap()
        XCTAssertTrue(app.descendants(matching: .any)["network.bulletin"].waitForExistence(timeout: 5))
        XCTAssertTrue(texts(app, containing: "$ barking sync").waitForExistence(timeout: 5))
        app.terminate()

        let stale = open("relays=4,stale")
        let bulletin = stale.descendants(matching: .any)["network.bulletin"]
        XCTAssertTrue(bulletin.waitForExistence(timeout: 10))
        XCTAssertLessThan(bulletin.frame.minY, stale.buttons["network.pending"].frame.minY)
    }

    /// Pictures for review (`TEST_RUNNER_BARKING_NETWORK_SHOTS` = a folder on
    /// the Mac, `..._NAME` = a prefix, `..._SIZE` = a content size category,
    /// `..._LANG`, `..._DARK`, `..._STATES` = names of the list). Skipped otherwise.
    func testNetworkShots() throws {
        let env = ProcessInfo.processInfo.environment
        guard let dir = env["BARKING_NETWORK_SHOTS"], !dir.isEmpty else { throw XCTSkip("no shots folder") }
        let language = env["BARKING_NETWORK_SHOTS_LANG"] ?? "en", name = env["BARKING_NETWORK_SHOTS_NAME"] ?? "shot"
        let size = env["BARKING_NETWORK_SHOTS_SIZE"].flatMap { $0.isEmpty ? nil : ["-UIPreferredContentSizeCategoryName", $0] } ?? []
        let dark = env["BARKING_NETWORK_SHOTS_DARK"] == nil ? [] : ["-barking.appearance", "dark"]
        let states: [(String, String, [String])] = [
            ("reachable", "relays=4,messages=1,sync=3,up", []), ("unreachable", "relays=4,messages=2,sync=1", []),
            ("syncing", "relays=4,messages=1,up", ["-BarkingUITestSlowSync", "60", "-BarkingUITestKeepAnimations"]),
            ("no-relay", "relays=0,messages=1", []), ("unreadable", "unreadable,up", []),
            ("30-packets", "relays=4,messages=27,sync=3,up", []), ("1-relay", "relays=1,up", []),
            ("12-relays-stale", "relays=12,messages=3,up,stale", []), ("empty", "relays=4,up", []),
            ("none-in-use", "relays=0,known=2,up", []), ("known", "relays=2,known=1,up", []),
            ("read-failed", "relays=4,messages=2,sync=1,up,fails=8", []),
            ("stopped", "relays=4,messages=2,sync=1,broken", []),
        ]
        let asked = env["BARKING_NETWORK_SHOTS_STATES"]?.split(separator: ",").map(String.init)
        for (state, network, extra) in states where asked?.contains(state) ?? true {
            let app = open(network, language: language, extra: size + dark + extra)
            XCTAssertTrue(app.staticTexts["network.state"].waitForExistence(timeout: 10))
            RunLoop.current.run(until: Date().addingTimeInterval(1.5))
            if ["read-failed", "unreachable"].contains(state) {
                if state == "read-failed" { RunLoop.current.run(until: Date().addingTimeInterval(8)) }
                app.buttons[language == "fr" ? "Synchroniser" : "Sync now"].tap()
                RunLoop.current.run(until: Date().addingTimeInterval(1.5))
            }
            var n = 0
            func save(_ label: String) throws {
                try app.screenshot().pngRepresentation
                    .write(to: URL(fileURLWithPath: dir).appendingPathComponent("\(name)-\(state)-\(label).png"))
            }
            try save("1")
            let pages = size.isEmpty ? 3 : 7
            let details = app.buttons["network.details"]
            while n < pages, ["reachable", "unreachable", "12-relays-stale", "unreadable", "no-relay", "none-in-use", "read-failed"].contains(state) {
                if details.exists, details.isHittable, ["Collapsed", "Replié"].contains(details.value as? String) { details.tap() }
                app.swipeUp(velocity: .slow)
                n += 1
                try save("\(n + 1)")
            }
            if ["reachable", "30-packets", "empty"].contains(state) {
                for _ in 0..<(pages + 1) { app.swipeDown(velocity: .fast) }
                app.buttons["network.pending"].tap()
                RunLoop.current.run(until: Date().addingTimeInterval(1))
                try save("pending")
                app.navigationBars.buttons.firstMatch.tap()
            }
            if state == "known" {
                openKnownRelay(app)
                RunLoop.current.run(until: Date().addingTimeInterval(1.5))
                try save("relay")
            }
            if state == "reachable" {
                let relay = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'node.'")).firstMatch
                for _ in 0..<8 where !(relay.exists && relay.isHittable) { app.swipeUp(velocity: .slow) }
                relay.tap()
                RunLoop.current.run(until: Date().addingTimeInterval(1.5))
                try save("relay-1")
                app.swipeUp(velocity: .slow)
                try save("relay-2")
            }
            app.terminate()
        }
    }
}
