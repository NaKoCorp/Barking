import BarkingKit
import Foundation
import Observation

/// One line of the Contacts tab: who, whether their code was compared, and
/// the invitation I sent them (invitations/rescue spec §11.1).
struct ContactRow: Identifiable, Equatable {
    var id: String { fingerprint }
    let fingerprint: String
    let name: String
    let verified: Bool
    /// The core's line: the invitation's state, "Accepted" for 7 days.
    var inviteLine: InviteLine = .none

    /// The invitation is sent or unanswered: its answer may come with a sync.
    var awaitsAnswer: Bool {
        switch inviteLine {
        case .sent, .unanswered: true
        case .none, .accepted: false
        }
    }

    /// How long "Accepted" stays under the name, from when I learned it.
    static let acceptedShownFor: TimeInterval = 7 * 86_400

    /// The line under the name, with the contact page's texts: "Invitation
    /// sent · 2 h ago", "No answer · sent 8 d ago", "Accepted"; nil without
    /// one. "Accepted" also goes here after 7 days, for a list left open
    /// past them (the core drops it only at the next read). No "resend":
    /// the row is a link and carries no action.
    func inviteText(now: Date, bundle: Bundle = .main, locale: Locale = .current) -> String? {
        func ago(_ at: UInt64) -> String {
            RequestHistory.relative(Date(timeIntervalSince1970: TimeInterval(at)), now: now, locale: locale)
        }
        switch inviteLine {
        case .none: return nil
        case .sent(let at): return String(localized: "Invitation sent · \(ago(at))", bundle: bundle, locale: locale)
        case .unanswered(let at): return String(localized: "No answer · sent \(ago(at))", bundle: bundle, locale: locale)
        case .accepted(let at):
            guard now.timeIntervalSince1970 < TimeInterval(at) + Self.acceptedShownFor else { return nil }
            return String(localized: "Accepted", bundle: bundle, locale: locale)
        }
    }
}

/// The Contacts tab: every contact, with or without a conversation, in
/// name order. Deleting a contact happens here or on its page, never by
/// deleting a conversation.
@MainActor @Observable
final class ContactsModel {
    private let core: CoreService
    private(set) var rows: [ContactRow] = []
    /// The first read has answered: an empty list is really empty.
    private(set) var loaded = false
    /// Every contact request, hidden ones too (invitations/rescue §11.2).
    private(set) var requests: [ContactRequestInfo] = []
    var query = ""

    init(core: CoreService) { self.core = core }

    /// "No contacts yet": once read, with no contact.
    var showsEmptyState: Bool { loaded && rows.isEmpty }
    /// The Invitations entry shows from the first request, hidden or not.
    var showsInvitations: Bool { !requests.isEmpty }
    /// Every request, the entry's count.
    var invitationCount: Int { requests.count }
    /// Requests not seen yet: the entry's "new" dot.
    var invitationUnseen: Int { requests.count { $0.unseen } }

    /// What the list knows of a contact, for its page.
    func known(_ fingerprint: String) -> KnownContact? {
        rows.first { $0.fingerprint == fingerprint }.map { KnownContact(name: $0.name, verified: $0.verified) }
    }

    /// Rows whose name contains the query, ignoring case and accents.
    var visibleRows: [ContactRow] {
        let q = query.trimmingCharacters(in: .whitespaces)
        guard !q.isEmpty else { return rows }
        return rows.filter { $0.name.range(of: q, options: [.caseInsensitive, .diacriticInsensitive]) != nil }
    }

    /// The contacts change with an add, a removal, a rename, a block or a
    /// verification: all published as `.contacts`, as are request changes. An acceptance of my
    /// invitation brings no message, only the end of a sync (`.network`):
    /// that reloads only while some invitation waits for an answer.
    func reloads(on change: CoreChange) -> Bool {
        switch change {
        case .contacts: true
        case .network: rows.contains { $0.awaitsAnswer }
        default: false
        }
    }

    func reload() async {
        // A failed read keeps the last list rather than blanking it.
        if let requests = try? await core.requests(), requests != self.requests { self.requests = requests }
        guard let contacts = try? await core.contacts() else { return }
        let fresh = contacts
            .map {
                ContactRow(fingerprint: $0.fingerprint, name: $0.alias ?? $0.displayName, verified: $0.verified,
                           inviteLine: $0.inviteLine)
            }
            .sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
        // The same list redraws nothing (a sync's end usually changes nothing).
        if fresh != rows { rows = fresh }
        if !loaded { loaded = true }
    }

    func delete(_ fingerprint: String) async {
        try? await core.removeContact(fingerprint)
        await reload()
    }
}
