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

/// Where "Disconnect this device" stands, on Chats, Settings and Linked
/// devices: it goes on wherever the person went meanwhile. Shown while
/// `DevicesModel.isDeparting`.
struct DepartureRow: View {
    @Environment(DevicesModel.self) private var devices

    var body: some View {
        switch devices.departure {
        case .idle, .wiped:
            EmptyView()
        case .handingOver(let name):
            progress("Handing over to \(name)…")
        case .sending:
            progress("Sending the request to your other devices…")
        case .erasing:
            progress("Erasing…")
        case .handoverFailed(let name):
            failure("The handover to \(name) did not finish. Nothing was erased: this device is still your admin.", "OK") {
                devices.dismissDeparture()
            }
        case .notSent:
            failure("The request has not left this iPhone yet. Nothing was erased: try again.", "Try again") {
                Task { await devices.finishLeaving() }
            }
        case .wipeFailed:
            failure("Barking could not erase everything. Try again.", "Try again") {
                Task { await devices.retryWipe() }
            }
        case .failed:
            failure("Something went wrong. Your data is safe.", "OK") { devices.dismissDeparture() }
        }
    }

    private func progress(_ text: LocalizedStringKey) -> some View {
        HStack(spacing: 10) {
            ProgressView()
            Text(text).foregroundStyle(Color.fgMuted)
        }
        .accessibilityElement(children: .combine)
    }

    private func failure(_ text: LocalizedStringKey, _ button: LocalizedStringKey,
                         action: @escaping () -> Void) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Banner(kind: .danger, title: text)
            // Borderless: in the list of Chats, the whole row would be the button.
            Button(button, action: action).buttonStyle(.borderless).frame(minHeight: 44)
        }
    }
}
