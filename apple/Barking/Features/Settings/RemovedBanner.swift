import BarkingKit
import SwiftUI

/// Whether this device was removed from the account. One for the app, beside
/// its core: an empty view never runs its task, so the banner cannot watch
/// for itself, and an erase that failed on one screen is known on the others.
@MainActor @Observable
final class RemovalWatch {
    private(set) var removed = false
    /// The first read has answered: not removed is known, not supposed.
    private(set) var answered = false
    /// The last erase did not finish: only "Try again" is left.
    private(set) var wipeFailed = false
    private var erasing = false
    private let core: CoreService

    init(core: CoreService) {
        self.core = core
    }

    /// Reads now, then after each sync: a new device list arrives with one.
    func watch() async {
        await load()
        // A sync starting changes nothing yet: its end says `.network`.
        for await change in await core.changes where change != .syncStarted { await load() }
    }

    /// A failed read keeps what was known: a removal never lifts for an
    /// error, nor because the core is closed after a failed erase.
    func load() async {
        guard let read = try? await Read(info: core.removed()) else { return }
        removed = read.info != nil
        answered = true
    }

    /// `try?` alone would make an error and "not removed" the same `nil`.
    private struct Read {
        let info: RemovedInfo?
    }

    /// One erase at a time. One that fails stays here: the welcome screen
    /// would offer a new identity the leftover marker could erase.
    func reset(_ erase: () async throws -> Void) async {
        guard !erasing else { return }
        erasing = true
        defer { erasing = false }
        do {
            try await erase()
        } catch {
            wipeFailed = true
        }
    }
}

/// This device was removed from the account by a newer device list (a
/// recovery from the 24 words elsewhere): it can still read, not send.
/// "Reset this device" erases it and goes back to the welcome screen. Shown
/// while `RemovalWatch.removed`.
struct RemovedBanner: View {
    @Environment(RemovalWatch.self) private var removal
    @Environment(AppRouter.self) private var router
    @State private var confirming = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Banner(kind: .danger, title: "This device was removed from your account",
                   message: "It can still read, but no longer send. Reset it, then link it again from your administrator device.")
            if removal.wipeFailed {
                Banner(kind: .danger, title: "Barking could not erase everything. Try again.")
            }
            // Outlined in `danger`, never system red (U-2); the first tap asks.
            DangerButton(removal.wipeFailed ? "Try again" : "Reset this device") {
                if removal.wipeFailed { reset() } else { confirming = true }
            }
        }
        .confirmationDialog("Reset this device", isPresented: $confirming, titleVisibility: .visible) {
            Button("Reset this device", role: .destructive) { reset() }
        } message: {
            Text("Its chats and history will be erased.")
        }
    }

    /// The core stops first: no sync may write to the files being erased.
    private func reset() {
        Task { await removal.reset { try await router.eraseAndRestart() } }
    }
}

/// "Disconnect this device" could not erase everything. The core is closed,
/// so only "Try again" is left: said wherever the person went meanwhile.
/// Shown while `DevicesModel.departure` is `.wipeFailed`.
struct EraseFailedBanner: View {
    @Environment(DevicesModel.self) private var devices

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Banner(kind: .danger, title: "Barking could not erase everything. Try again.")
            Button("Try again") { Task { await devices.retryWipe() } }.frame(minHeight: 44)
        }
    }
}
