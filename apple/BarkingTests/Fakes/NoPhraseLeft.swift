import XCTest
@testable import Barking

/// The recovery phrase kept in memory puts a card above the chats of every
/// test that shows them. Called in `setUp`: a phrase that was already there
/// fails by its name; the test runs without it, and it is put back after.
/// The app that hosts the tests is on screen while they run: going through
/// its onboarding by hand leaves one too.
extension XCTestCase {
    @MainActor
    func startWithoutPhrase(line: UInt = #line) {
        let phrase = PhraseMemory.shared.phrase
        let confirmed = UserDefaults.standard.object(forKey: OnboardingModel.confirmedKey)
        // Not `XCTAssertNil`: it would print the words.
        XCTAssertTrue(phrase == nil, "a recovery phrase was left in memory: by a test, or by hand in the app that hosts them", line: line)
        PhraseMemory.shared.phrase = nil
        addTeardownBlock { @MainActor in
            PhraseMemory.shared.phrase = phrase
            UserDefaults.standard.set(confirmed, forKey: OnboardingModel.confirmedKey)
        }
    }
}
