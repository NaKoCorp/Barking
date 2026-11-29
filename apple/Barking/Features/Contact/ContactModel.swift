import BarkingKit
import Foundation
import Observation

/// Safety code and contact page (screen 6, spec §5.6).
@MainActor @Observable
final class ContactModel {
    let contact: String
    private let core: CoreService
    private(set) var name = ""
    private(set) var alias = ""
    private(set) var groups: [String] = []
    private(set) var verified = false
    private(set) var justVerified = false
    private(set) var mismatched = false
    /// The core did not record the last mark or unmark: the screen says so.
    private(set) var saveFailed = false
    /// The contact's devices, from its card.
    private(set) var devices: [MyDeviceInfo] = []
    /// The last invitation sent to the contact (design decision 6).
    private(set) var invite: InviteStatus = .none
    /// When a resend becomes possible: 24 h after the last invitation, or
    /// the core's own answer to a resend that came too soon.
    private(set) var retryAt: Date?
    /// The last resend failed for another reason than "too soon" or "too large".
    private(set) var resendFailed = false
    /// The card is too large for an invitation: a retry cannot help, the
    /// contact must scan my code instead.
    private(set) var resendTooLarge = false
    private let now: () -> Date

    init(contact: String, core: CoreService, now: @escaping () -> Date = Date.init) {
        self.contact = contact
        self.core = core
        self.now = now
    }

    /// A day between two invitations, as the core counts it.
    static let inviteInterval: UInt64 = 86_400

    /// The page's title: the contact's name (invitations/rescue §11.1);
    /// "Safety code" until it is read, since an empty title leaves iOS 26
    /// without a bar.
    func title(bundle: Bundle = .main, locale: Locale = .current) -> String {
        name.isEmpty ? String(localized: "Safety code", bundle: bundle, locale: locale) : name
    }

    /// Whole hours from `now` to `date`, rounded up and never under 1.
    nonisolated static func hours(until date: Date, now: Date) -> Int {
        max(1, Int((date.timeIntervalSince(now) / 3600).rounded(.up)))
    }

    /// "Resend possible in 6 h": the contact page and the conversation
    /// banner say the wait in the same words.
    nonisolated static func resendWait(hours: Int, bundle: Bundle = .main, locale: Locale = .current) -> String {
        let countdown = String(localized: "\(hours) h", bundle: bundle, locale: locale)
        return String(localized: "Resend possible in \(countdown)", bundle: bundle, locale: locale)
    }

    /// The line after an add whose invitation came too soon: when the
    /// resend opens. Without the invitation's date (its read failed), the
    /// former sentence.
    func tooSoonText(bundle: Bundle = .main, locale: Locale = .current) -> String {
        guard let hours = hoursUntilRetry else {
            return String(localized: "Invitation already sent less than 24 h ago. You can resend it from their page.",
                          bundle: bundle, locale: locale)
        }
        return Self.resendWait(hours: hours, bundle: bundle, locale: locale)
    }

    /// After an add whose invitation failed or could not fit, the page has
    /// one action, the banner's "Show my code": the section's send button
    /// waits until an invitation is recorded (a later visit, or one sent
    /// from another device).
    func offersInviteButton(after result: AddContactModel.InviteResult?) -> Bool {
        switch result {
        case .failed, .tooLarge: invite != .none
        case .sent, .tooSoon, nil: true
        }
    }

    var resendAllowed: Bool { retryAt.map { $0 <= now() } ?? true }

    /// The whole hours until a resend, rounded up and never under 1; nil
    /// once it is allowed.
    var hoursUntilRetry: Int? {
        guard let retryAt, !resendAllowed else { return nil }
        return Self.hours(until: retryAt, now: now())
    }

    /// The section is always there: an invitation can always be sent
    /// (again), within the 24 h cap. A contact who deleted me is never
    /// told to me, so "Accepted" must not close the door.
    var showsInvite: Bool { true }

    /// What the invitation button does, from the last invitation's state.
    enum InviteAction: Equatable {
        /// No invitation yet.
        case send
        /// Sent, answered or not: the same invitation again.
        case resend
        /// Accepted: for a contact who may have deleted me since.
        case inviteAgain
    }

    var inviteAction: InviteAction {
        switch invite {
        case .none: .send
        case .sent, .unanswered: .resend
        case .accepted: .inviteAgain
        }
    }

    private static func date(_ secs: UInt64) -> Date { Date(timeIntervalSince1970: TimeInterval(secs)) }

    /// The first four groups of the fingerprint: `zab2 2ccf · kzfa fsms`.
    var fingerprintShort: String { FingerprintFormat.grouped(contact, form: .short) }

    func load() async {
        if let c = try? await core.contacts().first(where: { $0.fingerprint == contact }) {
            name = c.alias ?? c.displayName
            alias = c.alias ?? ""
            verified = c.verified
        }
        groups = (try? await core.safetyNumber(for: contact)) ?? []
        devices = (try? await core.contactDevices(contact)) ?? []
        await loadInvite()
    }

    /// While the page is open the invitation may be answered or sent from
    /// another device: `.contacts`, and the end of any sync (`.network`: an
    /// acceptance alone brings no message, so no `.contacts`), reload its
    /// state, and only it (the alias being typed stays).
    func handle(_ change: CoreChange) async {
        if change == .contacts || change == .network { await loadInvite() }
    }

    private func loadInvite() async {
        guard let status = try? await core.inviteStatus(contact) else { return }
        invite = status
        switch status {
        case .sent(let at), .unanswered(let at):
            // A later date the core gave with `TooSoon` stays.
            let fromStatus = Self.date(at + Self.inviteInterval)
            retryAt = retryAt.map { max($0, fromStatus) } ?? fromStatus
        case .none, .accepted: retryAt = nil
        }
    }

    /// Sends the invitation again; the core says when a resend comes too soon.
    func resend() async {
        do {
            try await core.invite(contact)
            resendFailed = false
            resendTooLarge = false
            // Holds even if the reload below fails.
            retryAt = now().addingTimeInterval(TimeInterval(Self.inviteInterval))
            await loadInvite()
        } catch BarkingError.TooSoon(let at) {
            resendFailed = false
            resendTooLarge = false
            retryAt = Self.date(at)
        } catch let e as BarkingError where e.isCardTooLarge {
            resendFailed = false
            resendTooLarge = true
        } catch {
            resendFailed = true
            resendTooLarge = false
        }
    }

    func match() async {
        guard (try? await core.markVerified(contact)) != nil else { saveFailed = true; return }
        saveFailed = false
        verified = true
        justVerified = true
        mismatched = false
    }

    func undo() async {
        guard (try? await core.unmarkVerified(contact)) != nil else { saveFailed = true; return }
        saveFailed = false
        verified = false
        justVerified = false
    }

    func mismatch() { mismatched = true }

    func rename(_ newAlias: String) async {
        try? await core.setAlias(contact, alias: newAlias.trimmingCharacters(in: .whitespaces))
        await load()
    }

    func delete() async { try? await core.removeContact(contact) }

    /// Blocks the contact; false if the core did not record it.
    func block() async -> Bool { (try? await core.blockContact(contact)) != nil }
}
