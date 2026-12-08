import Foundation
@testable import Barking

/// A continued-processing task a test drives: its progress is read, its
/// expiry played, its completions counted.
@MainActor
final class FakeContinuedTask: ContinuedTask {
    let progress = Progress()
    var expirationHandler: (() -> Void)?
    /// Each `complete(success:)`, in order.
    private(set) var completions: [Bool] = []
    /// Each subtitle shown, in order.
    private(set) var subtitles: [String] = []

    func complete(success: Bool) { completions.append(success) }

    func show(subtitle: String) { subtitles.append(subtitle) }
}

/// A stand-in for `ContinuedCompression.systemSubmit`: it keeps each
/// request and launches its task at once (or when `launchDeferred` is
/// called, while `deferred`), or refuses them all.
@MainActor
final class FakeSubmit {
    struct Refused: Error {}

    private(set) var identifiers: [String] = []
    private(set) var titles: [String] = []
    private(set) var tasks: [FakeContinuedTask] = []
    var refusing = false
    var deferred = false
    private var waiting: [@MainActor (any ContinuedTask) -> Void] = []

    /// Launches the oldest deferred request's task.
    func launchDeferred() -> FakeContinuedTask? {
        guard !waiting.isEmpty else { return nil }
        let launched = FakeContinuedTask()
        tasks.append(launched)
        waiting.removeFirst()(launched)
        return launched
    }

    var submit: ContinuedCompression.Submit {
        { [self] identifier, title, handler in
            identifiers.append(identifier)
            titles.append(title)
            if refusing { throw Refused() }
            if deferred { return waiting.append(handler) }
            let launched = FakeContinuedTask()
            tasks.append(launched)
            handler(launched)
        }
    }
}
