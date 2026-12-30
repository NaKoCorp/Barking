import BarkingKit
import Foundation
import Observation
import SwiftUI
import UIKit

/// What the restore screen shows.
enum RestoreState: Equatable {
    case searching
    case found(Int)
    case noBackup
    case unreachable
    /// A backup was served but does not open (the restore stays pending).
    case unreadable
    /// The identity stayed closed (Face ID cancelled): nothing was read, and
    /// the restore stays pending.
    case locked

    enum Action: Equatable { case `continue`, addContact, later, retry, continueWithout }

    /// The buttons of the state, the main one first.
    var actions: [Action] {
        switch self {
        case .searching: []
        case .found: [.continue]
        case .noBackup: [.addContact, .later]
        case .unreachable, .unreadable, .locked: [.retry, .continueWithout]
        }
    }
}

extension RestoreState {
    /// A restore, telling `rescuing` while its rescue lasts (as the Network
    /// tab: not at once, so that the text never flashes).
    @MainActor static func read(from core: CoreService, manual: Bool,
                                rescuing: @escaping @MainActor (Bool) -> Void) async -> RestoreState? {
        let changes = await core.changes
        let watch = Task {
            for await change in changes where change == .network {
                let since = await core.rescuingSince
                if since != nil { try? await Task.sleep(for: NetworkModel.rescueNotice) }
                let lasts = await core.rescuingSince.map { $0 == since } == true
                guard !Task.isCancelled else { return }
                rescuing(lasts)
            }
        }
        defer {
            watch.cancel()
            rescuing(false)
        }
        return await outcome { try await core.restoreContacts(manual: manual) }
    }

    /// What a restore call came to (R42, R44); nil when no restore is
    /// pending (`NotFound`): nothing to explain. The others leave the restore
    /// pending in the core: retrying works. `NotAdmin`: a device that waits
    /// for a restore holds the identity, so it is closed.
    @MainActor static func outcome(_ restore: () async throws -> RestoreSummary) async -> RestoreState? {
        do {
            switch try await restore() {
            case .found(let contacts): return .found(Int(contacts))
            case .noBackup: return .noBackup
            case .unreachable: return .unreachable
            }
        } catch BarkingError.NotFound {
            return nil
        } catch BarkingError.NotAdmin {
            return .locked
        } catch BarkingError.BackupUnreadable {
            return .unreadable
        } catch {
            return .unreachable
        }
    }
}

/// Onboarding state (spec iOS messaging §5.1, §5.2). The phrase stays in
/// memory only; whether it was confirmed is a plain flag (no secret).
@MainActor @Observable
final class OnboardingModel {
    enum Step: Hashable { case create, phrase, confirm, existing, recover, link, restoreResult, lock, ready }

    /// What follows the lock step: the ready page (a new identity) or the
    /// restore of the contacts (a recovered one).
    enum AfterLock { case ready, restore }

    /// The identity the lock step protects, and what comes after it.
    private(set) var locking: (core: CoreService, then: AfterLock)?

    /// Shows the lock step for `core` (create and recover, never link: a
    /// linked device does not hold the root).
    func lock(_ core: CoreService, then: AfterLock) {
        locking = (core, then)
        path.append(.lock)
    }

    /// What the ready page says; nil before it.
    private(set) var readyFacts: ReadyFacts?

    /// The lock step of a new identity is done: the page that ends its
    /// creation, once, with what is true now.
    func showReady(lock: ReadyFacts.Lock) {
        guard path.last == .lock else { return }
        readyFacts = ReadyFacts(origin: .created, phrase: phraseConfirmed ? .checked : .notChecked, lock: lock)
        path.append(.ready)
    }

    /// Back on the ready page: the passcode may have gone meanwhile.
    func updateReady(lock: ReadyFacts.Lock) {
        guard path.last == .ready, let facts = readyFacts else { return }
        readyFacts = ReadyFacts(origin: facts.origin, phrase: facts.phrase, lock: lock)
    }

    /// The identity to close as the app goes to `phase`: from the lock step,
    /// which opens it, until the app is ready and closes it itself. Not when
    /// the app is only inactive: the Face ID prompt makes it so. A read of
    /// the backup under way keeps what it opened; the next one opens the
    /// identity again (`reopen`).
    func identityToClose(on phase: ScenePhase) -> CoreService? {
        guard phase == .background, let core = locking?.core else { return nil }
        closed = true
        return core
    }

    /// The identity was closed since the lock step.
    @ObservationIgnored private var closed = false

    /// The button of the lock step was tapped: it closes the identity and
    /// asks for it itself. Refused there, nothing asks again without a tap;
    /// left from now on, the identity is closed anew.
    func lockStarted() { closed = false }

    /// Opens the closed identity once the app is in front; false when refused.
    @ObservationIgnored var reopen: (CoreService) async -> Bool = { _ in true }

    /// A button of the ready page: "Add a contact" or "Later".
    func leaveReady(adding: Bool, exits: RestoreExits) {
        guard let core = locking?.core else { return }
        exits.leave(core, adding: adding)
    }

    static let confirmedKey = "barking.phraseConfirmed"

    private let defaults: UserDefaults
    private let wordSet: Set<String>

    var path: [Step] = []
    var deviceName = UIDevice.current.model
    var displayName = ""
    var phrase: [String]?
    var wroteItDown = false
    var quiz: PhraseQuiz?
    var answers: [String?] = [nil, nil, nil]
    /// The last Confirm found a wrong word; a new pick clears it (U-24).
    private(set) var quizWrong = false
    /// A wrong set was confirmed since the quiz started: "See the 24 words
    /// again" stays, even once a new pick clears the error line.
    private(set) var hadWrongConfirm = false
    var recoveryWords = Array(repeating: "", count: 24)
    var busy = false
    var errorText: String?
    /// The identity just created, handed to the router once the phrase is done.
    private(set) var createdCore: CoreService?
    /// Its stamp search, started as soon as it exists (anti-abuse spec
    /// §7.3), shown under the title of the phrase screens.
    private(set) var stamp: StampWatch?
    /// Where the restore of the contacts stands; nil outside a restore.
    private(set) var restoreState: RestoreState?
    /// The recovered identity, kept while the restore screen is up: the app
    /// is not ready before the screen is done.
    private(set) var restoredCore: CoreService?
    /// No relay answered the search: others are looked for.
    private(set) var rescuing = false

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        self.wordSet = Set(bip39Words())
    }

    var phraseConfirmed: Bool { defaults.bool(forKey: Self.confirmedKey) }

    /// What stays in memory after the onboarding: a phrase already checked
    /// has no use there.
    var phraseToCheck: [String]? { phraseConfirmed ? nil : phrase }

    var canContinue: Bool { phrase != nil && wroteItDown }

    var canCreate: Bool {
        !deviceName.trimmingCharacters(in: .whitespaces).isEmpty
            && !displayName.trimmingCharacters(in: .whitespaces).isEmpty
    }

    func markPhraseConfirmed() { defaults.set(true, forKey: Self.confirmedKey) }

    func startQuiz() {
        guard let phrase else { return }
        quiz = PhraseQuiz(words: phrase)
        answers = [nil, nil, nil]
        quizWrong = false
        hadWrongConfirm = false
    }

    /// Picks a word for a question. The other picks stay as they are, even
    /// after a wrong Confirm (U-24): clearing them would throw work away.
    func pick(_ word: String, for question: Int) {
        guard answers.indices.contains(question) else { return }
        answers[question] = word
        quizWrong = false
    }

    /// Questions still without a pick.
    var picksLeft: Int { answers.filter { $0 == nil }.count }

    /// Confirm is usable once every row has a pick, right or wrong.
    var canConfirmQuiz: Bool { quiz != nil && picksLeft == 0 }

    /// Checks the picks: right marks the phrase confirmed; wrong keeps the
    /// picks and says so.
    @discardableResult
    func confirmQuiz() -> Bool {
        guard canConfirmQuiz else { return false }
        if quizPassed {
            quizWrong = false
            markPhraseConfirmed()
            return true
        }
        quizWrong = true
        hadWrongConfirm = true
        return false
    }

    /// Answers complete and right.
    var quizPassed: Bool {
        guard let quiz, answers.allSatisfy({ $0 != nil }) else { return false }
        return quiz.check(answers.compactMap { $0 })
    }

    var invalidRecoveryIndexes: [Int] {
        recoveryWords.indices.filter {
            let w = Self.normalized(recoveryWords[$0])
            return !w.isEmpty && !wordSet.contains(w)
        }
    }

    /// Why Recover cannot run yet: words missing, or one not in the list
    /// (its 1-based number).
    enum RecoverBlocker: Equatable { case missing(Int), unknownWord(Int) }

    /// Fields with a word in them.
    var filledRecoveryWords: Int { recoveryWords.filter { !Self.normalized($0).isEmpty }.count }

    /// Fields whose word is in the BIP-39 list.
    var validRecoveryWords: Int { Self.validWords(recoveryWords, in: wordSet) }

    static func validWords(_ words: [String], in list: Set<String>) -> Int {
        words.filter { list.contains(normalized($0)) }.count
    }

    var recoverBlocker: RecoverBlocker? {
        if let i = invalidRecoveryIndexes.first { return .unknownWord(i + 1) }
        let left = recoveryWords.count - filledRecoveryWords
        return left > 0 ? .missing(left) : nil
    }

    /// The 24 words as one phrase, trimmed and lowercased.
    var recoveryPhrase: String { recoveryWords.map(Self.normalized).joined(separator: " ") }

    /// Forgets the typed words (they are the phrase).
    func clearRecoveryWords() { recoveryWords = Array(repeating: "", count: recoveryWords.count) }

    var canRecover: Bool {
        recoveryWords.allSatisfy { !Self.normalized($0).isEmpty } && invalidRecoveryIndexes.isEmpty
    }

    /// What a paste did: filled the 24 fields, found another count of
    /// words (nothing is filled), or found no text.
    enum PasteResult: Equatable { case filled, wrongCount(Int), empty }

    /// Fills the 24 fields from a pasted phrase. List numbers ("1.", "2)",
    /// "3") are dropped first, so a numbered copy works too.
    @discardableResult
    func paste(_ text: String) -> PasteResult {
        let words = text.split(whereSeparator: \.isWhitespace)
            .map { Self.normalized(String($0)) }
            .filter { !$0.isEmpty && !$0.allSatisfy { $0.isNumber || $0 == "." || $0 == ")" } }
        guard !words.isEmpty else { return .empty }
        guard words.count == 24 else { return .wrongCount(words.count) }
        recoveryWords = words
        return .filled
    }

    func suggestions(for prefix: String) -> [String] {
        let p = Self.normalized(prefix)
        guard p.count >= 2 else { return [] }
        return Array(wordSet.filter { $0.hasPrefix(p) }.sorted().prefix(4))
    }

    private static func normalized(_ w: String) -> String {
        w.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    }

    func create() async -> CoreService? {
        guard !busy else { return nil }
        busy = true
        defer { busy = false }
        let name = deviceName.trimmingCharacters(in: .whitespaces)
        let display = displayName.trimmingCharacters(in: .whitespaces)
        do {
            let created = try await DeviceCall.run("create") { try DeviceFactory.createNew(deviceName: name) }
            NotificationQuestion.owe(in: defaults)
            DevicesModel.forgetHandover(in: defaults)
            let core = CoreService.app(created.device)
            try await core.setDisplayName(display)
            phrase = created.recoveryPhrase.split(separator: " ").map(String.init)
            defaults.set(false, forKey: Self.confirmedKey)
            createdCore = core
            // About a minute, while the person writes the words down. The app's
            // own run, once ready, finds this one going and leaves it be.
            stamp = StampWatch(core: core)
            Task { await core.prepareStamp(while: { await SyncLoop.inForeground() }) }
            return core
        } catch {
            errorText = "Something went wrong. Your data is safe."
            return nil
        }
    }

    /// What leaves the restore screen or the ready page: the app becoming
    /// ready, the add sheet, the notification prompt (now, or once the add
    /// sheet is gone).
    struct RestoreExits {
        var becomeReady: (CoreService) -> Void
        var requestAddContact: () -> Void
        var askNotifications: (CoreService) -> Void
        var askNotificationsAfterSheet: (CoreService) -> Void

        /// The app opens, on the add sheet if asked. The notification prompt
        /// comes last, and never over that sheet.
        func leave(_ core: CoreService, adding: Bool) {
            becomeReady(core)
            if adding {
                requestAddContact()
                askNotificationsAfterSheet(core)
            } else {
                askNotifications(core)
            }
        }
    }

    /// After a recovery: reads the backup and, unless no restore is pending,
    /// shows the result before the app is ready (R42, R45). With nothing
    /// pending there is nothing to say: straight to ready.
    func recovered(_ core: CoreService, exits: RestoreExits) async {
        guard await startRestore(core: core) else {
            exits.leave(core, adding: false)
            return
        }
    }

    /// A button of the result screen. « Continuer sans » leaves the restore
    /// pending (R41: no `abandon_restore`), so Settings can retry it later.
    func handle(_ action: RestoreState.Action, exits: RestoreExits) async {
        guard let core = restoredCore else { return }
        switch action {
        case .retry:
            _ = await retryRestore()
        case .addContact:
            exits.leave(core, adding: true)
        case .continue, .later, .continueWithout:
            exits.leave(core, adding: false)
        }
    }

    /// Reads the backup. The screen is pushed with the answer, or after a
    /// short wait if the nodes are slow, so a restore with nothing pending
    /// never flashes it. False when no restore is pending (R42).
    func startRestore(core: CoreService) async -> Bool {
        restoredCore = core
        restoreState = .searching
        busy = true
        defer { busy = false }
        let slow = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(400))
            guard !Task.isCancelled, let self, self.path.last != .restoreResult else { return }
            self.path.append(.restoreResult)
        }
        defer { slow.cancel() }
        restoreState = await readBackup(core, manual: false)
        let shown = restoreState != nil
        if shown, path.last != .restoreResult { path.append(.restoreResult) }
        return shown
    }

    /// "Try again": the same call, the same screen, one search at a time.
    /// No restore pending any more, the screen comes back as it was: a search
    /// shows no button.
    func retryRestore() async -> Bool {
        guard let core = restoredCore, restoreState != .searching else { return restoreState != nil }
        let before = restoreState
        restoreState = .searching
        restoreState = await readBackup(core, manual: true) ?? before
        return restoreState != nil
    }

    /// Nil when no restore is pending; `locked` when the identity stayed closed.
    /// `manual`: the user asked again.
    private func readBackup(_ core: CoreService, manual: Bool) async -> RestoreState? {
        var answer: RestoreState?
        repeat {
            guard await openIfClosed(core) else { return .locked }
            answer = await RestoreState.read(from: core, manual: manual) { [weak self] in self?.rescuing = $0 }
            // Closed just before the read: once open, it is asked again.
        } while answer == .locked && closed
        // Refused at the lock step: "Try again" asks for the identity.
        if answer == .locked { closed = true }
        return answer
    }

    /// Reading the backup needs the identity open, and the core does not ask
    /// for it: without it, it answers as a device that does not hold it.
    private func openIfClosed(_ core: CoreService) async -> Bool {
        guard closed else { return true }
        // Before the wait: the app left meanwhile closes it again, and counts.
        closed = false
        guard await reopen(core) else {
            closed = true
            return false
        }
        return true
    }

    func recover() async -> CoreService? {
        guard !busy else { return nil }
        busy = true
        defer { busy = false }
        let phrase = recoveryPhrase
        let name = deviceName.trimmingCharacters(in: .whitespaces)
        do {
            let device = try await DeviceCall.run("recover") {
                try DeviceFactory.recover(phrase: phrase, deviceName: name)
            }
            NotificationQuestion.owe(in: defaults)
            DevicesModel.forgetHandover(in: defaults)
            markPhraseConfirmed()
            clearRecoveryWords()
            return CoreService.app(device)
        } catch BarkingError.InvalidInput {
            errorText = "These 24 words do not match an identity."
            return nil
        } catch {
            errorText = "Something went wrong. Your data is safe."
            return nil
        }
    }
}
