import BarkingKit
import Foundation
import Observation

/// One line of the chats list (screen 3).
struct ChatRow: Identifiable, Equatable {
    var id: String { contact }
    let contact: String
    let name: String
    let verified: Bool
    let lastText: String?
    let lastAt: Date?
    let lastStatus: DeliveryState?
    let unread: Int
    /// The last message is ephemeral: its text never shows here (spec
    /// deletion/ephemeral §5.5).
    var lastEphemeral = false
    /// The last message is a media of this kind number: the list shows the
    /// kind's name in the app's language, not the core's English text.
    var lastMediaKind: UInt8?
    /// What the last message's attachments are (spec partie B): the list
    /// words them, then the caption (`lastText`, empty for a captionless album).
    var lastAttachments: AttachmentPreview?

    /// The row's second line (U-22): the last message ("Disappearing
    /// message" for an ephemeral, its attachments, the kind of a media),
    /// or, with none, the contact's trust (U-20).
    enum Line: Equatable {
        case preview(String), media(UInt8), attachments(AttachmentPreview, caption: String), disappearing, trust(Trust)
    }

    var line: Line {
        if lastEphemeral { return .disappearing }
        if let lastAttachments { return .attachments(lastAttachments, caption: lastText ?? "") }
        if let lastMediaKind { return .media(lastMediaKind) }
        if let lastText, !lastText.isEmpty { return .preview(lastText) }
        return .trust(Trust(verified: verified))
    }

    /// The last message as the second line shows it, in the language of
    /// `bundle`; nil when the line shows something else.
    func preview(bundle: Bundle = .main, locale: Locale = .current) -> String? {
        switch line {
        case .preview(let text): text
        case .media(let kind): MediaKind.previewName(kind, bundle: bundle, locale: locale)
        case .attachments(let p, let caption): Self.attachmentText(p, caption: caption, locale: locale)
        case .disappearing, .trust: nil
        }
    }

    /// The attachments' words in `locale`'s language (BarkingKit's strings,
    /// shared with the notification).
    static func attachmentText(_ p: AttachmentPreview, caption: String, locale: Locale) -> String {
        NotificationContent.attachmentText(p, caption: caption, bundle: NotificationContent.strings(for: locale))
    }
}

@MainActor @Observable
final class ChatsModel {
    private let core: CoreService
    private(set) var rows: [ChatRow] = []
    /// Every pending contact request, hidden ones included.
    private(set) var requests: [ContactRequestInfo] = []
    private(set) var offline = false
    /// Something on this iPhone stopped the last sync: no relay is at fault.
    private(set) var syncFailedHere = false
    /// A sync has ended: `offline` is known, not supposed.
    private(set) var synced = false
    /// The first read has answered: an empty list is really empty.
    private(set) var loaded = false
    var query = ""

    init(core: CoreService) { self.core = core }

    /// The search, shared by chats and requests: `name` contains the query,
    /// ignoring case and accents; an empty query matches everything.
    private func matches(_ name: String) -> Bool {
        let q = query.trimmingCharacters(in: .whitespaces)
        return q.isEmpty || name.range(of: q, options: [.caseInsensitive, .diacriticInsensitive]) != nil
    }

    /// Rows filtered on name and alias, ignoring case and accents.
    var visibleRows: [ChatRow] { rows.filter { matches($0.name) } }

    /// The requests that belong in the list: not hidden.
    private var listedRequests: [ContactRequestInfo] { requests.filter { !$0.hidden } }

    /// Listed requests filtered on their declared name, as `visibleRows`.
    var visibleRequests: [ContactRequestInfo] { listedRequests.filter { matches($0.displayName) } }

    /// The contact is still there (a notification may outlive it): rows are
    /// reloaded first.
    func canOpen(_ contact: String) async -> Bool {
        await reload()
        return rows.contains { $0.contact == contact }
    }

    /// The request is still there, hidden or not (a tapped invitation may
    /// outlive it): requests are reloaded first.
    func canOpenRequest(_ fingerprint: String) async -> Bool {
        await reload()
        return requests.contains { $0.fingerprint == fingerprint }
    }

    /// One line of the list: a chat, or a contact request that is not hidden.
    enum ListItem: Identifiable {
        case chat(ChatRow), request(ContactRequestInfo)

        var id: String {
            switch self {
            case .chat(let row): "chat:\(row.contact)"
            case .request(let r): "request:\(r.fingerprint)"
            }
        }

        fileprivate var date: Date? {
            switch self {
            case .chat(let row): row.lastAt
            case .request(let r): Date(timeIntervalSince1970: TimeInterval(r.lastSeen))
            }
        }
    }

    /// The conversations and the requests not hidden, both searched,
    /// newest first: a conversation by its last message, a request by its
    /// last invitation. A contact without a message has no conversation:
    /// it is listed under Contacts only.
    var items: [ListItem] {
        let dated = visibleRows.filter { $0.lastAt != nil }.map(ListItem.chat)
            + visibleRequests.map(ListItem.request)
        return dated.sorted { ($0.date ?? .distantPast) > ($1.date ?? .distantPast) }
    }

    /// Hidden requests: the Invitations entry shows only when there is one.
    var hiddenCount: Int { requests.count { $0.hidden } }
    /// Hidden requests not seen yet: the entry's "new" dot.
    var hiddenUnseen: Int { requests.count { $0.hidden && $0.unseen } }

    /// Nothing to show at all: no chat, no request in the list. Not the
    /// search's result, as with chats: a search without a match never
    /// shows "No chats yet". Contacts without a message do not count.
    var isEmpty: Bool { !rows.contains { $0.lastAt != nil } && listedRequests.isEmpty }

    /// "No chats yet": once read, with nothing to show.
    var showsEmptyState: Bool { loaded && isEmpty }

    /// Contacts exist, none with a conversation yet: the empty list offers
    /// to pick one rather than to add one.
    var hasContacts: Bool { !rows.isEmpty }

    /// The changes after which the list reads the core again. Request
    /// changes are published as `.contacts`.
    static func reloads(on change: CoreChange) -> Bool {
        switch change {
        case .contacts, .network, .messages, .delivery, .expired: true
        default: false
        }
    }

    func hide(_ fp: String) async {
        try? await core.setRequestHidden(fp, hidden: true)
        await reload()
    }

    func reload() async {
        let last = await core.lastSync
        syncFailedHere = last?.failedLocally ?? false
        offline = last.map { !$0.networkUp && !$0.failedLocally } ?? false
        synced = last != nil
        // A failed read keeps the last list rather than blanking it.
        if let requests = try? await core.requests() { self.requests = requests }
        guard let summaries = try? await core.chatSummaries() else { return }
        var out: [ChatRow] = []
        for s in summaries {
            let c = s.contact
            let last = s.last
            out.append(ChatRow(
                contact: c.fingerprint,
                name: c.alias ?? c.displayName,
                verified: c.verified,
                lastText: last?.body,
                lastAt: last.map { Date(timeIntervalSince1970: TimeInterval($0.at)) },
                lastStatus: last?.shownState,
                unread: Int(s.unread),
                lastEphemeral: last?.ttlSecs != nil,
                lastMediaKind: last.flatMap { $0.media?.kind ?? $0.mediaUnavailable?.kind },
                lastAttachments: s.attachments))
        }
        rows = out.sorted { ($0.lastAt ?? .distantPast) > ($1.lastAt ?? .distantPast) }
        loaded = true
    }

    /// Deletes the conversation, not the contact: every message with
    /// `contact` goes, on my devices only (`deleteMessages`); the contact
    /// stays under Contacts. False when the core refused.
    @discardableResult
    func deleteConversation(_ contact: String) async -> Bool {
        var deleted = false
        if let ids = try? await core.messages(with: contact).map(\.id) {
            deleted = ids.isEmpty ? true : (try? await core.deleteMessages(ids)) != nil
        }
        await reload()
        return deleted
    }
}

/// Adding a contact (spec §5.3): scan, link, confirmation.
@MainActor @Observable
final class AddContactModel {
    enum AddError: Equatable {
        case notACard, ownCard, blocked, failed
        /// A `barking1:` or `barking2:` card (an old format): refused, a new one is needed.
        case staleCard
        /// A device of the card already belongs to this contact (spec B4):
        /// its declared name and fingerprint, for `DeclaredName.quoted`.
        case deviceTaken(name: String, fingerprint: String)
    }
    /// What came of the invitation sent with the add (design decision 5).
    /// `failed`: any other error; the add stands and the page says so.
    /// What came of the invitation sent with the add. `tooSoon` carries the
    /// core's date for the next one, which the contact page says.
    enum InviteResult: Equatable { case sent, tooLarge, tooSoon(retryAt: UInt64), failed, staleCard }

    private let core: CoreService
    private(set) var preview: CardPreview?
    private(set) var error: AddError?
    private var bytes: Data?
    private var text: String?
    /// An add is running: Add shows its spinner and ignores taps.
    private(set) var isAdding = false
    /// The contact just added: the sheet then shows its safety code.
    private(set) var added: String?
    /// The contact just added, for that page; nil when it could not be read.
    private(set) var known: KnownContact?
    /// Send an invitation with the add. Not remembered: on for every add.
    var sendsInvitation = true
    /// What came of the invitation sent with the last add; nil when none
    /// was asked for.
    private(set) var inviteResult: InviteResult?

    init(core: CoreService) { self.core = core }

    /// A QR code's bytes: a binary card, else a card link in text. `text` is
    /// the scanner's own decoding: VisionKit's raw symbol of a large link QR
    /// can decode short on an iPhone while its text is whole.
    func scanned(_ data: Data, text scannerText: String? = nil) async {
        let texts = [String(data: data, encoding: .utf8), scannerText].compactMap { $0 }
        if texts.contains(where: Self.isOldCard) { oldCard(); return }
        if let p = try? inspectCard(bytes: data) {
            await show(p)
            if preview != nil { bytes = data; text = nil }
            return
        }
        let candidates = [String(data: data, encoding: .utf8), scannerText].compactMap { $0 }
        if let link = candidates.lazy.compactMap(Self.cardText(inLink:))
            .first(where: { (try? inspectCardText(text: $0)) != nil }) {
            await opened(link: link)
        } else {
            await show(nil)
        }
    }

    /// A QR code's text (any mode): only a card link (`barking://card#…` or
    /// its universal link) is a card.
    func scannedText(_ s: String) async {
        if Self.isOldCard(s) { oldCard(); return }
        guard let link = Self.cardText(inLink: s) else { await show(nil); return }
        await opened(link: link)
    }

    /// The card text of a `barking://card#…` link, or of its universal link
    /// (`AppLink`).
    private static func cardText(inLink link: String) -> String? {
        let s = AppLink.appScheme(link)
        let prefix = "barking://card#"
        return s.hasPrefix(prefix) ? String(s.dropFirst(prefix.count)) : nil
    }

    /// A card of an old format, bare or in a link: the core refuses it
    /// (barking-core `OLD_CARD_PREFIXES`).
    private static func isOldCard(_ s: String) -> Bool {
        let body = (cardText(inLink: s) ?? s).trimmingCharacters(in: .whitespacesAndNewlines)
        return ["barking1:", "barking2:"].contains { body.hasPrefix($0) }
    }

    private func oldCard() {
        preview = nil
        bytes = nil
        text = nil
        error = .staleCard
    }

    func opened(link: String) async {
        if Self.isOldCard(link) { oldCard(); return }
        await show(try? inspectCardText(text: link))
        if preview != nil { text = link; bytes = nil }
    }

    private func show(_ p: CardPreview?) async {
        guard let p else { preview = nil; error = .notACard; return }
        if p.fingerprint == (try? await core.fingerprint()) {
            preview = nil
            error = .ownCard
            return
        }
        error = nil
        preview = p
    }

    /// Adds the previewed card; a second call while one runs does nothing.
    func add(alias: String) async -> Bool {
        guard !isAdding, preview != nil else { return false }
        isAdding = true
        defer { isAdding = false }
        let invites = sendsInvitation
        inviteResult = nil
        let a = alias.trimmingCharacters(in: .whitespaces)
        do {
            var fp: String?
            if let bytes {
                fp = try await core.addContact(card: bytes, alias: a.isEmpty ? nil : a)
            } else if let text {
                fp = try await core.addContact(text: text, alias: a.isEmpty ? nil : a)
            }
            // Before the invitation, whose sync takes the database: a read
            // that begins just then waits for it, and gives up (`Locked`).
            if let contact = try? await core.contacts().first(where: { $0.fingerprint == fp }) {
                known = KnownContact(name: contact.alias ?? contact.displayName, verified: contact.verified)
            }
            // The invitation is settled before `added` is set: the safety
            // code then opens with its notice, not one that pops in.
            if invites, let fp { inviteResult = await invite(fp) }
            added = fp
            preview = nil
            return true
        } catch BarkingError.ContactBlocked {
            self.error = .blocked
            return false
        } catch BarkingError.DeviceTaken(let name, let fingerprint) {
            self.error = .deviceTaken(name: name, fingerprint: fingerprint)
            return false
        } catch {
            self.error = .failed
            return false
        }
    }

    /// Never fails the add: an invitation that did not go is said on the
    /// page that follows, never read as sent.
    private func invite(_ fp: String) async -> InviteResult {
        do {
            try await core.invite(fp)
            return .sent
        } catch BarkingError.TooSoon(let at) {
            return .tooSoon(retryAt: at)
        } catch let e as BarkingError where e.isCardTooLarge {
            return .tooLarge
        } catch BarkingError.StaleCard {
            return .staleCard
        } catch {
            return .failed
        }
    }

    func reset() { preview = nil; error = nil; bytes = nil; text = nil; added = nil; known = nil; inviteResult = nil }
}

extension BarkingError {
    /// The card does not fit in an invitation: `CoreError::TooLarge`, as the
    /// FFI words it. A retry never helps; showing the code does.
    var isCardTooLarge: Bool {
        if case .InvalidInput(let detail) = self { return detail == "data too large" }
        return false
    }
}
