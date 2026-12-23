import SwiftUI
import UIKit
import XCTest
@testable import Barking
@testable import BarkingKit

/// Linking a device, seen from each phone, then what a recovery shows: where
/// one stands, on which phone to act, and what came back.
@MainActor
final class TransferTests: XCTestCase {
    private let en = Locale(identifier: "en_US")
    private let fr = Locale(identifier: "fr_FR")

    private func core(_ device: FakeDevice = FakeDevice()) -> CoreService {
        CoreService(device: device, runner: DirectRunner())
    }

    private func oldDevice(owner: Bool = true, readable: Bool = true) -> LinkModel {
        LinkModel(core: core(), inspect: { _ in
            if readable { return "iPad" }
            throw BarkingError.LinkRefused(reason: .unreadable)
        }, owner: { _ in owner })
    }

    private func newDevice(_ device: FakeDevice = FakeDevice(), refused: Bool = false) -> NewDeviceLinkModel {
        let core = core(device)
        return NewDeviceLinkModel(begin: { _, _ in
            if refused { throw BarkingError.LinkRefused(reason: .expired) }
            return (core, Data([1]))
        }, reset: {}, defaults: UserDefaults(suiteName: "test.\(UUID())")!)
    }

    /// The view once it can be read: the first one of a run takes longer.
    private func shown(_ view: some View) -> UIView {
        let screen = AccessibilityProbe.host(view)
        let deadline = Date().addingTimeInterval(5)
        while labels(screen).allSatisfy(\.isEmpty), Date() < deadline {
            RunLoop.main.run(until: Date().addingTimeInterval(0.05))
        }
        return screen
    }

    // MARK: Where one stands

    /// The phone that shows the first code: its code, the code it scanned,
    /// the file it made.
    func testTheStopsOfTheOldDevice() async {
        let m = oldDevice()
        XCTAssertNil(m.stop)
        await m.start()
        XCTAssertEqual(m.stop, 0)
        await m.scannedRequest(Data([1]))
        XCTAssertEqual(m.stop, 1)
        await m.accept(history: true)
        XCTAssertEqual(m.stop, 2)
        m.cleanup()

        let unread = oldDevice(readable: false)
        await unread.start()
        await unread.scannedRequest(Data([1]))
        XCTAssertNil(unread.stop, "refused")
        let cancelled = oldDevice(owner: false)
        await cancelled.start()
        XCTAssertNil(cancelled.stop)
    }

    /// The new phone: the code to scan, the code it made, the file it opened.
    /// Resumed, it waits where it was: it cannot know what the other did.
    func testTheStopsOfTheNewDevice() async {
        let m = newDevice()
        XCTAssertEqual(m.stop, 0)
        await m.scannedOffer(Data([9]))
        XCTAssertEqual(m.stop, 1)
        await m.received(package: Data([1]))
        XCTAssertEqual(m.stop, 2)

        XCTAssertEqual(NewDeviceLinkModel(resume: core(), reset: {}).stop, 1)
        let refused = newDevice(refused: true)
        await refused.scannedOffer(Data([9]))
        XCTAssertNil(refused.stop)
    }

    func testTheTrackOfALink() {
        for (locale, words) in [(en, ["1st code", "2nd code", "file"]), (fr, ["1er code", "2e code", "fichier"])] {
            for (i, word) in words.enumerated() {
                let label = locale == fr ? "Étape \(i + 1) sur 3\u{a0}: \(word)" : "Step \(i + 1) of 3: \(word)"
                XCTAssertNotNil(AccessibilityProbe.find(label, in: shown(Track.link(i).environment(\.locale, locale))), label)
            }
        }
    }

    // MARK: On which phone

    private func host(_ m: LinkModel, _ locale: Locale) -> UIView {
        shown(LinkNewDeviceView(model: m, onDone: {}).environment(\.locale, locale))
    }

    private func host(_ m: NewDeviceLinkModel, _ locale: Locale) -> UIView {
        shown(NavigationStack { LinkFromExistingView(model: m) }
            .environment(AppRouter(start: .onboarding)).environment(\.locale, locale))
    }

    /// Every label on the screen, in order.
    private func labels(_ o: NSObject) -> [String] {
        if o.isAccessibilityElement { return [o.accessibilityLabel ?? ""] }
        var found: [String] = []
        let count = o.accessibilityElementCount()
        if count != NSNotFound {
            for i in 0..<count {
                if let child = o.accessibilityElement(at: i) as? NSObject { found += labels(child) }
            }
        }
        if found.isEmpty, let v = o as? UIView { for s in v.subviews { found += labels(s) } }
        return found
    }

    /// The headings of the instructions, in order.
    private func headings(_ o: NSObject, _ locale: Locale) -> [String] {
        let known = locale == fr ? ["Sur cet appareil", "Sur ton autre appareil", "Puis sur le nouvel appareil"]
            : ["On this device", "On your other device", "Then on the new device"]
        return labels(o).compactMap { label in known.first { label.hasPrefix($0) } }
    }

    /// Each phone speaks from its own point of view, and `second-device` is
    /// never drawn beside a code.
    func testEachInstructionSaysOnWhichPhone() async throws {
        let scene = try XCTUnwrap(SkyScene.load("second-device"))
        for locale in [en, fr] {
            let here = locale == fr ? "Sur cet appareil" : "On this device"
            let there = locale == fr ? "Sur ton autre appareil" : "On your other device"
            let then = locale == fr ? "Puis sur le nouvel appareil" : "Then on the new device"
            let title = scene.title(locale)

            let old = oldDevice()
            await old.start()
            var screen = host(old, locale)
            XCTAssertEqual(headings(screen, locale), [there, here])
            XCTAssertNil(AccessibilityProbe.find(title, in: screen), "beside a code")
            await old.scannedRequest(Data([1]))
            await old.accept(history: true)
            screen = host(old, locale)
            XCTAssertEqual(headings(screen, locale), [here, then])
            XCTAssertNotNil(AccessibilityProbe.find(title, in: screen), "no scene with the file")
            old.cleanup()

            let new = newDevice()
            screen = host(new, locale)
            XCTAssertEqual(headings(screen, locale), [there, here])
            XCTAssertNotNil(AccessibilityProbe.find(title, in: screen), "no scene at the first scan")
            await new.scannedOffer(Data([9]))
            screen = host(new, locale)
            XCTAssertEqual(headings(screen, locale), [there])
            XCTAssertNil(AccessibilityProbe.find(title, in: screen), "beside a code")
            screen = host(NewDeviceLinkModel(resume: core(), reset: {}), locale)
            XCTAssertEqual(headings(screen, locale), [here])
        }
    }

    // MARK: Linked

    private func contact() -> Contact {
        Contact(fingerprint: "b", alias: nil, displayName: "Bob", verified: false, inviteLine: .none)
    }

    private func texts(_ facts: ReadyFacts?) -> [String] {
        facts?.lines(bundle: .strings(for: en), locale: en).map(\.text) ?? []
    }

    /// The last page says what this phone holds. The file does not say
    /// whether the history was chosen: without a message, not a word of it.
    func testTheLinkedPageSaysOnlyWhatCame() async {
        let device = FakeDevice()
        let alone = newDevice(device)
        await alone.scannedOffer(Data([9]))
        XCTAssertNil(alone.facts)
        await alone.received(package: Data([1]))
        XCTAssertEqual(texts(alone.facts), ["Linked to your identity"])

        device.contactList = [contact()]
        let contacts = newDevice(device)
        await contacts.scannedOffer(Data([9]))
        await contacts.received(package: Data([1]))
        XCTAssertEqual(texts(contacts.facts), ["Linked to your identity", "Your contacts are here"])

        device.messageList = ["b": [Message(id: 7, outgoing: true, body: "hi", at: 1, delivery: .state(.notDelivered))]]
        let all = newDevice(device)
        await all.scannedOffer(Data([9]))
        await all.received(package: Data([1]))
        XCTAssertEqual(texts(all.facts),
                       ["Linked to your identity", "Your contacts are here", "Messages from your other device are here"])
        XCTAssertEqual(all.facts?.showsBlanche, true)
    }

    /// Runs the screen until `label` is on it.
    private func wait(for label: String, in screen: UIView) -> NSObject? {
        let deadline = Date().addingTimeInterval(5)
        while Date() < deadline {
            if let found = AccessibilityProbe.find(label, in: screen) { return found }
            RunLoop.main.run(until: Date().addingTimeInterval(0.05))
        }
        return nil
    }

    /// The file opened with the screen in front: the app opens from a button
    /// of the page, not before; a second file opened there changes nothing.
    func testALinkedDeviceEndsOnTheReadyPage() async throws {
        let router = AppRouter(start: .onboarding)
        let device = FakeDevice()
        let m = newDevice(device)
        await m.scannedOffer(Data([9]))
        let screen = shown(NavigationStack { LinkFromExistingView(model: m) }
            .environment(router).environment(\.locale, en))
        XCTAssertNotNil(AccessibilityProbe.find("Waiting for your other device", in: screen))
        await m.received(package: Data([1]))
        device.contactList = [contact()]
        await m.received(package: Data([2]))
        XCTAssertEqual(m.state, .done)
        XCTAssertEqual(texts(m.facts), ["Linked to your identity"], "a second file was taken")
        for text in ["Your identity is ready", "Linked to your identity", "Add a contact"] {
            XCTAssertNotNil(wait(for: text, in: screen), text)
        }
        guard case .onboarding = router.state else { return XCTFail("the app opened before a button") }
    }

    /// The page's two buttons open the app on the linked identity, the first
    /// one on the add sheet; iOS asks about notifications last.
    func testTheButtonsOfTheLinkedPageOpenTheApp() async throws {
        for (button, expected) in [("Add a contact", ["ready", "add", "notify-after-sheet"]), ("Later", ["ready", "notify"])] {
            var events: [String] = []
            var opened: CoreService?
            let exits = OnboardingModel.RestoreExits(
                becomeReady: { events.append("ready"); opened = $0 },
                requestAddContact: { events.append("add") },
                askNotifications: { _ in events.append("notify") },
                askNotificationsAfterSheet: { _ in events.append("notify-after-sheet") })
            let m = newDevice()
            await m.scannedOffer(Data([9]))
            await m.received(package: Data([1]))
            let screen = shown(NavigationStack { LinkFromExistingView(model: m, exits: exits) }
                .environment(AppRouter(start: .onboarding)).environment(\.locale, en))
            _ = try XCTUnwrap(wait(for: button, in: screen)).accessibilityActivate()
            XCTAssertEqual(events, expected, button)
            XCTAssertTrue(opened === m.core, button)
        }
    }

    /// The same with the app's own effects. "Later" is left out: it brings
    /// up the system's question.
    func testAddAContactOpensTheAppAfterALink() async throws {
        let router = AppRouter(start: .onboarding)
        let m = newDevice()
        await m.scannedOffer(Data([9]))
        await m.received(package: Data([1]))
        let screen = shown(NavigationStack { LinkFromExistingView(model: m) }
            .environment(router).environment(\.locale, en))
        _ = try XCTUnwrap(wait(for: "Add a contact", in: screen)).accessibilityActivate()
        guard case .ready(let core) = router.state else { return XCTFail("the app did not open") }
        XCTAssertTrue(core === m.core)
        XCTAssertTrue(router.pendingAddContact)
    }

    // MARK: Recovery

    func testTheMarksCountTheValidWords() {
        let list: Set<String> = ["zoo", "abandon"]
        let empty = Array(repeating: "", count: 24)
        XCTAssertEqual(OnboardingModel.validWords(empty, in: list), 0)
        let nine = Array(repeating: "zoo", count: 8) + [" Abandon "] + Array(repeating: "", count: 15)
        XCTAssertEqual(OnboardingModel.validWords(nine, in: list), 9)
        XCTAssertEqual(OnboardingModel.validWords(Array(repeating: "zoo", count: 24), in: list), 24)
        XCTAssertEqual(OnboardingModel.validWords(["zoo", "zzzz"] + Array(repeating: "", count: 22), in: list), 1)

        for valid in [0, 9, 24] {
            let dots = WordMarks.dots(valid: valid)
            XCTAssertEqual(dots.count, 24 * 4)
            XCTAssertEqual(dots.filter { $0.kind == .route }.count, valid * 4)
            XCTAssertEqual(Set(dots.map { [$0.x, $0.y] }).count, dots.count)
        }
    }

    /// The button says the count; the marks are not read.
    func testTheMarksAreSilent() {
        // Beside a text, so that the screen is known to have been read. A mark
        // read without a name would be an empty label.
        XCTAssertEqual(labels(shown(VStack { Text(verbatim: "here"); WordMarks(valid: 9) })), ["here"])
        let m = OnboardingModel(defaults: UserDefaults(suiteName: "test.\(UUID())")!)
        m.recoveryWords = Array(repeating: "zoo", count: 9) + ["zzzz"] + Array(repeating: "", count: 14)
        let screen = shown(NavigationStack { RecoverView(model: m) { _ in } }.environment(\.locale, en))
        for text in ["Recover (9/24)", "Your identity comes back", "Your contacts too, if you had turned on their backup",
                     "Your message history does not come back"] {
            XCTAssertNotNil(AccessibilityProbe.find(text, in: screen), text)
        }
    }

    // MARK: The result

    /// Contacts coming back are drawn only once some have.
    func testThePictureOfAResult() throws {
        let pictures: [(RestoreState, RestoreResultView.Picture)] = [
            (.searching, .blanche(.attentive)), (.found(3), .contactsBack), (.found(0), .blanche(.sitting)),
            (.noBackup, .blanche(.sitting)), (.unreachable, .blanche(.worried)), (.unreadable, .blanche(.worried)),
            (.locked, .blanche(.worried)),
        ]
        let title = try XCTUnwrap(SkyScene.load("contacts-back")).title(en)
        for (state, picture) in pictures {
            XCTAssertEqual(RestoreResultView.picture(for: state), picture, "\(state)")
            let screen = shown(NavigationStack { RestoreResultView(state: state) { _ in } }
                .environment(\.locale, en))
            XCTAssertEqual(AccessibilityProbe.find(title, in: screen) != nil, state == .found(3), "\(state)")
            let message = RestoreResultView.message(for: state, bundle: .strings(for: en), locale: en)
            XCTAssertNotNil(AccessibilityProbe.find(message, in: screen), message)
        }
    }
}
