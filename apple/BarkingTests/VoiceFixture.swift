import Foundation
@testable import Barking

/// A recorded voice for tests (plan Task 3): `SampleVoice`'s rising 440 Hz
/// tone in the recording format, written at test time, never committed.
enum VoiceFixture {
    /// Writes `<dir>/<UUID>.m4a` and returns its URL.
    static func write(seconds: Double, silent: Bool = false, to dir: URL) throws -> URL {
        let url = dir.appending(path: "\(UUID().uuidString).m4a")
        try SampleVoice.write(seconds: seconds, to: url, silent: silent)
        return url
    }
}
