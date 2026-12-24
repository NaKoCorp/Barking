import SwiftUI
import UIKit
import XCTest
@testable import Barking
@testable import BarkingKit

struct SeededRNG: RandomNumberGenerator {
    var state: UInt64
    mutating func next() -> UInt64 {
        state = state &* 6364136223846793005 &+ 1442695040888963407
        return state
    }
}

final class PhraseQuizTests: XCTestCase {
    let words = (0..<24).map { "w\($0)" }

    func testThreeDistinctQuestionsWithFourChoices() {
        var rng = SeededRNG(state: 7)
        let quiz = PhraseQuiz(words: words, rng: &rng)
        XCTAssertEqual(quiz.questions.count, 3)
        XCTAssertEqual(Set(quiz.questions.map(\.index)).count, 3)
        for q in quiz.questions {
            XCTAssertEqual(q.choices.count, 4)
            XCTAssertEqual(Set(q.choices).count, 4)
            XCTAssertTrue(q.choices.contains(words[q.index]))
        }
    }

    func testCheckAcceptsRightAnswersOnly() {
        var rng = SeededRNG(state: 9)
        let quiz = PhraseQuiz(words: words, rng: &rng)
        let right = quiz.questions.map { words[$0.index] }
        XCTAssertTrue(quiz.check(right))
        var wrong = right
        wrong[1] = quiz.questions[1].choices.first { $0 != right[1] }!
        XCTAssertFalse(quiz.check(wrong))
        XCTAssertFalse(quiz.check(Array(right.prefix(2))))
    }
}

@MainActor
final class OnboardingModelTests: XCTestCase {
    func freshDefaults() -> UserDefaults {
        let d = UserDefaults(suiteName: "test.\(UUID())")!
        return d
    }

    func testContinueDisabledUntilChecked() {
        let m = OnboardingModel(defaults: freshDefaults())
        m.phrase = (0..<24).map { "w\($0)" }
        XCTAssertFalse(m.canContinue)
        m.wroteItDown = true
        XCTAssertTrue(m.canContinue)
    }

    func testConfirmationIsRemembered() {
        let d = freshDefaults()
        let m = OnboardingModel(defaults: d)
        XCTAssertFalse(m.phraseConfirmed)
        m.markPhraseConfirmed()
        XCTAssertTrue(OnboardingModel(defaults: d).phraseConfirmed)
    }

    /// UI review U-24: a wrong set keeps the picks, Confirm stays usable,
    /// and changing a pick clears the error until the next Confirm.
    func testQuizKeepsThePicksAfterAWrongConfirm() throws {
        let words = (0..<24).map { "w\($0)" }
        let m = OnboardingModel(defaults: freshDefaults())
        m.phrase = words
        m.startQuiz()
        let quiz = try XCTUnwrap(m.quiz)
        let right = quiz.questions.map { words[$0.index] }
        let wrong0 = try XCTUnwrap(quiz.questions[0].choices.first { $0 != right[0] })
        XCTAssertFalse(m.canConfirmQuiz)
        XCTAssertEqual(m.picksLeft, 3)
        m.pick(wrong0, for: 0)
        m.pick(right[1], for: 1)
        XCTAssertFalse(m.canConfirmQuiz)
        XCTAssertEqual(m.picksLeft, 1)
        m.pick(right[2], for: 2)
        XCTAssertTrue(m.canConfirmQuiz)
        XCTAssertFalse(m.quizWrong, "no verdict before Confirm")
        XCTAssertFalse(m.confirmQuiz())
        XCTAssertTrue(m.quizWrong)
        XCTAssertEqual(m.answers, [wrong0, right[1], right[2]])
        XCTAssertTrue(m.canConfirmQuiz)
        XCTAssertFalse(m.phraseConfirmed)
        m.pick(right[0], for: 0)
        XCTAssertFalse(m.quizWrong)
        // Review B4 #4: "See the 24 words again" stays once a set was wrong.
        XCTAssertTrue(m.hadWrongConfirm)
        XCTAssertTrue(m.confirmQuiz())
        XCTAssertTrue(m.phraseConfirmed)
    }

    /// UI review U-31: the Recover button counts the words and says what
    /// is missing.
    func testRecoverSaysWhatIsMissing() {
        let m = OnboardingModel(defaults: freshDefaults())
        XCTAssertEqual(m.filledRecoveryWords, 0)
        XCTAssertEqual(m.recoverBlocker, .missing(24))
        var words = Array(bip39Words().prefix(24))
        words[3] = ""
        words[5] = "notaword"
        m.recoveryWords = words
        XCTAssertEqual(m.filledRecoveryWords, 23)
        XCTAssertEqual(m.validRecoveryWords, 22, "the button counts the words that are in the list")
        XCTAssertEqual(m.recoverBlocker, .unknownWord(6))
        words[5] = "zoo"
        m.recoveryWords = words
        XCTAssertEqual(m.recoverBlocker, .missing(1))
        words[3] = "zoo"
        m.recoveryWords = words
        XCTAssertNil(m.recoverBlocker)
        XCTAssertEqual(m.filledRecoveryWords, 24)
    }

    func testRestartingTheQuizForgetsTheWrongSet() throws {
        let words = (0..<24).map { "w\($0)" }
        let m = OnboardingModel(defaults: freshDefaults())
        m.phrase = words
        m.startQuiz()
        let q = try XCTUnwrap(m.quiz)
        for (i, question) in q.questions.enumerated() {
            m.pick(try XCTUnwrap(question.choices.first { $0 != words[question.index] }), for: i)
        }
        m.confirmQuiz()
        XCTAssertTrue(m.hadWrongConfirm)
        m.startQuiz()
        XCTAssertFalse(m.hadWrongConfirm)
    }

    /// Review B4 #3: four chips per row only while an 8-letter word fits.
    func testQuizColumns() {
        XCTAssertEqual(PhraseConfirmView.columns(for: .large), 4)
        XCTAssertEqual(PhraseConfirmView.columns(for: .xLarge), 4)
        XCTAssertEqual(PhraseConfirmView.columns(for: .xxLarge), 2)
        XCTAssertEqual(PhraseConfirmView.columns(for: .xxxLarge), 2)
        XCTAssertEqual(PhraseConfirmView.columns(for: .accessibility3), 2)
    }

    /// A word of 8 letters, the longest, and its number fit one line of the
    /// narrowest iPhone at every size: a word cut in two is copied wrong.
    func testAPhraseWordStaysOnOneLine() throws {
        let sizes: [(DynamicTypeSize, UIContentSizeCategory)] = [
            (.large, .large), (.xLarge, .extraLarge), (.xxLarge, .extraExtraLarge), (.xxxLarge, .extraExtraExtraLarge),
            (.accessibility1, .accessibilityMedium), (.accessibility5, .accessibilityExtraExtraExtraLarge),
        ]
        for (size, category) in sizes {
            let traits = UITraitCollection(preferredContentSizeCategory: category)
            func width(_ text: String, _ points: CGFloat, _ style: UIFont.TextStyle) throws -> CGFloat {
                let font = try XCTUnwrap(UIFont(name: "FiraCode-Regular", size: points))
                let scaled = UIFontMetrics(forTextStyle: style).scaledFont(for: font, compatibleWith: traits)
                return (text as NSString).size(withAttributes: [.font: scaled]).width
            }
            let columns = CGFloat(PhraseWordsGrid.columns(for: size))
            // 375 pt less the screen's gutters, the card's padding, the gaps and the tile's padding.
            let room = (375 - 2 * Space.gutter - 24 - (columns - 1) * 8) / columns - 16
            let number = try width("24", 10.5, .caption2)
            let word = try width("category", 13, .footnote)
            XCTAssertLessThanOrEqual(number + 4 + word, room, "\(size)")
        }
    }

    /// Review B4 #2: a paste says what it found, and a numbered list works.
    func testPasteSaysWhatItFound() {
        let words = Array(bip39Words().prefix(24))
        let m = OnboardingModel(defaults: freshDefaults())
        XCTAssertEqual(m.paste(words.prefix(12).joined(separator: " ")), .wrongCount(12))
        XCTAssertEqual(m.recoveryWords.filter { !$0.isEmpty }.count, 0, "a wrong paste fills nothing")
        XCTAssertEqual(m.paste("  \n "), .empty)
        let numbered = words.enumerated().map { "\($0.offset + 1). \($0.element)" }.joined(separator: "\n")
        XCTAssertEqual(m.paste(numbered), .filled)
        XCTAssertEqual(m.recoveryWords, words)
        let m2 = OnboardingModel(defaults: freshDefaults())
        XCTAssertEqual(m2.paste(words.enumerated().map { "\($0.offset + 1)) \($0.element)" }.joined(separator: " ")), .filled)
    }

    /// Review B4 #2: the phrase never stays on the clipboard after a paste,
    /// whether it filled the grid or not.
    func testPasteClearsTheClipboard() throws {
        let board = try XCTUnwrap(UIPasteboard(name: UIPasteboard.Name("test.\(UUID())"), create: true))
        defer { UIPasteboard.remove(withName: board.name) }
        let words = Array(bip39Words().prefix(24))
        let m = OnboardingModel(defaults: freshDefaults())
        board.string = words.prefix(23).joined(separator: " ")
        XCTAssertEqual(RecoverPaste.take(from: board, into: m), .init(result: .wrongCount(23), cleared: true))
        XCTAssertFalse(board.hasStrings, "a failed paste left the words on the clipboard")
        board.string = words.joined(separator: " ")
        XCTAssertEqual(RecoverPaste.take(from: board, into: m), .init(result: .filled, cleared: true))
        XCTAssertFalse(board.hasStrings)
        XCTAssertEqual(RecoverPaste.take(from: board, into: m), .init(result: nil, cleared: false))
    }

    func testRecoverRejectsUnknownWord() {
        let m = OnboardingModel(defaults: freshDefaults())
        var words = Array(bip39Words().prefix(24))
        words[5] = "notaword"
        m.recoveryWords = words
        XCTAssertEqual(m.invalidRecoveryIndexes, [5])
        XCTAssertFalse(m.canRecover)
        words[5] = "zoo"
        m.recoveryWords = words
        XCTAssertTrue(m.invalidRecoveryIndexes.isEmpty)
        XCTAssertTrue(m.canRecover)
    }
}

@MainActor
final class AppRouterTests: XCTestCase {
    func testCardLinkBeforeOnboardingIsKept() {
        let router = AppRouter(start: .onboarding)
        let link = URL(string: "barking://card#barking1:abc")!
        router.open(url: link)
        XCTAssertEqual(router.pendingCardLink, "barking1:abc")
        router.becomeReady(core: CoreService(device: FakeDevice(), runner: DirectRunner()))
        XCTAssertEqual(router.pendingCardLink, "barking1:abc")
        XCTAssertEqual(router.takePendingCardLink(), "barking1:abc")
        XCTAssertNil(router.pendingCardLink)
    }

    func testOtherURLsAreIgnored() {
        let router = AppRouter(start: .onboarding)
        router.open(url: URL(string: "https://example.org/#x")!)
        XCTAssertNil(router.pendingCardLink)
        XCTAssertNil(router.pendingRelayLink)
    }

    func testRelayLinkIsKeptForConfirmation() {
        let id = String(repeating: "B", count: 52)
        let router = AppRouter(start: .onboarding)
        router.open(url: URL(string: "barking://node#\(id)@203.0.113.7:4433")!)
        XCTAssertNil(router.pendingCardLink)
        XCTAssertEqual(router.pendingRelayLink, AppRouter.RelayLink(id: id, addr: "203.0.113.7:4433"))
        XCTAssertEqual(router.takePendingRelayLink()?.addr, "203.0.113.7:4433")
        XCTAssertNil(router.pendingRelayLink)
    }

    func testUniversalLinksOpenLikeTheirBarkingForm() {
        let id = String(repeating: "B", count: 52)
        let router = AppRouter(start: .onboarding)
        router.open(url: URL(string: "https://www.nakocorp.com/card/#barking1:abc")!)
        XCTAssertEqual(router.takePendingCardLink(), "barking1:abc")
        router.open(url: URL(string: "https://www.nakocorp.com/node/#\(id)@203.0.113.7:4433")!)
        XCTAssertEqual(router.takePendingRelayLink(), AppRouter.RelayLink(id: id, addr: "203.0.113.7:4433"))
        // Another host, or another path of the site, is not a link of the app.
        router.open(url: URL(string: "https://example.org/card/#barking1:abc")!)
        router.open(url: URL(string: "https://www.nakocorp.com/en/support/#barking1:abc")!)
        XCTAssertNil(router.pendingCardLink)
        XCTAssertNil(router.pendingRelayLink)
    }

    func testInvalidRelayLinkIsIgnored() {
        let router = AppRouter(start: .onboarding)
        router.open(url: URL(string: "barking://node#SHORT@203.0.113.7:4433")!)
        XCTAssertNil(router.pendingRelayLink)
        XCTAssertNil(router.pendingCardLink)
    }
}

/// What the contacts become after a restore by phrase (Task 17).
@MainActor
final class RestoreResultTests: XCTestCase {
    private func bundle(_ code: String) throws -> (bundle: Bundle, locale: Locale) {
        let path = try XCTUnwrap(Bundle.main.path(forResource: code, ofType: "lproj"))
        return (try XCTUnwrap(Bundle(path: path)), Locale(identifier: code))
    }

    private func model() -> OnboardingModel {
        OnboardingModel(defaults: UserDefaults(suiteName: "test.\(UUID())")!)
    }

    private func core(_ device: FakeDevice) -> CoreService {
        CoreService(device: device, runner: DirectRunner())
    }

    func testRestoreResultWithBackupShowsCount() async throws {
        let en = try bundle("en"), fr = try bundle("fr")
        for (n, textEn, textFr) in [
            (0, "Backup found, no contacts.", "Sauvegarde trouvée, sans contact"),
            (1, "1 contact found. Barking is sending them your new card.",
             "1 contact retrouvé. Barking lui envoie ta nouvelle carte."),
            (12, "12 contacts found. Barking is sending them your new card.",
             "12 contacts retrouvés. Barking leur envoie ta nouvelle carte."),
        ] {
            let device = FakeDevice()
            device.restoreAnswers = [.found(contacts: UInt32(n))]
            let m = model()
            let showing = await m.startRestore(core: core(device))
            XCTAssertTrue(showing)
            XCTAssertEqual(m.restoreState, .found(n))
            XCTAssertEqual(RestoreResultView.message(for: .found(n), bundle: en.bundle, locale: en.locale), textEn)
            XCTAssertEqual(RestoreResultView.message(for: .found(n), bundle: fr.bundle, locale: fr.locale), textFr)
            XCTAssertEqual(RestoreState.found(n).actions, [.continue])
        }
    }

    func testRestoreResultWithoutBackupOffersAddContact() async throws {
        let device = FakeDevice()
        device.restoreAnswers = [.noBackup]
        let m = model()
        _ = await m.startRestore(core: core(device))
        XCTAssertEqual(m.restoreState, .noBackup)
        XCTAssertEqual(m.restoreState?.actions, [.addContact, .later])
        let fr = try bundle("fr")
        XCTAssertEqual(RestoreResultView.message(for: .noBackup, bundle: fr.bundle, locale: fr.locale),
                       "Tes contacts n’étaient pas sauvegardés. Ceux qui t’écrivent arriveront dans Invitations. Ajoute les autres avec leur code.")
    }

    func testRestoreUnreachableIsNotNoBackup() async throws {
        let device = FakeDevice()
        device.restoreAnswers = [.unreachable(answered: false), .found(contacts: 3)]
        let m = model()
        _ = await m.startRestore(core: core(device))
        XCTAssertEqual(m.restoreState, .unreachable)
        XCTAssertEqual(m.restoreState?.actions, [.retry, .continueWithout])
        XCTAssertNotEqual(RestoreState.unreachable.actions, RestoreState.noBackup.actions)
        let en = try bundle("en"), fr = try bundle("fr")
        XCTAssertEqual(RestoreResultView.message(for: .unreachable, bundle: en.bundle, locale: en.locale),
                       "The nodes didn’t answer. Your backup couldn’t be read, nothing is lost.")
        XCTAssertEqual(RestoreResultView.message(for: .unreachable, bundle: fr.bundle, locale: fr.locale),
                       "Les nœuds n’ont pas répondu. Ta sauvegarde n’a pas pu être lue, rien n’est perdu.")
        XCTAssertNotEqual(RestoreResultView.message(for: .unreachable, bundle: en.bundle, locale: en.locale),
                          RestoreResultView.message(for: .noBackup, bundle: en.bundle, locale: en.locale))
        XCTAssertEqual(device.restoreDeadlines, [Budget.restoreMs], "the restore's own budget (R56)")

        // « Réessayer » asks the core again, on the same screen.
        let showing = await m.retryRestore()
        XCTAssertTrue(showing)
        XCTAssertEqual(m.restoreState, .found(3))
        XCTAssertEqual(device.restoreDeadlines, [Budget.restoreMs, Budget.restoreMs])
        XCTAssertEqual(m.path.filter { $0 == .restoreResult }.count, 1)
    }

    /// The user's "Try again" skips the delay between two rescues.
    func testOnlyTryAgainIsAManualRestore() async {
        let device = FakeDevice()
        device.restoreAnswers = [.unreachable(answered: false)]
        let core = CoreService(device: device, runner: DirectRunner(), isForeground: { true })
        let m = model()
        _ = await m.startRestore(core: core)
        XCTAssertEqual(device.rescues.map(\.manual), [false])
        _ = await m.retryRestore()
        XCTAssertEqual(device.rescues.map(\.manual), [false, true])
    }

    /// A rescue takes up to 20 s of the search: it is said.
    func testTheSearchSaysItLooksForOtherRelays() async throws {
        let device = FakeDevice()
        device.restoreAnswers = [.unreachable(answered: false), .found(contacts: 3)]
        device.rescueResult = .reached(relays: 1)
        device.rescueDelay = 1
        let m = model()
        let search = Task { await m.startRestore(core: CoreService(device: device, runner: DirectRunner(), isForeground: { true })) }
        var said = false
        for _ in 0..<300 where !said {
            said = m.rescuing
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertTrue(said)
        XCTAssertEqual(m.restoreState, .searching)
        _ = await search.value
        XCTAssertFalse(m.rescuing)
        XCTAssertEqual(m.restoreState, .found(3))
        let en = try bundle("en"), fr = try bundle("fr")
        XCTAssertEqual(RestoreResultView.message(for: .searching, rescuing: true, bundle: en.bundle, locale: en.locale),
                       "Looking for other relays…")
        XCTAssertEqual(RestoreResultView.message(for: .searching, rescuing: true, bundle: fr.bundle, locale: fr.locale),
                       fr.bundle.localizedString(forKey: "Looking for other relays…", value: nil, table: nil))
        XCTAssertEqual(RestoreResultView.message(for: .found(3), rescuing: true, bundle: en.bundle, locale: en.locale),
                       RestoreResultView.message(for: .found(3), bundle: en.bundle, locale: en.locale))
    }

    /// R44: a backup served but unreadable has its own screen text; a
    /// transport error stays on the Unreachable one. Both offer retry.
    func testUnreadableBackupHasItsOwnState() async throws {
        let fr = try bundle("fr")
        for (error, state): (Error, RestoreState) in [(BarkingError.BackupUnreadable, .unreadable),
                                                       (BarkingError.Network(detail: "down"), .unreachable)] {
            let device = FakeDevice()
            device.restoreError = error
            let m = model()
            let showing = await m.startRestore(core: core(device))
            XCTAssertTrue(showing)
            XCTAssertEqual(m.restoreState, state)
            XCTAssertEqual(state.actions, [.retry, .continueWithout])
            XCTAssertEqual(m.path.last, .restoreResult)
        }
        XCTAssertEqual(RestoreResultView.message(for: .unreadable, bundle: fr.bundle, locale: fr.locale),
                       "Ta sauvegarde a été trouvée mais n’a pas pu être ouverte. Réessaie plus tard.")
        XCTAssertEqual(RestoreResultView.message(for: .unreadable),
                       "Your backup was found but couldn’t be opened. Try again later.")
    }

    /// No restore pending (R42): no screen, straight to the chats.
    func testNothingPendingSkipsTheScreen() async {
        let device = FakeDevice()
        device.restoreError = BarkingError.NotFound
        let m = model()
        let showing = await m.startRestore(core: core(device))
        XCTAssertFalse(showing)
        XCTAssertNil(m.restoreState)
        XCTAssertFalse(m.path.contains(.restoreResult))
    }

    /// Records what leaves the screen, in order.
    private final class Exits {
        var events: [String] = []
        var exits: OnboardingModel.RestoreExits {
            .init(becomeReady: { _ in self.events.append("ready") },
                  requestAddContact: { self.events.append("add") },
                  askNotifications: { _ in self.events.append("notify") },
                  askNotificationsAfterSheet: { _ in self.events.append("notify-after-sheet") })
        }
    }

    /// The screen comes before `ready`, and so before the notification
    /// alert: nothing is ready until a button is pressed.
    func testRestoreResultShownBeforeNotificationPrompt() async {
        let device = FakeDevice()
        device.restoreAnswers = [.found(contacts: 2)]
        let m = model(), out = Exits()
        await m.recovered(core(device), exits: out.exits)
        XCTAssertEqual(m.path.last, .restoreResult)
        XCTAssertEqual(out.events, [], "no ready, no prompt before the screen is answered")
        await m.handle(.continue, exits: out.exits)
        XCTAssertEqual(out.events, ["ready", "notify"])
    }

    /// Nothing pending: no screen, ready and the prompt at once.
    func testNothingPendingGoesStraightToReady() async {
        let device = FakeDevice()
        device.restoreError = BarkingError.NotFound
        let m = model(), out = Exits()
        await m.recovered(core(device), exits: out.exits)
        XCTAssertEqual(out.events, ["ready", "notify"])
        XCTAssertFalse(m.path.contains(.restoreResult))
    }

    /// R41: « Continuer sans » goes on, the restore stays pending.
    func testContinueWithoutNeverAbandonsTheRestore() async {
        let device = FakeDevice()
        device.restoreAnswers = [.unreachable(answered: false)]
        let m = model(), out = Exits()
        await m.recovered(core(device), exits: out.exits)
        await m.handle(.continueWithout, exits: out.exits)
        XCTAssertEqual(out.events, ["ready", "notify"])
        XCTAssertEqual(device.abandonCalls, 0)
        XCTAssertEqual(device.restoreDeadlines.count, 1)
    }

    /// Retry asks the core again and does not leave the screen.
    func testRetryAsksAgainWithoutLeaving() async {
        let device = FakeDevice()
        device.restoreAnswers = [.unreachable(answered: false), .noBackup]
        let m = model(), out = Exits()
        await m.recovered(core(device), exits: out.exits)
        await m.handle(.retry, exits: out.exits)
        XCTAssertEqual(m.restoreState, .noBackup)
        XCTAssertEqual(device.restoreDeadlines.count, 2)
        XCTAssertEqual(out.events, [])
    }

    /// The app left on the result screen closed the identity, which reading
    /// the backup needs: "Try again" opens it first. Refused, the screen
    /// stays as it was, and the next try asks again.
    func testRetryOpensTheIdentityClosedMeanwhile() async {
        let device = FakeDevice()
        device.restoreAnswers = [.unreachable(answered: false), .found(contacts: 2)]
        let m = model(), out = Exits(), core = core(device)
        var allowed = false, asked = 0
        m.reopen = { _ in asked += 1; return allowed }
        m.lock(core, then: .restore)
        await m.recovered(core, exits: out.exits)
        XCTAssertEqual(asked, 0)
        XCTAssertNotNil(m.identityToClose(on: .background))
        await m.handle(.retry, exits: out.exits)
        XCTAssertEqual(asked, 1)
        XCTAssertEqual(m.restoreState, .locked, "no node was asked this time")
        XCTAssertEqual(device.restoreDeadlines.count, 1, "nothing is read with the identity closed")
        allowed = true
        await m.handle(.retry, exits: out.exits)
        XCTAssertEqual(asked, 2)
        XCTAssertEqual(m.restoreState, .found(2))
        XCTAssertEqual(out.events, [])
    }

    /// Left between Face ID and the reading of the backup: the core finds no
    /// root and says so. The restore waits for the identity, it is not skipped.
    func testARestoreStartedWhileClosedWaitsForTheIdentity() async {
        let device = FakeDevice()
        device.restoreError = BarkingError.NotAdmin
        device.restoreAnswers = [.found(contacts: 2)]
        let m = model(), out = Exits(), core = core(device)
        m.reopen = { _ in device.restoreError = nil; return true }
        m.lock(core, then: .restore)
        XCTAssertNotNil(m.identityToClose(on: .background))
        await m.recovered(core, exits: out.exits)
        XCTAssertEqual(m.restoreState, .found(2))
        XCTAssertEqual(out.events, [], "the result is shown before the app opens")
    }

    /// Runs `before` ahead of each reading of the backup.
    private struct BeforeRestore: CallRunner {
        let before: @MainActor @Sendable () -> Void
        func run<T: Sendable>(_ name: String, _ body: @escaping @Sendable () throws -> T) async throws -> T {
            if name == "restore" { await before() }
            return try body()
        }
    }

    /// The same, closed as the reading starts: asked again once open.
    func testARestoreClosedAsItStartsIsAskedAgain() async {
        let device = FakeDevice()
        device.restoreAnswers = [.found(contacts: 2)]
        let m = model(), out = Exits()
        var left = false
        let core = CoreService(device: device, runner: BeforeRestore {
            guard !left else { return }
            left = true
            device.restoreError = BarkingError.NotAdmin
            _ = m.identityToClose(on: .background)
        })
        m.reopen = { _ in device.restoreError = nil; return true }
        m.lock(core, then: .restore)
        await m.recovered(core, exits: out.exits)
        XCTAssertEqual(device.restoreDeadlines.count, 2)
        XCTAssertEqual(m.restoreState, .found(2))
        XCTAssertEqual(out.events, [])
    }

    /// Left again while "Try again" opens the identity: that closing counts
    /// too, and the backup is read once the identity is open.
    func testAClosingDuringTheReopeningIsNotLost() async {
        let device = FakeDevice()
        device.restoreAnswers = [.unreachable(answered: false), .found(contacts: 2)]
        let m = model(), out = Exits(), core = core(device)
        var asked = 0
        m.reopen = { _ in
            asked += 1
            if asked == 1 { _ = m.identityToClose(on: .background) }
            device.restoreError = asked == 1 ? BarkingError.NotAdmin : nil
            return true
        }
        m.lock(core, then: .restore)
        await m.recovered(core, exits: out.exits)
        _ = m.identityToClose(on: .background)
        await m.handle(.retry, exits: out.exits)
        XCTAssertEqual(asked, 2)
        XCTAssertEqual(m.restoreState, .found(2))
    }

    /// "Try again", closed as the reading starts, then refused: the screen
    /// says the identity is locked, with its buttons, never the search
    /// without end.
    func testARefusalOnTheSecondPassOfARetryBringsTheScreenBack() async {
        let device = FakeDevice()
        device.restoreAnswers = [.unreachable(answered: false)]
        let m = model(), out = Exits()
        var reads = 0, asked = 0
        let core = CoreService(device: device, runner: BeforeRestore {
            reads += 1
            guard reads == 2 else { return }
            device.restoreError = BarkingError.NotAdmin
            _ = m.identityToClose(on: .background)
        })
        m.reopen = { _ in asked += 1; return false }
        m.lock(core, then: .restore)
        await m.recovered(core, exits: out.exits)
        await m.handle(.retry, exits: out.exits)
        XCTAssertEqual(asked, 1)
        XCTAssertEqual(reads, 2)
        XCTAssertEqual(m.restoreState, .locked)
        XCTAssertEqual(out.events, [])
    }

    /// The core finds the identity closed on "Try again": said. No restore
    /// pending any more says nothing: the screen stays as it was.
    func testARetryNeverEndsOnTheSearch() async {
        for (error, state) in [(BarkingError.NotAdmin, RestoreState.locked), (.NotFound, .unreachable)] {
            let device = FakeDevice()
            device.restoreAnswers = [.unreachable(answered: false)]
            let m = model(), out = Exits(), core = core(device)
            await m.recovered(core, exits: out.exits)
            device.restoreError = error
            await m.handle(.retry, exits: out.exits)
            XCTAssertEqual(m.restoreState, state)
            XCTAssertEqual(m.restoreState?.actions, [.retry, .continueWithout])
        }
    }

    /// A second tap before the buttons go: one search. The other would keep
    /// it as the screen to come back to, without a button.
    func testASecondTapOnTryAgainAsksNothing() async {
        let device = FakeDevice()
        device.restoreAnswers = [.unreachable(answered: false), .found(contacts: 2)]
        let m = model(), out = Exits(), core = core(device)
        m.lock(core, then: .restore)
        await m.recovered(core, exits: out.exits)
        _ = m.identityToClose(on: .background)
        m.reopen = { _ in
            await m.handle(.retry, exits: out.exits)
            return true
        }
        await m.handle(.retry, exits: out.exits)
        XCTAssertEqual(device.restoreDeadlines.count, 2)
        XCTAssertEqual(m.restoreState, .found(2))
    }

    /// Left on the lock step before its button, then Face ID cancelled there:
    /// the answer was just given, nothing asks again without a tap. The
    /// contacts did not come back, and the screen says so before the app
    /// opens; "Try again" asks for the identity, then reads the backup.
    func testACancelledLockStepSaysTheContactsAreNotBack() async {
        let device = FakeDevice()
        device.restoreError = BarkingError.NotAdmin
        device.restoreAnswers = [.found(contacts: 2)]
        let m = model(), out = Exits(), core = core(device)
        var asked = 0, allowed = false
        m.reopen = { _ in
            asked += 1
            if allowed { device.restoreError = nil }
            return allowed
        }
        m.lock(core, then: .restore)
        _ = m.identityToClose(on: .background)
        m.lockStarted()
        await m.recovered(core, exits: out.exits)
        XCTAssertEqual(asked, 0)
        XCTAssertEqual(out.events, [], "said before the app opens")
        XCTAssertEqual(m.path.last, .restoreResult)
        XCTAssertEqual(m.restoreState, .locked)
        await m.handle(.retry, exits: out.exits)
        XCTAssertEqual(asked, 1)
        XCTAssertEqual(m.restoreState, .locked, "refused: the screen stays")
        allowed = true
        await m.handle(.retry, exits: out.exits)
        XCTAssertEqual(asked, 2)
        XCTAssertEqual(m.restoreState, .found(2))
    }

    /// Going on leaves the restore pending: Settings, which the sentence
    /// names, still offers it.
    func testAContactRestoreLeftLockedStaysPending() async throws {
        let device = FakeDevice()
        device.restoreError = BarkingError.NotAdmin
        let m = model(), out = Exits()
        await m.recovered(core(device), exits: out.exits)
        XCTAssertEqual(m.restoreState?.actions, [.retry, .continueWithout])
        await m.handle(.continueWithout, exits: out.exits)
        XCTAssertEqual(out.events, ["ready", "notify"])
        XCTAssertEqual(device.abandonCalls, 0)
        let en = try bundle("en"), fr = try bundle("fr")
        XCTAssertEqual(RestoreResultView.message(for: .locked, bundle: en.bundle, locale: en.locale),
                       "Your contacts were not restored: Barking needs your identity to look for their backup, and it is still locked. Try again, or later in Settings › Contacts backup.")
        XCTAssertEqual(RestoreResultView.message(for: .locked, bundle: fr.bundle, locale: fr.locale),
                       "Tes contacts n’ont pas été restaurés\u{a0}: Barking a besoin de ton identité pour chercher leur sauvegarde, et elle est encore verrouillée. Réessaie, ou plus tard dans Réglages › Sauvegarde des contacts.")
    }

    /// « Ajouter un contact »: ready, then the add sheet; the notification
    /// alert waits for the sheet to close.
    func testAddContactBecomesReadyThenAsksTheSheet() async {
        let device = FakeDevice()
        device.restoreAnswers = [.noBackup]
        let m = model(), out = Exits()
        await m.recovered(core(device), exits: out.exits)
        await m.handle(.addContact, exits: out.exits)
        XCTAssertEqual(out.events, ["ready", "add", "notify-after-sheet"])
        XCTAssertEqual(device.abandonCalls, 0)
    }

    func testDeferredWorkRunsOnceWhenTheAddSheetCloses() {
        let router = AppRouter(start: .onboarding)
        var ran = 0
        router.deferUntilAddSheetCloses { ran += 1 }
        XCTAssertEqual(ran, 0)
        router.addSheetClosed()
        router.addSheetClosed()
        XCTAssertEqual(ran, 1)
    }

    func testAddContactAfterARestoreAsksTheChats() {
        let router = AppRouter(start: .onboarding)
        XCTAssertFalse(router.takePendingAddContact())
        router.requestAddContact()
        XCTAssertTrue(router.takePendingAddContact())
        XCTAssertFalse(router.takePendingAddContact())
    }
}
