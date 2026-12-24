import LocalAuthentication
import SwiftUI
import UIKit
import XCTest
@testable import Barking
@testable import BarkingKit

/// The steps of creating an identity: the track, the scene of a step, the
/// card preview, the lock, and the page that ends them.
@MainActor
final class CreationTests: XCTestCase {
    private let en = Locale(identifier: "en_US")
    private let fr = Locale(identifier: "fr_FR")
    /// Every text size below the accessibility ones.
    private let sizes: [DynamicTypeSize] = [.xSmall, .small, .medium, .large, .xLarge, .xxLarge, .xxxLarge]
    /// The narrowest iPhone, without the gutters of a screen.
    private let width: CGFloat = 375 - 2 * Space.gutter

    private func words(_ locale: Locale) -> [String] {
        locale == fr ? ["ton nom", "ta phrase", "contrôle", "verrou"] : ["your name", "your phrase", "check", "lock"]
    }

    private func height(_ view: some View, _ size: DynamicTypeSize = .large, _ locale: Locale? = nil) -> CGFloat {
        let shown = view.environment(\.locale, locale ?? en).dynamicTypeSize(size).frame(width: width)
        return UIHostingController(rootView: shown).sizeThatFits(in: CGSize(width: width, height: 5000)).height
    }

    // MARK: The track

    func testTheTrackIsOneElementThatSaysWhereOneStands() {
        for locale in [en, fr] {
            for (i, word) in words(locale).enumerated() {
                let label = locale == fr ? "Étape \(i + 1) sur 4\u{a0}: \(word)" : "Step \(i + 1) of 4: \(word)"
                for size in [DynamicTypeSize.large, .accessibility3] {
                    let track = Track.creation(i).environment(\.locale, locale).dynamicTypeSize(size)
                    XCTAssertNotNil(AccessibilityProbe.element(labelled: label, in: track), "\(label) at \(size)")
                    XCTAssertNil(AccessibilityProbe.element(labelled: word, in: track), "\(word) is read twice")
                }
            }
        }
    }

    /// 48 pt whatever the text size; at the accessibility sizes, only words.
    func testTheTrackIsAsHighAtEverySize() {
        for size in sizes { XCTAssertEqual(height(Track.creation(1), size), 48, "\(size)") }
        for size in [DynamicTypeSize.accessibility1, .accessibility5] {
            XCTAssertEqual(height(Track.creation(1), size), height(Eyebrow("step \(2) of \(4)"), size), "\(size)")
        }
    }

    /// The words hold side by side on the narrowest iPhone, each centred on
    /// its stop, or they are not all drawn.
    func testTheWordsOfTheTrackNeverMeet() throws {
        for locale in [en, fr] {
            for size in sizes {
                let widths = words(locale).map { SkyPlate.size(of: $0, typeSize: size).width }
                guard let centres = Track.centres(widths: widths, width: width) else {
                    XCTAssertEqual(size, .xxxLarge, "one word alone in \(locale.identifier) at \(size)")
                    continue
                }
                XCTAssertGreaterThanOrEqual(centres[0] - widths[0] / 2, 0)
                XCTAssertLessThanOrEqual(centres[3] + widths[3] / 2, width)
                for i in 1..<4 {
                    let gap = (centres[i] - widths[i] / 2) - (centres[i - 1] + widths[i - 1] / 2)
                    XCTAssertGreaterThanOrEqual(gap, Track.gap - 0.01, "\(locale.identifier) at \(size)")
                }
            }
        }
        XCTAssertNil(Track.centres(widths: [100, 100, 100, 100], width: 400))
    }

    /// The current stop is the largest; what is behind it is lit, what is
    /// ahead of it is dim.
    func testTheTrackIsLitUpToTheCurrentStop() {
        let columns = [5, 30, 55, 80]
        for current in columns.indices {
            let dots = Track.dots(columns: columns, current: current)
            let heights = columns.map { column in dots.filter { $0.x == column }.count }
            for (i, height) in heights.enumerated() { XCTAssertEqual(height, i == current ? 5 : 3) }
            XCTAssertEqual(Set(dots.filter { $0.kind == .received }.map(\.x)), Set(columns[current] - 2...columns[current] + 2))
            XCTAssertTrue(dots.filter { $0.x < columns[current] - 2 }.allSatisfy { $0.kind == .route })
            XCTAssertTrue(dots.filter { $0.x > columns[current] + 2 }.allSatisfy { $0.kind == .ahead })
            XCTAssertEqual(Set(dots.map { [$0.x, $0.y] }).count, dots.count, "two dots in a cell")
        }
    }

    /// A step put off is drawn like one to come, with the path to it; the
    /// place in the sequence does not change.
    func testASkippedStopIsDim() {
        let columns = [5, 30, 55, 80]
        let dots = Track.dots(columns: columns, current: 3, skipped: [2])
        let kinds = { (range: ClosedRange<Int>) in Set(dots.filter { range.contains($0.x) }.map(\.kind)) }
        XCTAssertEqual(kinds(4...31), [.route])
        XCTAssertEqual(kinds(32...56), [.ahead])
        XCTAssertEqual(kinds(57...77), [.route])
        XCTAssertEqual(kinds(78...82), [.received])
        let track = Track.creation(3, skipped: [2]).environment(\.locale, en)
        XCTAssertNotNil(AccessibilityProbe.element(labelled: "Step 4 of 4: lock", in: track))
    }

    // MARK: The scene of a step

    func testAStepShowsItsScene() throws {
        for id in ["first-key", "words-checked", "locked-key"] {
            let title = try XCTUnwrap(SkyScene.load(id)).title(en)
            let scene = StepScene(id).environment(\.locale, en)
            XCTAssertNotNil(AccessibilityProbe.element(labelled: title, in: scene.dynamicTypeSize(.large)), id)
            XCTAssertNil(AccessibilityProbe.element(labelled: title, in: scene.dynamicTypeSize(.accessibility1)), id)
        }
    }

    /// Above a title: the scene and its room, or neither.
    func testASceneThatIsNotDrawnLeavesNoGap() {
        XCTAssertEqual(height(StepScene("first-key")), 23 * DotSky.pitch + Space.s4)
        XCTAssertEqual(height(StepScene("first-key"), .xxxLarge), 0)
        XCTAssertEqual(height(StepScene("first-key"), .accessibility1), 0)
        XCTAssertEqual(height(StepScene("no-such-scene")), 0)
    }

    // MARK: The card

    func testTheCardFollowsWhatIsTyped() {
        let card = { (name: String, device: String) in ContactCardPreview(name: name, deviceName: device) }
        XCTAssertNotNil(AccessibilityProbe.element(labelled: "Léa Martin, iPhone", in: card(" Léa Martin ", "iPhone")))
        // Nothing invented: no "?" initial, no made-up name.
        XCTAssertNotNil(AccessibilityProbe.element(labelled: "iPhone", in: card("  ", "iPhone")))
        XCTAssertNil(AccessibilityProbe.element(labelled: "?", in: card("", "iPhone")))
    }

    /// A long name is cut, not wrapped: the card keeps its height, empty too.
    func testTheCardKeepsItsHeight() {
        let long = String(repeating: "Maximilienne ", count: 12)
        let usual = height(ContactCardPreview(name: "Léa", deviceName: "iPhone"))
        XCTAssertEqual(height(ContactCardPreview(name: long, deviceName: long)), usual)
        XCTAssertEqual(height(ContactCardPreview(name: "", deviceName: "")), usual)
    }

    // MARK: The phrase

    private func phraseModel() -> OnboardingModel {
        let model = OnboardingModel(defaults: UserDefaults(suiteName: "test.\(UUID())")!)
        model.phrase = (1...24).map { "word\($0)" }
        return model
    }

    /// In sight when the app is in front and nothing records; else no word is
    /// anywhere on the screen, for VoiceOver either.
    func testTheWordsAreHiddenAsBefore() {
        let model = phraseModel()
        for (phase, captured) in [(ScenePhase.active, false), (.active, true), (.inactive, false), (.background, false)] {
            let screen = NavigationStack { PhraseView(model: model) {} }
                .environment(\.locale, en)
                .environment(\.scenePhase, phase)
                .environment(\.isSceneCaptured, captured)
            let host = AccessibilityProbe.host(screen)
            let shown = phase == .active && !captured
            for i in [1, 2, 23, 24] {
                XCTAssertEqual(AccessibilityProbe.find("word\(i)", in: host) != nil, shown, "word\(i), \(phase), captured: \(captured)")
            }
            XCTAssertNotNil(AccessibilityProbe.find("I wrote the 24 words down", in: host))
        }
    }

    /// The check shows words of the phrase among its choices.
    func testTheCheckIsHiddenLikeTheWords() throws {
        let model = phraseModel()
        model.startQuiz()
        let choices = try XCTUnwrap(model.quiz).questions.flatMap(\.choices)
        for (phase, captured) in [(ScenePhase.active, false), (.active, true), (.inactive, false), (.background, false)] {
            let host = AccessibilityProbe.host(NavigationStack { PhraseConfirmView(model: model) {} }
                .environment(\.locale, en).environment(\.scenePhase, phase).environment(\.isSceneCaptured, captured))
            let shown = phase == .active && !captured
            for word in choices {
                XCTAssertEqual(AccessibilityProbe.find(word, in: host) != nil, shown, "\(word), \(phase), captured: \(captured)")
            }
            XCTAssertNotNil(AccessibilityProbe.find("Later", in: host))
        }
    }

    // MARK: The lock

    private func lockScreen(canProtect: Bool, keys: RootProtectionTests.FakeRootKeys = .init(),
                            onStart: @escaping () -> Void = {}, onDone: @escaping () async -> Void = {}) -> some View {
        keys.canProtect = canProtect
        let core = CoreService(device: FakeDevice(), runner: DirectRunner())
        let root = RootController(keys: keys)
        root.mayPrompt = { true }
        return NavigationStack { LockIdentityView(core: core, track: .creation(3), onStart: onStart, onDone: onDone) }
            .environment(root)
            .environment(\.locale, en)
    }

    /// A second tap while the next page is prepared: no second prompt, and no
    /// second page.
    func testADoubleTapLocksOnce() async throws {
        for canProtect in [true, false] {
            let keys = RootProtectionTests.FakeRootKeys()
            var done = 0, readsAtStart: [Int] = []
            var next: CheckedContinuation<Void, Never>?
            let started = expectation(description: "the next page is being prepared")
            started.assertForOverFulfill = false
            let host = AccessibilityProbe.host(lockScreen(canProtect: canProtect, keys: keys, onStart: {
                readsAtStart.append(keys.reads)
            }, onDone: {
                done += 1
                started.fulfill()
                await withCheckedContinuation { next = $0 }
            }))
            // The first screen of a run can take a while to answer the probe.
            let title = canProtect ? "Use the passcode" : "Continue"
            let deadline = Date().addingTimeInterval(10)
            while AccessibilityProbe.find(title, in: host) == nil, Date() < deadline {
                try await Task.sleep(for: .milliseconds(50))
            }
            let button = try XCTUnwrap(AccessibilityProbe.find(title, in: host))
            _ = button.accessibilityActivate()
            await fulfillment(of: [started], timeout: 5)
            _ = button.accessibilityActivate()
            // The second tap's own task has run once these have.
            for _ in 0..<20 { await Task.yield() }
            XCTAssertEqual(done, 1, "canProtect: \(canProtect)")
            XCTAssertEqual(readsAtStart, [0], "said once, before the prompt")
            XCTAssertEqual(keys.reads, canProtect ? 1 : 0)
            next?.resume()
        }
    }

    /// Without a passcode nothing gets locked: no picture of a lock.
    func testOnlyAPhoneThatCanLockShowsTheLock() throws {
        let title = try XCTUnwrap(SkyScene.load("locked-key")).title(en)
        XCTAssertNotNil(AccessibilityProbe.element(labelled: title, in: lockScreen(canProtect: true)))
        XCTAssertNil(AccessibilityProbe.element(labelled: title, in: lockScreen(canProtect: false)))
        XCTAssertNotNil(AccessibilityProbe.element(labelled: "Step 4 of 4: lock", in: lockScreen(canProtect: false)))
        XCTAssertNotNil(AccessibilityProbe.element(labelled: "Continue", in: lockScreen(canProtect: false)))
    }

    /// Face ID that is not set up, or refused to Barking, is not what locks.
    func testTheMethodIsTheOneThatWillBeAsked() {
        XCTAssertEqual(LockIdentityView.Method(.faceID, usable: true), .faceID)
        XCTAssertEqual(LockIdentityView.Method(.touchID, usable: true), .touchID)
        XCTAssertEqual(LockIdentityView.Method(.opticID, usable: true), .opticID)
        XCTAssertEqual(LockIdentityView.Method(.faceID, usable: false), .passcode)
        XCTAssertEqual(LockIdentityView.Method(.none, usable: false), .passcode)
    }

    // MARK: The facts

    private func texts(_ facts: ReadyFacts, _ locale: Locale) -> [String] {
        facts.lines(bundle: .strings(for: locale), locale: locale).map(\.text)
    }

    func testTheFactsInBothLanguages() {
        let done = ReadyFacts(origin: .created, phrase: .checked, lock: .locked(.faceID))
        XCTAssertEqual(texts(done, en), ["Created on this iPhone", "Phrase written down and checked", "Locked with Face ID"])
        XCTAssertEqual(texts(done, fr), ["Créée sur cet iPhone", "Phrase notée et contrôlée", "Verrouillée avec Face ID"])
        let less = ReadyFacts(origin: .created, phrase: .notChecked, lock: .phoneOnly)
        XCTAssertEqual(texts(less, en), ["Created on this iPhone", "Phrase not checked yet", "Protected like the phone’s data"])
        XCTAssertEqual(texts(less, fr), ["Créée sur cet iPhone", "Phrase pas encore contrôlée", "Protégée comme les données du téléphone"])
        let methods: [(LockIdentityView.Method, String, String)] = [
            (.touchID, "Locked with Touch ID", "Verrouillée avec Touch ID"),
            (.opticID, "Locked with Optic ID", "Verrouillée avec Optic ID"),
            (.passcode, "Locked with the iPhone passcode", "Verrouillée avec le code de l’iPhone"),
        ]
        for (method, english, french) in methods {
            let facts = ReadyFacts(origin: .created, phrase: .checked, lock: .locked(method))
            XCTAssertEqual(texts(facts, en).last, english)
            XCTAssertEqual(texts(facts, fr).last, french)
        }
    }

    /// What a device does not hold, or what could not be read, is not said.
    func testAnUnknownFactIsLeftOut() {
        let linked = ReadyFacts(origin: .linked, phrase: .notHere, lock: .notHere)
        XCTAssertEqual(texts(linked, en), ["Linked to your identity"])
        XCTAssertEqual(texts(linked, fr), ["Lié à ton identité"])
        XCTAssertTrue(linked.showsBlanche)
        let unread = ReadyFacts(origin: .created, phrase: .checked, lock: .unknown)
        XCTAssertEqual(texts(unread, en), ["Created on this iPhone", "Phrase written down and checked"])
    }

    func testBlancheStandsOnlyWhereAllIsWell() {
        let shows = { (phrase: ReadyFacts.Phrase, lock: ReadyFacts.Lock) in
            ReadyFacts(origin: .created, phrase: phrase, lock: lock).showsBlanche
        }
        XCTAssertTrue(shows(.checked, .locked(.faceID)))
        XCTAssertFalse(shows(.notChecked, .locked(.faceID)))
        XCTAssertFalse(shows(.checked, .phoneOnly))
        XCTAssertFalse(shows(.checked, .unknown))
    }

    /// The fact of the lock is the state of the identity, read after the step.
    func testTheLockFactFollowsTheRealState() async {
        func fact(_ prepare: (FakeDevice, RootProtectionTests.FakeRootKeys) -> Void) async -> ReadyFacts.Lock {
            let device = FakeDevice(), keys = RootProtectionTests.FakeRootKeys()
            prepare(device, keys)
            let root = RootController(keys: keys)
            root.mayPrompt = { true }
            let core = CoreService(device: device, runner: DirectRunner())
            _ = await root.lockNow(core)
            return ReadyFacts.Lock(await root.refresh(core), method: .faceID)
        }
        let locked = await fact { _, _ in }
        XCTAssertEqual(locked, .locked(.faceID))
        let noPasscode = await fact { $1.canProtect = false }
        XCTAssertEqual(noPasscode, .phoneOnly)
        let notSealed = await fact { device, _ in device.protectRootError = BarkingError.Storage(detail: "busy") }
        XCTAssertEqual(notSealed, .phoneOnly)
        // Face ID cancelled: the key was sealed before the prompt, and stays so.
        let cancelled = await fact { $1.readError = RootKey.Cancelled() }
        XCTAssertEqual(cancelled, .locked(.faceID))
        let unread = await fact { device, _ in device.rootStateError = BarkingError.Storage(detail: "busy") }
        XCTAssertEqual(unread, .unknown)
        XCTAssertEqual(ReadyFacts.Lock(.keyMissing, method: .faceID), .unknown)
        XCTAssertEqual(ReadyFacts.Lock(.notHeld, method: .faceID), .notHere)
    }

    // MARK: The ready page

    private func ready(_ facts: ReadyFacts, size: DynamicTypeSize = .large) -> some View {
        NavigationStack { ReadyView(facts: facts, onAdd: {}, onLater: {}) }
            .environment(\.locale, en).dynamicTypeSize(size)
    }

    func testTheReadyPageSaysItsFacts() {
        let page = ready(ReadyFacts(origin: .created, phrase: .notChecked, lock: .phoneOnly))
        for text in ["Your identity is ready", "Created on this iPhone", "Phrase not checked yet",
                     "Protected like the phone’s data", "Add a contact", "Later"] {
            XCTAssertNotNil(AccessibilityProbe.element(labelled: text, in: page), text)
        }
    }

    /// Records what leaves the onboarding, in order.
    private final class Exits {
        var events: [String] = []
        var exits: OnboardingModel.RestoreExits {
            .init(becomeReady: { _ in self.events.append("ready") },
                  requestAddContact: { self.events.append("add") },
                  askNotifications: { _ in self.events.append("notify") },
                  askNotificationsAfterSheet: { _ in self.events.append("notify-after-sheet") })
        }
    }

    private func atTheLockStep(confirmed: Bool) -> OnboardingModel {
        let model = phraseModel()
        if confirmed { model.markPhraseConfirmed() }
        model.lock(CoreService(device: FakeDevice(), runner: DirectRunner()), then: .ready)
        return model
    }

    /// The lock leads to the page, once; the app is ready, and iOS asks about
    /// notifications, only after one of its buttons.
    func testTheAppIsReadyOnlyAfterAButton() {
        for (adding, events) in [(false, ["ready", "notify"]), (true, ["ready", "add", "notify-after-sheet"])] {
            let model = atTheLockStep(confirmed: true), out = Exits()
            model.showReady(lock: .locked(.faceID))
            model.showReady(lock: .phoneOnly)
            XCTAssertEqual(model.path, [.lock, .ready])
            XCTAssertEqual(model.readyFacts, ReadyFacts(origin: .created, phrase: .checked, lock: .locked(.faceID)))
            XCTAssertEqual(out.events, [])
            model.leaveReady(adding: adding, exits: out.exits)
            XCTAssertEqual(out.events, events)
        }
    }

    func testLaterOnThePhraseIsSaidOnThePage() {
        let model = atTheLockStep(confirmed: false)
        model.showReady(lock: .phoneOnly)
        XCTAssertEqual(model.readyFacts, ReadyFacts(origin: .created, phrase: .notChecked, lock: .phoneOnly))
    }

    /// The passcode removed in Settings while the page waits: iOS deleted
    /// the key with it, and "Locked with" is no longer true.
    func testTheLockFactIsReadAgainOnReturn() async {
        let device = FakeDevice(), keys = RootProtectionTests.FakeRootKeys()
        let root = RootController(keys: keys)
        root.mayPrompt = { true }
        let model = atTheLockStep(confirmed: true)
        let core = CoreService(device: device, runner: DirectRunner())
        _ = await root.lockNow(core)
        model.showReady(lock: ReadyFacts.Lock(await root.refresh(core), method: .passcode))
        XCTAssertEqual(model.readyFacts?.lock, .locked(.passcode))
        await root.backgrounded(core)
        try? keys.delete()
        model.updateReady(lock: ReadyFacts.Lock(await root.refresh(core), method: .passcode))
        XCTAssertEqual(model.readyFacts, ReadyFacts(origin: .created, phrase: .checked, lock: .unknown))
        XCTAssertEqual(model.path, [.lock, .ready])
    }

    // MARK: Leaving the app

    /// From the lock step to the last page, whichever comes: closed when the
    /// app is left, and not for the Face ID prompt, which only makes it inactive.
    func testTheIdentityIsClosedOnlyInTheBackground() {
        for then in [OnboardingModel.AfterLock.ready, .restore] {
            let model = phraseModel()
            XCTAssertNil(model.identityToClose(on: .background), "nothing is locked yet")
            model.lock(CoreService(device: FakeDevice(), runner: DirectRunner()), then: then)
            for page in [OnboardingModel.Step.lock, .ready, .restoreResult] {
                model.path = [.lock, page]
                XCTAssertNil(model.identityToClose(on: .active))
                XCTAssertNil(model.identityToClose(on: .inactive), "the prompt is up")
                XCTAssertTrue(model.identityToClose(on: .background) === model.locking?.core, "\(page)")
            }
        }
    }

    /// Left as Face ID succeeds: what it opens once the app is gone is closed.
    func testAnIdentityOpenedAfterTheAppIsLeftIsClosed() async {
        let device = FakeDevice()
        let root = RootController(keys: RootProtectionTests.FakeRootKeys())
        root.mayPrompt = { !device.rootCalls.contains("unlock") }
        _ = await root.lockNow(CoreService(device: device, runner: DirectRunner()))
        XCTAssertEqual(device.root, .locked)
        XCTAssertEqual(root.status, .locked)
    }

    // MARK: Blanche

    func testEveryPoseHasItsDrawing() {
        for pose in Blanche.Pose.allCases {
            XCTAssertNotNil(UIImage(named: Blanche.asset(pose, large: false)), pose.rawValue)
        }
        XCTAssertNotNil(UIImage(named: Blanche.asset(.locked, large: true)))
    }

    func testBlancheIsSilentUnlessNamed() {
        XCTAssertNil(AccessibilityProbe.element(labelled: "blanche-standing", in: Blanche(.standing)))
        XCTAssertNotNil(AccessibilityProbe.element(labelled: "Barking is locked", in: Blanche(.locked, label: "Barking is locked")
            .environment(\.locale, en)))
    }
}
