import SwiftUI
import UIKit
import UserNotifications
import XCTest
@testable import Barking
@testable import BarkingKit

/// The small scenes at the head of the screens where data is explained:
/// when each is drawn, that its story is told once per opening of the app,
/// and that nothing under it moves when it goes.
@MainActor
final class DataSceneTests: XCTestCase {
    private static let ids = ["wake-up", "contacts-copy", "same-code", "media-direct", "invitation"]
    private let en = Locale(identifier: "en_US")
    private let fr = Locale(identifier: "fr_FR")
    private let contact = "zab2-2ccf-kzfa-fsms-5gfi"

    private func core(_ d: FakeDevice) -> CoreService { CoreService(device: d, runner: DirectRunner()) }

    // MARK: When: Notifications

    private func notifications(_ status: UNAuthorizationStatus, relay: String = "relay.local",
                               _ d: FakeDevice = FakeDevice()) -> NotificationsModel {
        let push = PushToken()
        push.info = ["BarkingRelayHost": relay]
        push.authorization = { status }
        return NotificationsModel(core: core(d), push: push)
    }

    func testWakeUpNeedsARelayAndThePermission() async {
        for (status, drawn) in [(UNAuthorizationStatus.authorized, true), (.notDetermined, true), (.denied, false)] {
            let m = notifications(status)
            XCTAssertNil(m.drawsScene, "the permission was not read")
            await m.load()
            XCTAssertEqual(m.drawsScene, drawn, "\(status.rawValue)")
        }
        let none = notifications(.authorized, relay: "")
        XCTAssertEqual(none.drawsScene, false, "no relay in this build: known at once")
        await none.load()
        XCTAssertEqual(none.drawsScene, false)
    }

    /// The switch changes nothing: the scene says what happens when it is on.
    func testWakeUpStaysWithTheSwitchOff() async {
        let d = FakeDevice()
        let m = notifications(.authorized, d)
        await m.load()
        await m.setInstant(false)
        XCTAssertEqual(m.state, .off)
        XCTAssertEqual(m.drawsScene, true)
    }

    // MARK: When: Contacts backup

    private func backup(_ change: (inout BackupStatus) -> Void) async -> BackupModel {
        let d = FakeDevice()
        change(&d.backup)
        let m = BackupModel(core: core(d), owner: { true })
        await m.load()
        return m
    }

    func testContactsCopyOnlyBeforeTheBackupIsOn() async {
        XCTAssertFalse(BackupModel(core: core(FakeDevice())).drawsScene, "loading")
        let off = await backup { _ in }
        XCTAssertEqual(off.phase, .off)
        XCTAssertTrue(off.drawsScene)
        let on = await backup { $0.enabled = true }
        XCTAssertFalse(on.drawsScene)
        let linked = await backup { $0.isAdmin = false }
        XCTAssertFalse(linked.drawsScene)
        let pending = await backup { $0.restorePending = true }
        XCTAssertFalse(pending.drawsScene)
        for reached: UInt32 in [0, 3] {
            let erasing = await backup { $0.erase = EraseSummary(reached: reached, expected: 5, done: false) }
            XCTAssertEqual(erasing.phase, .off)
            XCTAssertFalse(erasing.drawsScene, "an erase is pending: \(reached) nodes reached")
        }
    }

    // MARK: When: Safety code

    private func safety(_ d: FakeDevice, verified: Bool = false, known: KnownContact? = nil) -> ContactModel {
        d.contactList = [Contact(fingerprint: contact, alias: nil, displayName: "Maya", verified: verified, inviteLine: .none)]
        return ContactModel(contact: contact, core: core(d), known: known)
    }

    func testSameCodeOnlyBeforeAnAnswer() async {
        let m = safety(FakeDevice())
        XCTAssertNil(m.drawsScene(after: nil), "the contact was not read")
        await m.load()
        XCTAssertEqual(m.drawsScene(after: nil), true)
        XCTAssertEqual(m.drawsScene(after: .sent), true)
        XCTAssertEqual(m.drawsScene(after: .tooSoon(retryAt: 1)), true)
        for refused in [AddContactModel.InviteResult.staleCard, .tooLarge, .failed] {
            XCTAssertEqual(m.drawsScene(after: refused), false, "a banner is right under it")
        }
        m.mismatch()
        XCTAssertEqual(m.drawsScene(after: nil), false)
    }

    /// The same warning, whether the card was found too old with the add or
    /// when the invitation is sent again.
    func testSameCodeNotWithACardTooOldToInvite() async {
        let d = FakeDevice()
        let m = safety(d)
        await m.load()
        d.inviteError = .TooSoon(retryAt: 1)
        await m.resend()
        XCTAssertEqual(m.drawsScene(after: nil), true, "only a date")
        d.inviteError = .StaleCard
        await m.resend()
        XCTAssertTrue(m.resendStaleCard)
        XCTAssertEqual(m.drawsScene(after: nil), false)
    }

    func testSameCodeGoesOnceVerified() async {
        let m = safety(FakeDevice(), verified: true)
        await m.load()
        XCTAssertEqual(m.drawsScene(after: nil), false)
        let fresh = safety(FakeDevice())
        await fresh.load()
        await fresh.match()
        // The page closes by itself: not drawn, and nothing moves until then.
        XCTAssertNil(fresh.drawsScene(after: nil))
        await fresh.undo()
        XCTAssertEqual(fresh.drawsScene(after: nil), true)
    }

    /// The list and the conversation know it already: the page opens right.
    func testSameCodeTakesWhatIsKnown() {
        XCTAssertEqual(safety(FakeDevice(), known: KnownContact(name: "Maya", verified: true)).drawsScene(after: nil), false)
        XCTAssertEqual(safety(FakeDevice(), known: KnownContact(name: "Maya", verified: false)).drawsScene(after: nil), true)
    }

    func testSameCodeOfAContactThatCannotBeRead() async {
        let d = FakeDevice()
        let m = safety(d)
        d.contactsError = NSError(domain: "test", code: 1)
        await m.load()
        XCTAssertEqual(m.drawsScene(after: nil), false, "it may be verified")
    }

    // MARK: When: Media

    func testMediaDirectNeedsTheProvider() async {
        let d = FakeDevice()
        let m = MediaSettingsModel(core: core(d))
        XCTAssertNil(m.drawsScene, "the provider was not read")
        await m.load()
        XCTAssertNotNil(m.provider)
        XCTAssertEqual(m.drawsScene, true)
        await m.disable()
        XCTAssertEqual(m.drawsScene, true, "the switch changes nothing")

        let closed = core(d)
        await closed.close()
        let unknown = MediaSettingsModel(core: closed)
        await unknown.load()
        XCTAssertNil(unknown.provider)
        XCTAssertEqual(unknown.drawsScene, false)
    }

    // MARK: When: Invitation

    private func invitation(_ d: FakeDevice, clash: Bool = false) -> RequestModel {
        d.requestList = [ContactRequestInfo(fingerprint: contact, displayName: "Léa", firstSeen: 1_000, lastSeen: 2_000,
                                            inviteCount: 1, pendingMessages: 0, hidden: false, unseen: false, nameClash: clash)]
        return RequestModel(fingerprint: contact, core: core(d))
    }

    func testInvitationNeverWithAWarning() async {
        let m = invitation(FakeDevice())
        XCTAssertNil(m.drawsScene, "the request was not read")
        await m.load()
        XCTAssertEqual(m.drawsScene, true)
        let clash = invitation(FakeDevice(), clash: true)
        await clash.load()
        XCTAssertEqual(clash.drawsScene, false)
        for error in [BarkingError.StaleCard, .DeviceTaken(name: "Bob", fingerprint: "b0b")] {
            let d = FakeDevice()
            let refused = invitation(d)
            await refused.load()
            d.acceptError = error
            _ = await refused.accept(alias: "")
            XCTAssertNotNil(refused.error)
            XCTAssertEqual(refused.drawsScene, false, "\(error)")
        }
    }

    // MARK: Where

    /// Five screens and no other: above all not the sheet that asks for the
    /// media service's consent.
    func testFiveScreensHaveAScene() throws {
        let features = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Barking/Features")
        guard let walker = FileManager.default.enumerator(at: features, includingPropertiesForKeys: nil) else {
            throw SourcesNotRead(message: "sources not readable at \(features.path)")
        }
        var found: [String: String] = [:]
        for case let file as URL in walker where file.pathExtension == "swift" {
            let text = try String(contentsOf: file, encoding: .utf8)
            for id in Self.ids where text.contains("DataScene(\"\(id)\"") { found[id, default: ""] += file.lastPathComponent }
        }
        XCTAssertEqual(found, ["wake-up": "NotificationsView.swift", "contacts-copy": "BackupView.swift",
                               "same-code": "SafetyCodeView.swift", "media-direct": "MediaSettingsView.swift",
                               "invitation": "RequestView.swift"])
    }

    // MARK: Its room

    /// A scene as the screens place it: right above what follows.
    private struct Page: View {
        let id: String
        let shown: Bool?
        var memory = DataSceneMemory()
        var body: some View {
            VStack(spacing: 0) {
                DataScene(id, shown: shown, memory: memory)
                Text(verbatim: "under it").frame(height: 40)
            }
        }
    }

    private func height(_ id: String, _ shown: Bool?, _ size: DynamicTypeSize = .large, _ locale: Locale, width: CGFloat) -> CGFloat {
        let page = Page(id: id, shown: shown).dynamicTypeSize(size).environment(\.locale, locale).frame(width: width)
        return UIHostingController(rootView: page).sizeThatFits(in: CGSize(width: 1000, height: 1000)).height
    }

    /// All its room or none, at every text size: never a gap.
    func testARoomOrNoGap() throws {
        let room = 23 * DotSky.pitch + Space.s4
        for id in Self.ids {
            for locale in [en, fr] {
                XCTAssertEqual(height(id, true, locale, width: 335), 40 + room, id)
                XCTAssertEqual(height(id, nil, locale, width: 335), 40 + room, "\(id): its room is kept until it is known")
                XCTAssertEqual(height(id, false, locale, width: 335), 40, id)
                XCTAssertEqual(height(id, true, .accessibility1, locale, width: 335), 40, id)
                XCTAssertEqual(height(id, nil, .accessibility1, locale, width: 335), 40, id)
                let scene = try XCTUnwrap(SkyScene.load(id))
                for size in [DynamicTypeSize.xLarge, .xxLarge, .xxxLarge] {
                    let plates = SkyPlate.placed(of: scene, locale: locale, typeSize: size)
                    let needed = SkyPlate.width(for: plates.map(\.frame), over: scene.drawing)
                    let fits = needed.map { $0 <= 335 } ?? false
                    XCTAssertEqual(height(id, true, size, locale, width: 335), fits ? 40 + room : 40, "\(id) \(size)")
                }
            }
        }
    }

    private func height(_ id: String, _ shown: Bool?, _ locale: Locale, width: CGFloat) -> CGFloat {
        height(id, shown, .large, locale, width: width)
    }

    /// One image with its name; no word of its plates, and nothing while the
    /// condition is not known.
    func testWhatVoiceOverReads() throws {
        for id in Self.ids {
            let title = try XCTUnwrap(SkyScene.load(id)).title(fr)
            let image = AccessibilityProbe.element(labelled: title, in: Page(id: id, shown: true).environment(\.locale, fr))
            XCTAssertEqual(image?.accessibilityTraits.contains(.image), true, id)
        }
        let title = try XCTUnwrap(SkyScene.load("invitation")).title(fr)
        for shown in [nil, false] as [Bool?] {
            let page = Page(id: "invitation", shown: shown).environment(\.locale, fr)
            XCTAssertNil(AccessibilityProbe.element(labelled: title, in: page), "\(String(describing: shown))")
        }
    }

    // MARK: The first screen of a small iPhone

    /// The longest name a contact can choose, 64 bytes: three title lines.
    private static let longName = "Maximilienne Alexandrina Montenegro de Albuquerque Cavalcanti II"

    /// The screen of a 375 × 667 iPhone, whose status bar is 20 pt high,
    /// whatever the simulator: under a taller bar, a window as much taller,
    /// from its first layout.
    private func small(_ root: some View, covered: CGFloat = 0) throws -> UIWindow {
        let probe = try window(Color.clear, width: 375, height: 667)
        let bar = probe.safeAreaInsets.top
        probe.isHidden = true
        let window = try window(root, width: 375, height: 667 + bar - 20, covered: covered)
        XCTAssertEqual(window.safeAreaInsets.top, bar)
        XCTAssertEqual(window.safeAreaInsets.bottom, 0)
        return window
    }

    /// Where an element ends on that iPhone.
    private func end(of element: NSObject, in window: UIWindow) -> CGFloat {
        element.accessibilityFrame.maxY - window.safeAreaInsets.top + 20
    }

    /// `covered`: what a keyboard takes of its foot as it opens.
    private func safetyCode(_ name: String, _ locale: Locale, known: KnownContact? = nil,
                            covered: CGFloat = 0) throws -> UIWindow {
        let d = FakeDevice()
        d.contactList = [Contact(fingerprint: contact, alias: nil, displayName: name, verified: false, inviteLine: .none)]
        let page = NavigationStack { SafetyCodeView(core: core(d), contact: contact, known: known, onMessage: {}) }
        return try small(page.environment(\.locale, locale), covered: covered)
    }

    private let code = Array(repeating: "12345", count: 12).joined(separator: ", ")

    /// The whole safety code is on the first screen; the scene is there when
    /// the name leaves it room, and gives way when it does not.
    func testTheSafetyCodeStaysOnTheFirstScreen() async throws {
        XCTAssertEqual(Self.longName.utf8.count, 64)
        _ = AccessibilityProbe.element(labelled: "", in: Text(verbatim: "on")) // switches accessibility on
        for locale in [en, fr] {
            let title = try XCTUnwrap(SkyScene.load("same-code")).title(locale)
            for (name, drawn) in [("Sam", true), ("Maximilienne de La Tour d’Auvergne", true), (Self.longName, false)] {
                for known in [nil, KnownContact(name: name, verified: false)] {
                    let small = try safetyCode(name, locale, known: known)
                    defer { small.isHidden = true }
                    let what = "\(name) \(locale.identifier) \(known == nil ? "read" : "known")"
                    try await until("\(what): the scene is \(drawn ? "missing" : "there")") {
                        AccessibilityProbe.find(self.code, in: small) != nil
                            && (AccessibilityProbe.find(title, in: small) != nil) == drawn
                    }
                    let grid = try XCTUnwrap(AccessibilityProbe.find(code, in: small))
                    XCTAssertLessThanOrEqual(end(of: grid, in: small), 667, what)
                }
            }
        }
    }

    /// The list and the conversation know the name: the page opens as it
    /// stays, with the scene or without it.
    func testTheSafetyCodeOpensWhereItStays() async throws {
        _ = AccessibilityProbe.element(labelled: "", in: Text(verbatim: "on"))
        let above = "Read the numbers aloud, in person or on a call you trust. If they match, nobody sits between you."
        for name in ["Sam", Self.longName] {
            let small = try safetyCode(name, en, known: KnownContact(name: name, verified: false))
            defer { small.isHidden = true }
            var places: [String: Set<CGFloat>] = [:]
            var loaded = 0
            try await until("the page is not drawn") {
                for text in [above, "The numbers match"] {
                    guard let found = AccessibilityProbe.find(text, in: small) else { continue }
                    places[text, default: []].insert(found.accessibilityFrame.minY.rounded())
                }
                if AccessibilityProbe.find(self.code, in: small) != nil { loaded += 1 }
                return loaded > 10
            }
            XCTAssertEqual(places.count, 2)
            for (text, seen) in places { XCTAssertEqual(seen.count, 1, "\(name): \(text) moves: \(seen.sorted())") }
        }
    }

    /// The keyboard of the alias covers part of the screen: the scene neither
    /// leaves for it nor comes back when it goes.
    func testTheKeyboardDoesNotMoveTheScene() async throws {
        _ = AccessibilityProbe.element(labelled: "", in: Text(verbatim: "on"))
        let title = try XCTUnwrap(SkyScene.load("same-code")).title(en)
        let small = try safetyCode("Sam", en, known: KnownContact(name: "Sam", verified: false))
        defer { small.isHidden = true }
        try await until("the page is not drawn") {
            AccessibilityProbe.find(self.code, in: small) != nil && AccessibilityProbe.find(title, in: small) != nil
        }
        small.rootViewController?.additionalSafeAreaInsets.bottom = 300
        for _ in 0..<10 {
            small.layoutIfNeeded()
            try await Task.sleep(for: .seconds(0.05))
            XCTAssertNotNil(AccessibilityProbe.find(title, in: small), "it leaves")
        }
    }

    /// A page that opens while the keyboard of the add sheet is still up: once
    /// it goes, the page has room for the scene, and nothing moves.
    func testAPageOpenedAboveTheKeyboardStaysAsItIs() async throws {
        _ = AccessibilityProbe.element(labelled: "", in: Text(verbatim: "on"))
        let title = try XCTUnwrap(SkyScene.load("same-code")).title(en)
        let small = try safetyCode("Sam", en, known: KnownContact(name: "Sam", verified: false), covered: 300)
        defer { small.isHidden = true }
        try await until("the page is not drawn") { AccessibilityProbe.find(self.code, in: small) != nil }
        XCTAssertNil(AccessibilityProbe.find(title, in: small), "no room for it")
        let place = AccessibilityProbe.find(code, in: small)?.accessibilityFrame.minY
        // The keyboard takes longer than this to go.
        try await Task.sleep(for: .seconds(0.2))
        small.rootViewController?.additionalSafeAreaInsets.bottom = 0
        for _ in 0..<10 {
            small.layoutIfNeeded()
            try await Task.sleep(for: .seconds(0.05))
            XCTAssertNil(AccessibilityProbe.find(title, in: small), "it comes in")
            XCTAssertEqual(AccessibilityProbe.find(code, in: small)?.accessibilityFrame.minY, place)
        }
    }

    /// A contact may have no name: read, the page says so in words and draws
    /// its scene, instead of keeping its room empty for good.
    func testAContactWithoutANameHasItsScene() async throws {
        _ = AccessibilityProbe.element(labelled: "", in: Text(verbatim: "on"))
        for (locale, heading) in [(en, "Compare with this contact"), (fr, "Compare avec ce contact")] {
            let title = try XCTUnwrap(SkyScene.load("same-code")).title(locale)
            for known in [nil, KnownContact(name: "", verified: false)] {
                let small = try safetyCode("", locale, known: known)
                defer { small.isHidden = true }
                try await until("\(locale.identifier): its room stays empty") {
                    AccessibilityProbe.find(title, in: small) != nil && AccessibilityProbe.find(heading, in: small) != nil
                }
            }
        }
    }

    /// Add closes the keyboard at once, so that the contact's page opens on
    /// the whole screen.
    func testAddClosesTheKeyboard() async throws {
        _ = AccessibilityProbe.element(labelled: "", in: Text(verbatim: "on"))
        let d = FakeDevice()
        d.addDelay = 1
        let card = try tempDevice("Bob").contactCard(displayName: "Bob")
        let sheet = try hosted(AddContactView(core: core(d), link: card, onDone: {}))
        defer { sheet.isHidden = true }
        try await until("no alias field") { self.field(in: sheet) != nil }
        let field = try XCTUnwrap(field(in: sheet))
        XCTAssertTrue(field.becomeFirstResponder())
        try await until("no Add") { AccessibilityProbe.find("Add", in: sheet) != nil }
        XCTAssertEqual(AccessibilityProbe.find("Add", in: sheet)?.accessibilityActivate(), true)
        for _ in 0..<10 where field.isFirstResponder { try await Task.sleep(for: .seconds(0.05)) }
        XCTAssertNotNil(field.window, "still on the sheet: the add runs")
        XCTAssertFalse(field.isFirstResponder)
    }

    private func field(in view: UIView) -> UITextField? {
        if let field = view as? UITextField { return field }
        for child in view.subviews { if let hit = field(in: child) { return hit } }
        return nil
    }

    /// The first element with this identifier.
    private func element(_ id: String, in o: NSObject) -> NSObject? {
        let read = #selector(getter: UIAccessibilityIdentification.accessibilityIdentifier)
        if o.responds(to: read), o.value(forKey: "accessibilityIdentifier") as? String == id { return o }
        let count = o.accessibilityElementCount()
        if count != NSNotFound {
            for i in 0..<count {
                if let child = o.accessibilityElement(at: i) as? NSObject, let hit = element(id, in: child) { return hit }
            }
        }
        for view in (o as? UIView)?.subviews ?? [] { if let hit = element(id, in: view) { return hit } }
        return nil
    }

    /// The first switch of Notifications and of Media is above the tab bar.
    func testTheFirstSwitchStaysOnTheFirstScreen() async throws {
        _ = AccessibilityProbe.element(labelled: "", in: Text(verbatim: "on"))
        let d = FakeDevice()
        let push = PushToken()
        push.info = ["BarkingRelayHost": "relay.local"]
        push.authorization = { .authorized }
        let media = MediaSettingsModel(core: core(d))
        await media.load()
        let pages = [("wake-up", "notifications.instant", AnyView(NotificationsView(core: core(d), push: push))),
                     ("media-direct", "media.use", AnyView(MediaSettingsView(core: core(d), model: media)))]
        for locale in [en, fr] {
            for (id, toggle, page) in pages {
                let small = try small(NavigationStack { page }.environment(\.locale, locale))
                defer { small.isHidden = true }
                let title = try XCTUnwrap(SkyScene.load(id)).title(locale)
                try await until("\(id) is not drawn") {
                    AccessibilityProbe.find(title, in: small) != nil && self.element(toggle, in: small) != nil
                }
                // The tab bar of iOS 26 and its margin take 83 pt at most.
                let found = try XCTUnwrap(element(toggle, in: small))
                XCTAssertGreaterThan(found.accessibilityFrame.height, 0)
                XCTAssertLessThanOrEqual(end(of: found, in: small), 667 - 83, "\(toggle) \(locale.identifier)")
            }
        }
    }

    // MARK: What the screen that opens the page knows

    /// Opens what a control leads to, the way VoiceOver does, once the core
    /// answers no more: only what is handed over can then draw the scene.
    private func open(_ control: @escaping () -> NSObject?, after silence: () -> Void) async throws {
        try await until("no control") { control() != nil }
        silence()
        XCTAssertEqual(control()?.accessibilityActivate(), true)
    }

    private func starting(_ label: String, in o: NSObject) -> NSObject? {
        if o.isAccessibilityElement, o.accessibilityLabel?.hasPrefix(label) == true { return o }
        let count = o.accessibilityElementCount()
        if count != NSNotFound {
            for i in 0..<count {
                if let child = o.accessibilityElement(at: i) as? NSObject, let hit = starting(label, in: child) { return hit }
            }
        }
        for view in (o as? UIView)?.subviews ?? [] { if let hit = starting(label, in: view) { return hit } }
        return nil
    }

    private func hosted(_ view: some View) throws -> UIWindow {
        try window(view.environment(AppRouter(start: .onboarding)).environment(\.locale, en), width: 390, height: 844)
    }

    private func expectScene(_ id: String, in window: UIWindow, line: UInt = #line) async throws {
        let title = try XCTUnwrap(SkyScene.load(id)).title(en)
        try await until("\(id): the page was told nothing", line: line) { AccessibilityProbe.find(title, in: window) != nil }
    }

    private func maya() -> FakeDevice {
        let d = FakeDevice()
        d.contactList = [Contact(fingerprint: contact, alias: nil, displayName: "Maya", verified: false, inviteLine: .none)]
        return d
    }

    private func lea() -> FakeDevice {
        let d = FakeDevice()
        d.requestList = [ContactRequestInfo(fingerprint: contact, displayName: "Léa", firstSeen: 1_000, lastSeen: 2_000,
                                            inviteCount: 1, pendingMessages: 0, hidden: false, unseen: false, nameClash: false)]
        return d
    }

    func testContactsHandsOverTheContact() async throws {
        _ = AccessibilityProbe.element(labelled: "", in: Text(verbatim: "on"))
        let d = maya()
        let list = try hosted(ContactsView(core: core(d)))
        defer { list.isHidden = true }
        try await open({ self.starting("Maya", in: list) }) { d.contactsError = NSError(domain: "test", code: 1) }
        try await expectScene("same-code", in: list)
    }

    func testContactsHandsOverTheRequest() async throws {
        _ = AccessibilityProbe.element(labelled: "", in: Text(verbatim: "on"))
        let d = lea()
        let list = try hosted(ContactsView(core: core(d)))
        defer { list.isHidden = true }
        try await open({ self.element("contacts.invitations", in: list) }) {}
        try await open({ self.element("invitations.row.zab2-2cc", in: list) }) { d.requestsError = .NotFound }
        try await expectScene("invitation", in: list)
    }

    func testChatsHandsOverTheRequest() async throws {
        startWithoutPhrase()
        _ = AccessibilityProbe.element(labelled: "", in: Text(verbatim: "on"))
        let d = lea()
        let core = core(d)
        let list = try hosted(ChatsView(core: core).environment(RemovalWatch(core: core))
            .environment(DevicesModel(core: core)))
        defer { list.isHidden = true }
        try await open({ self.element("chats.request.zab2-2cc", in: list) }) { d.requestsError = .NotFound }
        try await expectScene("invitation", in: list)
    }

    /// By its title, and by "Verify now".
    func testTheConversationHandsOverTheContact() async throws {
        _ = AccessibilityProbe.element(labelled: "", in: Text(verbatim: "on"))
        for way in ["header", "Verify now"] {
            let d = maya()
            let chat = try hosted(NavigationStack { ConversationView(core: core(d), contact: contact) })
            defer { chat.isHidden = true }
            let control = { way == "header" ? self.element("conversation.header", in: chat) : self.starting(way, in: chat) }
            // Its banner says that the contact was read.
            try await until("the contact is not read") { self.starting("Verify now", in: chat) != nil }
            try await open(control) { d.contactsError = NSError(domain: "test", code: 1) }
            let title = try XCTUnwrap(SkyScene.load("same-code")).title(en)
            try await until("\(way): the page was told nothing") {
                chat.windowScene?.windows.contains { AccessibilityProbe.find(title, in: $0) != nil } == true
            }
        }
    }

    // MARK: Once per opening

    private func window(_ root: some View, width: CGFloat = 335, height: CGFloat = 132,
                        covered: CGFloat = 0) throws -> UIWindow {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let window = UIWindow(windowScene: try XCTUnwrap(scenes.first))
        window.frame = CGRect(x: 0, y: 0, width: width, height: height)
        window.rootViewController = UIHostingController(rootView: root.environment(\.scenePhase, .active))
        window.rootViewController?.additionalSafeAreaInsets.bottom = covered
        window.makeKeyAndVisible()
        window.layoutIfNeeded()
        return window
    }

    /// The page with its scene at a time of its story.
    private func picture(_ id: String, _ time: TimeInterval) throws -> UIWindow {
        let scene = try XCTUnwrap(SkyScene.load(id))
        let plates = SkyPlate.placed(of: scene, locale: en, typeSize: .large)
        return try window(VStack(spacing: 0) {
            SkyPicture(drawing: scene.drawing, time: time, play: .once, plates: plates).padding(.bottom, Space.s4)
            Text(verbatim: "under it").frame(height: 40)
        }.ignoresSafeArea())
    }

    private func look(_ window: UIWindow, _ first: UIWindow, _ last: UIWindow) throws -> ScreenLook {
        let now = try XCTUnwrap(ScreenPixels(window))
        return ScreenLook(now, first: try XCTUnwrap(ScreenPixels(first)), last: try XCTUnwrap(ScreenPixels(last)))
    }

    private func until(_ failure: String, file: StaticString = #filePath, line: UInt = #line, _ condition: () throws -> Bool) async throws {
        let deadline = Date().addingTimeInterval(30)
        while try !condition() {
            if Date() > deadline { return XCTFail(failure, file: file, line: line) }
            try await Task.sleep(for: .seconds(0.05))
        }
    }

    func testTheSecondVisitShowsTheStill() async throws {
        try XCTSkipIf(UIAccessibility.isReduceMotionEnabled || ProcessInfo.processInfo.isLowPowerModeEnabled)
        let id = "contacts-copy"
        let memory = DataSceneMemory()
        let (first, last) = (try picture(id, 0), try picture(id, .infinity))
        let visit = try window(Page(id: id, shown: true, memory: memory).environment(\.locale, en).ignoresSafeArea())
        defer { for window in [first, last, visit] { window.isHidden = true } }
        try await until("the story does not begin") { memory.hasTold(id) }
        try await until("it does not end on its still") { try self.look(visit, first, last).answer == .last }

        let again = try window(Page(id: id, shown: true, memory: memory).environment(\.locale, en).ignoresSafeArea())
        defer { again.isHidden = true }
        try await until("the second visit is not drawn") {
            let now = try self.look(again, first, last)
            XCTAssertNotEqual(now.answer, .first, "it plays again: \(now)")
            return now.answer == .last
        }
        for _ in 0..<10 {
            let now = try look(again, first, last)
            XCTAssertEqual(now.answer, .last, "it moves: \(now)")
            try await Task.sleep(for: .seconds(0.05))
        }
        XCTAssertFalse(memory.hasTold("wake-up"), "each scene has its own story")
        XCTAssertFalse(DataSceneMemory().hasTold(id), "a new opening tells it again")
    }

    /// At a large text size a scene whose labels do not fit is not drawn:
    /// its story is still to tell, at a size where it fits.
    func testASceneThatDoesNotFitIsNotTold() async throws {
        try XCTSkipIf(UIAccessibility.isReduceMotionEnabled || ProcessInfo.processInfo.isLowPowerModeEnabled)
        let id = "contacts-copy"
        XCTAssertEqual(height(id, true, .xxxLarge, en, width: 335), 40, "it fits: another scene is needed here")
        let memory = DataSceneMemory()
        let page = Page(id: id, shown: true, memory: memory).environment(\.locale, en)
        let large = try window(page.dynamicTypeSize(.xxxLarge))
        defer { large.isHidden = true }
        for _ in 0..<10 {
            try await Task.sleep(for: .seconds(0.05))
            XCTAssertFalse(memory.hasTold(id), "never drawn, and told")
        }
        let usual = try window(page)
        defer { usual.isHidden = true }
        try await until("its story does not begin") { memory.hasTold(id) }
    }

    /// Under the lock's cover nobody sees a scene: its story waits.
    func testAStoryWaitsForTheLock() async throws {
        try XCTSkipIf(UIAccessibility.isReduceMotionEnabled || ProcessInfo.processInfo.isLowPowerModeEnabled)
        let suite = "barking.tests.data-scene"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        defaults.set(true, forKey: "barking.lock.enabled")
        let lock = LockController(lock: AppLock(defaults: defaults), owner: { _ in false })
        XCTAssertTrue(lock.covered)
        let memory = DataSceneMemory()
        let page = try window(Page(id: "invitation", shown: true, memory: memory).environment(lock).environment(\.locale, en))
        defer { page.isHidden = true }
        for _ in 0..<10 {
            try await Task.sleep(for: .seconds(0.05))
            XCTAssertFalse(memory.hasTold("invitation"), "told behind the cover")
        }
        lock.unlock()
        lock.phaseChanged(to: .active)
        XCTAssertFalse(lock.covered)
        try await until("its story does not begin") { memory.hasTold("invitation") }
    }

    // MARK: Nothing jumps

    @Observable @MainActor final class Condition {
        var shown: Bool?
        init(_ shown: Bool?) { self.shown = shown }
    }

    /// A screen: something above, the scene, then a mark far enough down to
    /// have to scroll to it.
    private struct Screen: View {
        let condition: Condition
        let memory: DataSceneMemory
        var body: some View {
            ScrollView {
                VStack(spacing: 0) {
                    Color.clear.frame(height: 60)
                    DataScene("invitation", shown: condition.shown, memory: memory)
                    Color.clear.frame(height: 500)
                    Text(verbatim: "mark").frame(height: 40)
                    Color.clear.frame(height: 900)
                }
            }
        }
    }

    private func scrollView(in view: UIView) -> UIScrollView? {
        view as? UIScrollView ?? view.subviews.lazy.compactMap { self.scrollView(in: $0) }.first
    }

    /// Where the mark is, once the screen is laid out.
    private func placed(in window: UIWindow, line: UInt = #line) async throws -> CGFloat {
        try await until("the screen is not drawn", line: line) { AccessibilityProbe.find("mark", in: window) != nil }
        return try top(of: "mark", in: window)
    }

    private func top(of label: String, in window: UIWindow) throws -> CGFloat {
        try XCTUnwrap(AccessibilityProbe.find(label, in: window), label).accessibilityFrame.minY
    }

    /// Known late: the story begins where the room was kept, and not before.
    func testAConditionKnownLateMovesNothing() async throws {
        _ = AccessibilityProbe.element(labelled: "", in: Text(verbatim: "on")) // switches accessibility on
        let (condition, memory) = (Condition(nil), DataSceneMemory())
        let screen = try window(Screen(condition: condition, memory: memory).environment(\.locale, en).ignoresSafeArea(), height: 700)
        defer { screen.isHidden = true }
        let title = try XCTUnwrap(SkyScene.load("invitation")).title(en)
        let before = try await placed(in: screen)
        XCTAssertNil(AccessibilityProbe.find(title, in: screen))
        XCTAssertFalse(memory.hasTold("invitation"), "a story told behind a blank")
        condition.shown = true
        try await until("it is not drawn") { AccessibilityProbe.find(title, in: screen) != nil }
        XCTAssertEqual(try top(of: "mark", in: screen), before, accuracy: 0.5)
        if !UIAccessibility.isReduceMotionEnabled, !ProcessInfo.processInfo.isLowPowerModeEnabled {
            try await until("its story does not begin") { memory.hasTold("invitation") }
        }
    }

    /// Accept is far below the scene: when the answer is a warning, the scene
    /// goes and what the finger is on stays there.
    func testAScenePastTheTopGoesWithoutAJump() async throws {
        _ = AccessibilityProbe.element(labelled: "", in: Text(verbatim: "on"))
        let condition = Condition(true)
        let screen = try window(Screen(condition: condition, memory: DataSceneMemory()).environment(\.locale, en).ignoresSafeArea(), height: 500)
        defer { screen.isHidden = true }
        _ = try await placed(in: screen)
        let scroll = try XCTUnwrap(scrollView(in: screen))
        scroll.setContentOffset(CGPoint(x: 0, y: 400), animated: false)
        try await until("it does not scroll") { try self.top(of: "mark", in: screen) < 400 }
        let (before, tall) = (try top(of: "mark", in: screen), scroll.contentSize.height)
        condition.shown = false
        try await until("the scene stays") { scroll.contentSize.height < tall }
        try await until("what is under it jumps") { abs(try self.top(of: "mark", in: screen) - before) < 0.5 }
        XCTAssertEqual(scroll.contentSize.height, tall - 23 * DotSky.pitch - Space.s4, accuracy: 0.5)
    }

    /// Gone, a scene does not come back under the person's eyes: it would
    /// push the screen down. The next visit has it.
    func testASceneDoesNotComeBackDuringAVisit() async throws {
        _ = AccessibilityProbe.element(labelled: "", in: Text(verbatim: "on"))
        let condition = Condition(false)
        let screen = try window(Screen(condition: condition, memory: DataSceneMemory()).environment(\.locale, en).ignoresSafeArea(), height: 700)
        defer { screen.isHidden = true }
        let before = try await placed(in: screen)
        condition.shown = true
        for _ in 0..<10 {
            try await Task.sleep(for: .seconds(0.05))
            XCTAssertEqual(try top(of: "mark", in: screen), before, accuracy: 0.5)
        }
    }
}
