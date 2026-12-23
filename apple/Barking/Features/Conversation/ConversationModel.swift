import BarkingKit
import Foundation
import Observation
import SwiftUI

/// One conversation (screen 4, spec §5.5). The rows are loaded whole on
/// opening and on `.messages`; a state change patches only the rows it
/// names (spec Lot M §6.3).
@MainActor @Observable
final class ConversationModel {
    struct Item: Identifiable, Equatable {
        let id: Int64
        let outgoing: Bool
        let text: String
        let at: Date
        /// Delivery of a sent message; nil for a received message, or one
        /// sent from another of my devices.
        var delivery: Delivery?
        /// Shown at Send, before the core has the row (negative id): no
        /// details, delete or retry yet.
        var local = false
        /// What this message answers; nil when it is not a reply.
        var quote: Quote?
        /// The emoji under it, ordered by the core.
        var reactions: [ReactionChip] = []
        /// A placeholder for content this version cannot read.
        var needsUpdate = false
        /// Send state of my reactions toward the contact; nil without a
        /// tracked send (the chip then keeps the neutral look).
        var myReactionState: DeliveryState?
        /// The delay of an ephemeral, in seconds; nil for a plain message.
        var ttl: UInt32?
        /// When it was first seen (Unix seconds); nil while it waits.
        var seenAt: UInt64?
        /// When the core erases it (Unix seconds). While unseen, only the
        /// 7-day ceiling.
        var expireAt: UInt64?
        /// The GIF this message is (its `text` then reads "GIF"); nil for a
        /// text. Its media is never here: the bubble holds it while shown.
        var gif: MediaInfo?
        /// The photos (and other attachments) of this message, in album
        /// order; its `text` is then their caption (spec partie C).
        var attachments: [AttachmentInfo] = []
        /// My album while its photos are prepared, before the core has them:
        /// their sizes reserve the bubble at its final shape at once.
        var preparing: [LocalItem]?
        /// The local row this core row took over (my album, once the core
        /// had it): its bubble keeps that place and identity on screen.
        var shownAs: Int64?
        /// My album handed to the core, its row not read yet: nothing is
        /// left to cancel, and no compression's progress to show.
        var handedOver = false

        /// The bubble's identity in the list: the local row's for the core
        /// row that replaced it, so the hand-over moves nothing.
        var rowKey: Int64 { shownAs ?? id }

        /// The album's one state; nil for a message without attachments.
        var phase: AlbumPhase? {
            if let preparing { return handedOver ? .preparing(progress: nil) : AlbumPhase.preparing(preparing) }
            return attachments.isEmpty ? nil : AlbumPhase.of(attachments, preparing: false)
        }

        /// What a list, a quote or a banner shows of an album: "3 photos ·
        /// Plage" (`caption`: its own by default); nil for a message without
        /// attachments.
        func attachmentText(caption: String? = nil, bundle: Bundle = .main, locale: Locale = .current) -> String? {
            let kinds: [AttachmentKind] = preparing?.map(\.kind)
                // A kind this version does not know reads as a file, as the chats list does.
                ?? attachments.map { $0.kind ?? .file }
            guard let first = kinds.first else { return nil }
            let preview = AttachmentPreview(kind: first, count: UInt8(clamping: kinds.count),
                                            mixed: Set(kinds).count > 1)
            return NotificationContent.attachmentText(preview, caption: caption ?? text,
                                                      bundle: NotificationContent.strings(for: locale))
        }

        /// Seconds left before it disappears at `now`: the whole delay while
        /// unseen (the countdown has not started), else until `expireAt`.
        /// nil for a plain message.
        func remaining(at now: Date) -> Int? {
            guard let ttl else { return nil }
            guard seenAt != nil, let expireAt else { return Int(ttl) }
            return Int(expireAt) - Int(now.timeIntervalSince1970.rounded(.down))
        }

        /// An ephemeral not seen yet: reported once on screen.
        var awaitsSeen: Bool { ttl != nil && seenAt == nil && !local }

        /// A local row (not in the core yet) or a placeholder can be neither
        /// replied to, reacted to, nor copied.
        var canReplyOrReact: Bool { !local && !needsUpdate }

        /// Copy is not offered on an ephemeral (the pasteboard would keep
        /// its text after the message is erased), nor on a GIF (its text is
        /// only the word "GIF"), nor on an album without a caption (an
        /// album's copy is its caption).
        var canCopy: Bool {
            canReplyOrReact && ttl == nil && gif == nil && (attachments.isEmpty || !text.isEmpty)
        }

        /// The state under the bubble; nil shows the time only.
        var state: DeliveryState? { outgoing ? delivery?.state : nil }

        /// My album not sent yet: its photos preparing, uploading, or an
        /// upload that failed (my file still here). The core records its
        /// delivery when it seals it, so no record here does not mean it
        /// was sent from another of my devices.
        var awaitsUpload: Bool {
            guard outgoing, delivery == nil else { return false }
            return preparing != nil || AlbumPhase.awaitsUpload(attachments)
        }
    }

    /// What the banner above the messages says.
    enum Notice: Equatable {
        /// After a deletion, when the core did not do what the confirmation said (§6.7).
        case deleted(DeleteBanner.Message)
        /// The deletion wrote nothing (§9).
        case deleteFailed
        /// A retry found no device of the contact to seal for (§9).
        case noReachableDevice(name: String)
        /// The contact's card is too old to write to them: nothing was sent.
        /// Stays until the next action; only a new card helps.
        case staleCard
        /// A reaction was refused: 20 emoji of mine on the message at most.
        case reactionTooMany
        /// A reaction was not saved (the emoji or the message is gone, or the core failed).
        case reactionFailed
        /// A manual resend of my reaction failed; the reaction itself is saved.
        case reactionResendFailed
        /// The contact was removed meanwhile; nothing can be sent to them.
        case contactRemoved
        /// "Resend" of the pending invitation failed (not "too soon").
        case inviteFailed
        /// No item of an album sent could be prepared: nothing went. Says
        /// the reason of the last one.
        case notPrepared(PreparationFailure)
        /// None of the photos picked could be handed over by the system.
        case photosNotLoaded
        /// My card no longer fits in an invitation: a resend cannot help.
        case inviteTooLarge

        /// The notice's one action is "Show my code" (R37).
        var offersMyCode: Bool { self == .inviteTooLarge }

        /// What the banner says, spoken when it appears.
        func text(bundle: Bundle = .main, locale: Locale = .current) -> String {
            switch self {
            case .deleted(let message): message.string(bundle: bundle, locale: locale)
            case .deleteFailed:
                String(localized: "Deletion failed. Nothing has changed.", bundle: bundle, locale: locale)
            case .noReachableDevice(let name):
                String(localized: "\(name) has no reachable device left. The message can’t be sent again.",
                       bundle: bundle, locale: locale)
            case .staleCard:
                String(localized: "This card is too old. Ask for a new one.", bundle: bundle, locale: locale)
            case .reactionTooMany:
                String(localized: "You can react with 20 emoji at most on one message.", bundle: bundle, locale: locale)
            case .reactionFailed:
                String(localized: "Reaction not saved. Try again.", bundle: bundle, locale: locale)
            case .reactionResendFailed:
                String(localized: "Couldn't resend the reaction.", bundle: bundle, locale: locale)
            case .contactRemoved:
                String(localized: "This contact was removed. Nothing can be sent to them.", bundle: bundle, locale: locale)
            case .inviteFailed:
                String(localized: "Not sent. Try again in a moment.", bundle: bundle, locale: locale)
            case .inviteTooLarge:
                String(localized: "Your card is too large for an invitation", bundle: bundle, locale: locale)
            case .notPrepared(let reason): reason.message(bundle: bundle, locale: locale)
            case .photosNotLoaded:
                String(localized: "Couldn’t load the photos", bundle: bundle, locale: locale)
            }
        }
    }

    static let maxBytes = 4000
    static let counterFrom = 3500
    /// The quick row of the reaction picker.
    static let frequentEmoji = ["👍", "❤️", "😂", "😮", "😢", "🙏"]
    /// Emoji of mine on one message at most (the core refuses more).
    static let maxReactions = 20
    /// Characters of the original the reply banner shows.
    static let bannerChars = 60

    let contact: String
    private let core: CoreService
    /// Prepares and sends albums for the whole app; nil where none is
    /// wired (most tests).
    private let sender: AttachmentSender?
    /// The voice drafts, pruned of contacts that are gone when the
    /// conversation loads; nil where none is wired (most tests).
    @ObservationIgnored private let voiceDrafts: VoiceDraftStore?
    /// The local row of each album of mine the sender holds: its id here
    /// (negative) and when it was sent.
    @ObservationIgnored private var localAlbums: [UUID: (id: Int64, at: Date)] = [:]
    /// My albums the core took, by message id, whose local row stays until a
    /// read shows the core's row (final review M5): the row, and the reads
    /// started by then (one started later without the row means it is gone).
    @ObservationIgnored private var handingOver: [Int64: (row: Item, after: Int)] = [:]
    /// The local row each of my albums' core rows took over (`Item.shownAs`).
    @ObservationIgnored private var replaced: [Int64: Int64] = [:]
    /// Reads of the messages started (`reload`).
    @ObservationIgnored private var reads = 0
    private(set) var items: [Item] = []
    /// The history was read once: no message then means an empty
    /// conversation, not one still loading.
    private(set) var loaded = false
    private(set) var name = "" {
        // A renamed contact: the changed-device line says the new name too.
        didSet { if name != oldValue { deviceChangedText = deviceChangedLine(bundle: language.bundle, locale: language.locale) } }
    }
    private(set) var verified = false
    /// What the header says (U-20).
    var trust: Trust { Trust(verified: verified) }
    private(set) var keyChanged = false
    /// Since when NakoCorp excludes this contact (`YYYY-MM-DD`, anti-abuse
    /// spec §6.6): the conversation stays readable, nothing can be sent.
    private(set) var excludedSince: String?
    var excluded: Bool { excludedSince != nil }
    /// My own identity is excluded (§6.6): nothing can be sent, to anyone.
    private(set) var identityExcluded = false
    /// The composer gives way to a note: one of the two is excluded.
    var sendingClosed: Bool { excluded || identityExcluded }
    /// The contact's latest device change of the last 7 days (§7.7): a
    /// quiet line, not a warning, since the root key did not change.
    private(set) var deviceChangedAt: Date?
    /// `deviceChangedLine` in the app's language, built when the change is
    /// read or the language changes, not at every render.
    private(set) var deviceChangedText: String?
    /// How long the changed-device line stays.
    static let deviceChangeShownFor: TimeInterval = 7 * 86_400
    /// The contact was read from the core: until then `verified` says nothing.
    private var contactLoaded = false
    /// For the contact's page; nil until the contact is read.
    var known: KnownContact? { contactLoaded ? KnownContact(name: name, verified: verified) : nil }
    /// Writing to a contact whose safety code was never compared: a warning,
    /// never a block. The key-changed banner says more and replaces it.
    var showsUnverified: Bool { contactLoaded && !verified && !keyChanged }
    private var sending = false
    /// The bubble of the send running: a send can wait seconds on the core
    /// lock while a sync holds it, so it shows at once and survives reloads.
    private var shownAtSend: Item?
    /// The newest core row shown when that send started: a later sent row
    /// with its text is the send's own row, which replaces the bubble.
    private var shownAtSendAfter: Int64 = 0
    private var nextLocalId: Int64 = -1
    /// Rows whose retry is running: a second tap on one does nothing.
    private var retrying: Set<Int64> = []
    /// Rows whose manual reaction resend is running.
    private var retryingReaction: Set<Int64> = []
    /// The conversation is open: from `onAppear` until it is left. A
    /// full-screen cover it presents itself (the preview, the camera, the
    /// viewer) does not leave it (`onDisappear(underCover:)`).
    private(set) var visible = false
    /// One of the conversation's own covers is up: it stays open (its
    /// delay, reply, changes and expiry timer go on), but nothing under the
    /// cover is seen, read or announced.
    private(set) var underCover = false
    /// The core's changes, read from `observeChanges` until the
    /// conversation is left.
    @ObservationIgnored private var changesTask: Task<Void, Never>?
    private(set) var sendError: String?
    /// Said to VoiceOver when it appears: the banner itself is not focused.
    private(set) var notice: Notice? {
        didSet { if let notice, notice != oldValue { announce(notice.text(bundle: language.bundle, locale: language.locale)) } }
    }
    /// Rows whose deletion is running (§9: dimmed, a spinner for the icon).
    private(set) var deleting: Set<Int64> = []
    /// This device was removed from the account: it can no longer send.
    private(set) var removed = false
    var draft = ""
    /// The message the next send answers. Not part of the draft (spec §5.6):
    /// it is kept when a send fails and dropped when its row is gone.
    private(set) var replyingTo: Item?
    /// The kind number of each media row loaded, by id: a quote of one
    /// shows the kind's name.
    @ObservationIgnored private var mediaKinds: [Int64: UInt8] = [:]
    /// The disappearing delay of the next send, in seconds (spec §5.5). Never
    /// part of the draft: it goes back to nil after a send and when the
    /// conversation disappears; a failed send keeps it with the draft.
    var ttl: UInt32?
    /// The row a tapped quote jumped to, lit for `highlightDuration`.
    private(set) var highlighted: Int64?
    var highlightDuration: Duration = .milliseconds(1500)
    private var highlightClear: Task<Void, Never>?
    /// Rows whose reaction change is running: a second tap waits for the first.
    private var reacting: Set<Int64> = []
    /// What the core holds as this conversation's draft, as far as known:
    /// a save only runs when `draft` differs from it.
    private var lastSaved = ""

    /// Bubbles on screen: only their changes are announced (§8).
    private var onScreen: Set<Int64> = []
    private var announcements = DeliveryAnnouncements()
    private var announcementFlush: Task<Void, Never>?
    /// The app's language, set by the view: what is spoken follows the same
    /// override as what is shown.
    var language: (bundle: Bundle, locale: Locale) = (.main, .current) {
        didSet { deviceChangedText = deviceChangedLine(bundle: language.bundle, locale: language.locale) }
    }
    /// Posts a VoiceOver announcement (tests record it).
    var announce: (String) -> Void = { AccessibilityNotification.Announcement($0).post() }
    var now: () -> Date = Date.init

    // MARK: Ephemerals (spec deletion/ephemeral §5.3, §5.5)

    /// The scene is active: seen and the expiry timer only count then.
    private var active = false
    /// The app's lock screen is up: nothing on screen is seen.
    var covered = false {
        didSet { if covered != oldValue { reportSeen() } }
    }
    /// Bubbles more than half inside the visible part of the list.
    private var visibleBubbles: Set<Int64> = []
    /// Gathers what is seen and calls the core at most once a second.
    let seen: SeenTracker
    /// How the seen tracker waits (tests end the wait by hand).
    var seenSleep: @Sendable (Duration) async throws -> Void {
        get { seen.sleep }
        set { seen.sleep = newValue }
    }
    /// Drops the pictures decoded from files whose message is gone.
    var evictImages: @Sendable ([String]) async -> Void = { await AttachmentImages.shared.evict(paths: $0) }
    /// How the expiry timer waits (tests end the wait by hand).
    var expirySleep: @Sendable (Duration) async throws -> Void = { try await Task.sleep(for: $0) }
    /// Sleeps until the next ephemeral is due, then erases it; one at a time.
    private(set) var expiryTimer: Task<Void, Never>?
    /// A due time already past (the core's clock and this one differ):
    /// wait this long rather than spin.
    static let pastDueWait: Duration = .seconds(1)

    init(contact: String, core: CoreService, sender: AttachmentSender? = nil, voiceDrafts: VoiceDraftStore? = nil) {
        self.contact = contact
        self.core = core
        self.sender = sender
        self.voiceDrafts = voiceDrafts
        seen = SeenTracker()
        seen.report = { [weak self] ids in await self?.markSeen(ids) ?? false }
        // The sender is watched from `onAppear`, not here: SwiftUI builds a
        // model at each `ConversationView.init` and keeps only the first,
        // and one thrown away must not take a failure (final review M6).
    }

    /// The banner above the field while replying: who is quoted and the
    /// first line of their text.
    var replyBanner: (name: String, excerpt: String)? { replyBanner() }

    /// The same, with "You" in the language of `bundle` (the app's own
    /// override, not only the device's).
    func replyBanner(bundle: Bundle = .main, locale: Locale = .current) -> (name: String, excerpt: String)? {
        guard let item = replyingTo else { return nil }
        // A media reads as its kind, an album as its photos and caption, in
        // the language asked for.
        let text = item.gif.map { MediaKind.previewName($0.kind, bundle: bundle, locale: locale) }
            ?? item.attachmentText(bundle: bundle, locale: locale) ?? item.text
        let line = text.split(whereSeparator: \.isNewline).first.map(String.init) ?? ""
        return (item.outgoing ? String(localized: "You", bundle: bundle, locale: locale) : name,
                String(line.prefix(Self.bannerChars)))
    }

    /// The warning above the field while a delay is set: when it erases here
    /// and there, and that the contact can still take a screenshot.
    func ephemeralBanner(bundle: Bundle = .main, locale: Locale = .current) -> String? {
        guard let ttl else { return nil }
        let delay = EphemeralDelay(seconds: ttl).longLabel(bundle: bundle, locale: locale)
        let format = bundle.localizedString(
            forKey: "Disappears %1$@ after sending for you, %1$@ after reading for %2$@. %2$@ can take a screenshot.",
            value: nil, table: nil)
        return String(format: format, locale: locale, delay, name)
    }

    /// What the quote of `item` shows: its author ("You" or the contact) and
    /// the start of the original; nil when `item` is not a reply.
    func quoteLine(for item: Item, bundle: Bundle = .main, locale: Locale = .current) -> QuoteLine? {
        guard var quote = item.quote else { return nil }
        // An original that is a media reads as its kind, in the language
        // asked for (the core's excerpt is its English word).
        if quote.excerpt != nil, let id = quote.id, let kind = mediaKinds[id] {
            quote.excerpt = MediaKind.previewName(kind, bundle: bundle, locale: locale)
        } else if quote.excerpt != nil, let id = quote.id,
                  let album = items.first(where: { $0.id == id })?.attachmentText(bundle: bundle, locale: locale) {
            // An album shown here reads as its photos and caption, as the banner.
            quote.excerpt = album
        }
        return QuoteLine(quote: quote,
                         author: quote.authorIsMe ? String(localized: "You", bundle: bundle, locale: locale) : name)
    }

    // MARK: Pending invitation (invitations/rescue spec §10, §11.1)

    /// The contact's invitation line, read with the contact: the cheap gate
    /// of `awaitingAcceptance`, and the date the next resend counts from.
    private(set) var inviteLine: InviteLine = .none
    /// The core says I added this contact and my invitation never went
    /// (R55): never after I accepted theirs, nor for an established contact.
    private(set) var invitationMissing = false
    /// My messages wait for the contact to accept my invitation, as the
    /// core derives it: sent or unanswered, and nothing from the contact
    /// (`MessageDelivery.awaitingAcceptance`). Bubbles On the network then
    /// read "Awaiting acceptance", and the banner shows.
    private(set) var awaitingAcceptance = false
    /// A later resend date than the line gives: after a resend from here,
    /// or the core's own `TooSoon`.
    private var resendHeldUntil: Date?
    /// A resend is under way: a second tap does nothing.
    private var resendingInvite = false
    /// My card no longer fits in an invitation: Resend is not offered again
    /// while the conversation is open (R37).
    private(set) var cardTooLarge = false

    private var invitePending: Bool {
        switch inviteLine {
        case .sent, .unanswered: true
        case .none, .accepted: false
        }
    }

    var showsPendingInvite: Bool { awaitingAcceptance && !removed }

    /// The core says my invitation to a contact I added never went (it
    /// failed or was not sent, R55), and nothing from the contact, neither
    /// a message nor a receipt (R39): my messages cannot reach them until
    /// the invitation goes.
    var showsNoInvitation: Bool {
        guard contactLoaded, loaded, !removed, invitationMissing, inviteLine == .none else { return false }
        return !items.contains { !$0.outgoing || ($0.outgoing && $0.delivery?.state == .received) }
    }

    /// "Resend" is in the banner, enabled or saying when it opens; never
    /// once my card proved too large.
    var offersResend: Bool { !cardTooLarge }

    /// "Léa hasn’t received your invitation".
    func noInvitationTitle(bundle: Bundle = .main, locale: Locale = .current) -> String {
        String(localized: "\(name) hasn’t received your invitation", bundle: bundle, locale: locale)
    }

    /// When a resend becomes possible: 24 h after the last invitation
    /// (`ContactModel.inviteInterval`, as the core counts it), or later.
    private var resendAt: Date? {
        let fromLine: Date? = switch inviteLine {
        case .sent(let at), .unanswered(let at):
            Date(timeIntervalSince1970: TimeInterval(at + ContactModel.inviteInterval))
        case .none, .accepted: nil
        }
        return [fromLine, resendHeldUntil].compactMap { $0 }.max()
    }

    var resendAllowed: Bool { resendAt.map { $0 <= now() } ?? true }

    /// Whole hours until "Resend" opens, never under 1; nil once open.
    var hoursUntilResend: Int? {
        guard let resendAt, !resendAllowed else { return nil }
        return ContactModel.hours(until: resendAt, now: now())
    }

    /// "Resend possible in 6 h", the disabled action's words; nil once open.
    func resendWait(bundle: Bundle = .main, locale: Locale = .current) -> String? {
        hoursUntilResend.map { ContactModel.resendWait(hours: $0, bundle: bundle, locale: locale) }
    }

    /// "Léa hasn’t accepted your invitation yet".
    func pendingInviteTitle(bundle: Bundle = .main, locale: Locale = .current) -> String {
        String(localized: "\(name) hasn’t accepted your invitation yet", bundle: bundle, locale: locale)
    }

    /// Sends the invitation again, once the day is over. A "too soon" from
    /// the core (sent from another device) moves the date; any other
    /// failure is said.
    func resendInvite() async {
        guard offersResend, resendAllowed, !resendingInvite else { return }
        resendingInvite = true
        defer { resendingInvite = false }
        do {
            try await core.invite(contact)
            // Holds even before the contact is read again.
            resendHeldUntil = now().addingTimeInterval(TimeInterval(ContactModel.inviteInterval))
            if notice == .inviteFailed { notice = nil }
            // The invitation is now recorded: the banner follows at once
            // (the core's `.contacts` comes too, when subscribed).
            await refreshContact()
            await refreshAwaiting()
        } catch BarkingError.TooSoon(let at) {
            resendHeldUntil = Date(timeIntervalSince1970: TimeInterval(at))
        } catch let e as BarkingError where e.isCardTooLarge {
            cardTooLarge = true
            notice = .inviteTooLarge
        } catch BarkingError.StaleCard {
            notice = .staleCard
        } catch {
            notice = .inviteFailed
        }
    }

    /// Reads `awaitingAcceptance`. The invitation line gates it at no cost;
    /// while it is pending, the core's answer comes with my latest
    /// message's details (a receipt from the contact closes it). With no
    /// message of mine yet, the line alone says it.
    private func refreshAwaiting() async {
        guard invitePending else { awaitingAcceptance = false; return }
        if let last = items.last(where: { $0.outgoing && !$0.local && $0.delivery != nil }),
           let detail = (try? await core.messageDelivery(last.id)) ?? nil {
            awaitingAcceptance = detail.awaitingAcceptance
        } else {
            // No message of mine, or its details could not be read: the
            // line alone (it may miss a receipt from the contact).
            awaitingAcceptance = invitePending
        }
    }

    var byteCount: Int { draft.utf8.count }
    var lastMessageId: Int64? { items.last?.id }
    var showsCounter: Bool { byteCount >= Self.counterFrom }
    var canSend: Bool {
        !sending && !removed && !sendingClosed && byteCount <= Self.maxBytes
            && !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    func onAppear() async {
        visible = true
        underCover = false
        observeSender()
        takeSenderFailure()
        removed = ((try? await core.removed()) ?? nil) != nil
        await loadDraft()
        await pruneVoiceDrafts()
        await reload()
        await refreshExclusion()
        let changes = (try? await core.keyChanges(since: 0)) ?? []
        keyChanged = !verified && changes.contains { $0.contact == contact }
        await loadDeviceChange()
    }

    private func loadDeviceChange() async {
        let since = UInt64(max(0, now().timeIntervalSince1970 - Self.deviceChangeShownFor))
        let latest = ((try? await core.deviceChanges(since: since)) ?? [])
            .filter { $0.contact == contact && $0.at >= since }.map(\.at).max()
        deviceChangedAt = latest.map { Date(timeIntervalSince1970: TimeInterval($0)) }
        deviceChangedText = deviceChangedLine(bundle: language.bundle, locale: language.locale)
    }

    /// "Léa changed device · 2 d ago", in the app's language; nil without a
    /// recent change.
    func deviceChangedLine(bundle: Bundle = .main, locale: Locale = .current) -> String? {
        guard let deviceChangedAt else { return nil }
        let ago = RequestHistory.relative(deviceChangedAt, now: now(), locale: locale)
        return String(localized: "\(name) changed device · \(ago)", bundle: bundle, locale: locale)
    }

    /// Puts the stored draft in the field, unless something was typed
    /// meanwhile. A removed device keeps no draft.
    private func loadDraft() async {
        guard !removed, draft.isEmpty,
              let stored = (try? await core.draft(contact)) ?? nil else { return }
        lastSaved = stored
        if draft.isEmpty { draft = stored }
    }

    /// No voice draft outlives its contact (plan Decisions "drafts"). The
    /// app also prunes at each `.contacts` change (final review R2).
    private func pruneVoiceDrafts() async {
        await voiceDrafts?.prune(using: core)
    }

    /// Keeps the draft in the core. Silent: a draft too long for a message,
    /// a removed device or a core error saves nothing and says nothing; a
    /// later save tries again. Never while a send runs: the field is empty
    /// then, and the stored text must stay until the send succeeds.
    func saveDraft() async {
        guard !sending else { return }
        await persistDraft()
    }

    private func persistDraft() async {
        guard !removed, byteCount <= Self.maxBytes, draft != lastSaved else { return }
        let text = draft
        if (try? await core.setDraft(contact, text: text)) != nil { lastSaved = text }
    }

    /// Reads the core's changes until the conversation is left; a second
    /// call while they are read does nothing. Not tied to the view's own
    /// task, which SwiftUI ends under a cover: an album erased or deleted
    /// meanwhile must still leave (and close its viewer). A `.transfers`
    /// tick is not waited for, so that ticks never pile up behind it.
    func observeChanges() async {
        guard changesTask == nil else { return }
        let changes = await core.changes
        guard changesTask == nil, visible else { return }
        changesTask = Task { [weak self] in
            for await change in changes {
                guard let self else { return }
                if change == .transfers {
                    Task { await self.handle(change) }
                } else {
                    await self.handle(change)
                }
            }
        }
    }

    /// The view went away. `underCover`: one of the conversation's own
    /// full-screen covers took the screen (final review C1): the delay, the
    /// reply, the changes and the expiry timer stay; only what is seen
    /// stops until it comes back. Otherwise the conversation was left.
    func onDisappear(underCover: Bool = false) {
        guard !underCover else {
            // The bubbles stay as they were: back from the cover, the
            // reload reports what is still on screen.
            self.underCover = true
            return
        }
        visible = false
        self.underCover = false
        changesTask?.cancel()
        changesTask = nil
        ttl = nil
        onScreen = []
        visibleBubbles = []
        // What was seen in the last second is still told, not dropped.
        seen.finish()
        expiryTimer?.cancel()
        expiryTimer = nil
    }

    /// The scene became active or left it. Active: erases what is due,
    /// reloads (which arms the timer) and reports what is on screen. Not
    /// active: the timer stops and nothing more is seen.
    func phaseChanged(active: Bool) async {
        self.active = active
        guard active else {
            expiryTimer?.cancel()
            expiryTimer = nil
            return
        }
        await expireDue()
    }

    /// A bubble is now more (or no longer more) than half on screen.
    func bubbleVisibility(_ id: Int64, shown: Bool) {
        if shown { visibleBubbles.insert(id) } else { visibleBubbles.remove(id) }
        if shown { reportSeen() }
    }

    /// Hands the ephemerals on screen, not seen yet, to the tracker: only
    /// with the conversation shown, the app active and its lock down.
    private func reportSeen() {
        guard visible, active, !covered, !underCover else { return }
        let ids = items.filter { $0.awaitsSeen && visibleBubbles.contains($0.id) }.map(\.id)
        if !ids.isEmpty { seen.saw(ids) }
    }

    /// Tells the core, then reloads: the countdown starts and the next
    /// expiry may come sooner.
    private func markSeen(_ ids: [Int64]) async -> Bool {
        do {
            try await core.markSeen(ids)
        } catch {
            return false
        }
        await reload()
        return true
    }

    /// Erases what is due now, then reloads (and arms the timer again).
    private func expireDue() async {
        _ = try? await core.expireEphemeral()
        await reload()
    }

    /// One timer, to the next expiry, while the conversation is shown and
    /// the app active. Called again after each reload.
    private func armExpiry() async {
        expiryTimer?.cancel()
        expiryTimer = nil
        guard visible, active, let due = (try? await core.nextExpiry()) ?? nil else { return }
        // Another reload may have armed one meanwhile: this one replaces it.
        expiryTimer?.cancel()
        guard visible, active else { expiryTimer = nil; return }
        let left = Double(due) - now().timeIntervalSince1970
        let wait: Duration = left > 0 ? .milliseconds(Int64((left * 1000).rounded(.up))) : Self.pastDueWait
        let sleep = expirySleep
        expiryTimer = Task { [weak self] in
            do { try await sleep(wait) } catch { return }
            guard !Task.isCancelled, let self else { return }
            // Its own reload arms the next one: nothing to cancel here.
            self.expiryTimer = nil
            await self.expireDue()
        }
    }

    /// What a change of the core means here: `.messages` of this contact
    /// reloads whole, `.delivery` patches its rows, `.contacts` refreshes
    /// the header. Nothing else touches the messages.
    func handle(_ change: CoreChange) async {
        switch change {
        case .messages(let c) where c == contact: await reload()
        case .delivery(let c, let ids) where c == contact:
            await refresh(ids)
            // A receipt from the contact: it has my card.
            if awaitingAcceptance { await refreshAwaiting() }
        case .contacts:
            await refreshContact()
            await refreshAwaiting()
        // An acceptance brings no message, only the end of a sync; a new
        // bulletin comes with one too.
        case .network:
            await refreshExclusion()
            if invitePending {
                await refreshContact()
                await refreshAwaiting()
            }
        case .expired(let ids) where items.contains(where: { ids.contains($0.id) }): await reload()
        // Published every 250 ms while a transfer run goes: one read at a
        // time, never a queue of them (final review M4).
        case .transfers: await transferTicks.run { await refreshTransfers() }
        default: break
        }
    }

    /// A failed read keeps what was known: an exclusion never lifts for an error.
    private func refreshExclusion() async {
        do { excludedSince = try await core.contactExcludedSince(contact) } catch {}
        if let status = try? await core.moderationStatus() { identityExcluded = status.identityExcluded }
    }

    /// "NakoCorp excluded this identity from Barking on 11 December 2026.",
    /// in the app's language; nil when it is not excluded.
    func excludedTitle(bundle: Bundle = .main, locale: Locale = .current) -> String? {
        guard let excludedSince else { return nil }
        let day = Self.excludedDay(excludedSince, locale: locale)
        return String(localized: "NakoCorp excluded this identity from Barking on \(day).", bundle: bundle, locale: locale)
    }

    /// The bulletin's `YYYY-MM-DD` as a date in words; the raw text if it
    /// does not parse.
    static func excludedDay(_ since: String, locale: Locale) -> String {
        var parser = Date.ISO8601FormatStyle().year().month().day()
        parser.timeZone = TimeZone(identifier: "UTC")!
        guard let date = try? parser.parse(since) else { return since }
        var style = Date.FormatStyle(date: .long, time: .omitted, locale: locale)
        style.timeZone = TimeZone(identifier: "UTC")!
        return date.formatted(style)
    }

    private func refreshContact() async {
        if let c = try? await core.contacts().first(where: { $0.fingerprint == contact }) {
            name = c.alias ?? c.displayName
            verified = c.verified
            inviteLine = c.inviteLine
            invitationMissing = c.invitationMissing
            contactLoaded = true
        }
    }

    func reload() async {
        await refreshContact()
        reads += 1
        let started = reads
        let messages = try? await core.messages(with: contact)
        // Erased, expired or deleted rows take their pictures out of the cache.
        if let messages {
            let gone = goneFiles(after: messages)
            if !gone.isEmpty { await evictImages(gone) }
        }
        // A failed read says nothing of what the core holds.
        show(messages ?? [], read: messages == nil ? nil : started)
        await refreshAwaiting()
        // What arrives while the conversation is on screen is read.
        if visible, !underCover, let last = items.last(where: { !$0.outgoing }) {
            try? await core.markRead(contact, upTo: last.id)
        }
        reportSeen()
        await armExpiry()
    }

    /// The files of the rows that `messages` no longer holds, and that no
    /// row still shown points to.
    private func goneFiles(after messages: [Message]) -> [String] {
        let kept = Set(messages.map(\.id))
        let files: (AttachmentInfo) -> [String] = { [$0.path, $0.headPath].compactMap { $0 } }
        let still = Set(messages.flatMap { $0.attachments.flatMap(files) })
        let before = items.filter { !kept.contains($0.id) }
        return Set(before.flatMap { $0.attachments.flatMap(files) }).subtracting(still).sorted()
    }

    /// What a row's media bubble shows: the message's media, or for a media
    /// from a source this client does not know, a stand-in at its size
    /// with no provider (0), which the bubble shows as "{Kind} unavailable".
    static func bubbleMedia(_ m: Message) -> MediaInfo? {
        m.media ?? m.mediaUnavailable.map {
            MediaInfo(kind: $0.kind, provider: 0, id: "", width: $0.width, height: $0.height)
        }
    }

    /// The core's rows become the bubbles, with the send in progress, if
    /// its row is not there yet. No core call: a send shows its row at once.
    /// `read`: the number of the `reload` read these rows come from.
    private func show(_ messages: [Message], read: Int? = nil) {
        loaded = true
        _ = noteAlbumsLeft()
        // My albums the core took: their core row takes the local row's
        // place; a read started after the hand-over without it says it is gone.
        for (id, entry) in handingOver {
            if messages.contains(where: { $0.id == id }) {
                takeOver(id, from: entry.row.id)
                handingOver[id] = nil
            } else if let read, read > entry.after {
                handingOver[id] = nil
            }
        }
        // A failed message with a later sent copy was retried the old way
        // (before Lot M, a new row): hide it, even after reopening.
        let resent = messages.filter { $0.failed && $0.outgoing }.filter { f in
            messages.contains { $0.outgoing && !$0.failed && $0.id > f.id && $0.body == f.body && $0.media == f.media }
        }.map(\.id)
        // The core writes the send's row (and says so) before the send
        // returns: from then on that row stands for the bubble, never both.
        if let local = shownAtSend,
           messages.contains(where: { $0.outgoing && $0.id > shownAtSendAfter && $0.body == local.text }) {
            shownAtSend = nil
        }
        mediaKinds = Dictionary(messages.compactMap { m in Self.bubbleMedia(m).map { (m.id, $0.kind) } },
                                uniquingKeysWith: { a, _ in a })
        items = messages.filter { !resent.contains($0.id) }.map {
            Item(id: $0.id, outgoing: $0.outgoing, text: $0.body,
                 at: Date(timeIntervalSince1970: TimeInterval($0.at)), delivery: $0.delivery,
                 quote: $0.replyTo, reactions: $0.reactions, needsUpdate: $0.needsUpdate,
                 myReactionState: $0.myReactionState, ttl: $0.ttlSecs, seenAt: $0.seenAt, expireAt: $0.expireAt,
                 gif: Self.bubbleMedia($0), attachments: $0.attachments, shownAs: replaced[$0.id])
        } + [shownAtSend].compactMap { $0 } + handingOverRows + localAlbumRows()
        // The row being answered left (deleted): nothing to answer any more.
        if let target = replyingTo, !items.contains(where: { $0.id == target.id }) { replyingTo = nil }
    }

    /// Fresh delivery of the rows `ids` shown here, patched in place (and
    /// announced, §8). An ephemeral named (seen on another of my devices:
    /// its countdown changed) then reloads the conversation, which arms the
    /// expiry timer again.
    func refresh(_ ids: [Int64]) async {
        let shown = ids.filter { id in items.contains { $0.id == id } }
        let ephemeral = items.contains { $0.ttl != nil && shown.contains($0.id) }
        if !shown.isEmpty, let updates = try? await core.deliveriesOf(shown) { apply(updates) }
        if ephemeral { await reload() }
    }

    /// Replaces the delivery of the rows named (identity by message id);
    /// a removed one leaves. Announces a row on screen reaching Received
    /// or Not delivered.
    func apply(_ updates: [DeliveryUpdate]) {
        var received = 0, notDelivered = 0
        for u in updates {
            guard let i = items.firstIndex(where: { $0.id == u.messageId }) else { continue }
            if u.removed {
                items.remove(at: i)
                continue
            }
            let before = items[i].state
            items[i].delivery = u.delivery
            items[i].myReactionState = u.myReactionState
            let after = items[i].state
            guard visible, !underCover, onScreen.contains(u.messageId), after != before else { continue }
            if after == .received { received += 1 }
            if after == .notDelivered { notDelivered += 1 }
        }
        guard received + notDelivered > 0 else { return }
        announcements.add(received: received, notDelivered: notDelivered)
        flushAnnouncements()
    }

    // MARK: Attachments (spec partie C; plan, Decisions "album actions")

    /// The `.transfers` ticks read the albums once at a time.
    @ObservationIgnored private let transferTicks = CoalescedRefresh()

    /// Reads again the attachments of the rows on screen whose album can
    /// still move on its own (one core call each), patched in place. A row
    /// off screen is read when it appears (`bubbleAppeared`): a thread of
    /// many albums to download costs nothing at each tick.
    func refreshTransfers() async {
        for id in items.filter({ onScreen.contains($0.id) && movingAlbum($0) }).map(\.id) {
            await refreshAttachments(id)
        }
    }

    private func movingAlbum(_ item: Item) -> Bool { item.phase?.moves == true && !item.local }

    /// Patches the row only when its attachments changed: an unchanged
    /// read redraws nothing. My album that stops waiting for its upload was
    /// sealed: its delivery, recorded then, is read at once (final review
    /// M3), not at the next `.delivery`.
    private func refreshAttachments(_ id: Int64) async {
        guard let fresh = try? await core.attachments(of: id),
              let i = items.firstIndex(where: { $0.id == id }),
              items[i].attachments != fresh else { return }
        let waited = items[i].awaitsUpload
        items[i].attachments = fresh
        if waited, !items[i].awaitsUpload { await refresh([id]) }
    }

    private func attachments(of id: Int64) -> [AttachmentInfo] {
        items.first { $0.id == id }?.attachments ?? []
    }

    /// "Tap to download": every item still to download.
    func download(_ id: Int64) async {
        let indices = attachments(of: id).filter { $0.phase == .toDownload }.map(\.index)
        guard !indices.isEmpty else { return }
        for index in indices { try? await core.downloadAttachment(id, index: index) }
        await refreshAttachments(id)
    }

    /// The ring's cancel. Preparing: my album leaves the sender (nothing
    /// went to the core). Uploading or queued (partie G): the first such item, for which
    /// the core erases the message not sealed yet (nothing was sent), so the
    /// conversation reloads. Downloading: each downloading item.
    func cancelTransfer(_ id: Int64) async {
        if let local = localAlbums.first(where: { $0.value.id == id })?.key {
            sender?.cancel(album: local)
            return
        }
        let album = attachments(of: id)
        // A shared album not prepared yet (partie G) is erased the same way.
        if let first = album.first(where: { $0.phase == .uploading || $0.phase == .preparing }) {
            try? await core.cancelAttachment(id, index: first.index, contact: contact)
            await reload()
            return
        }
        let downloading = album.filter { $0.phase == .downloading }.map(\.index)
        guard !downloading.isEmpty else { return }
        for index in downloading { try? await core.cancelAttachment(id, index: index, contact: contact) }
        await refreshAttachments(id)
    }

    /// "Retry": the failed transfers of the message.
    func retryTransfer(_ id: Int64) async {
        try? await core.retryAttachment(id)
        await refreshAttachments(id)
    }

    /// What the last "Ask again" of each row got, for its bubble to say.
    private var askOutcomes: [Int64: AskOutcome] = [:]

    func askOutcome(_ id: Int64) -> AskOutcome? { askOutcomes[id] }

    /// "Ask again" for each expired item. The outcome the bubble shows is
    /// the first refusal, else `sent`; nil when the core failed.
    @discardableResult
    func askAgain(_ id: Int64) async -> AskOutcome? {
        let indices = attachments(of: id).filter { $0.phase == .expired }.map(\.index)
        var outcomes: [AskOutcome] = []
        for index in indices {
            if let outcome = try? await core.askAgain(id, index: index) { outcomes.append(outcome) }
        }
        guard !outcomes.isEmpty else { return nil }
        let outcome = outcomes.first { $0 != .sent } ?? .sent
        askOutcomes[id] = outcome
        return outcome
    }

    // MARK: Albums being sent (plan, Decisions "preparation runs in the app")

    /// Hands the preview's album to the sender, to the message being
    /// answered and with the delay set, both then dropped as after a text.
    /// Its bubble shows at once, in "Preparing". False when nothing went.
    @discardableResult
    func sendAlbum(_ preview: SendPreviewModel) -> Bool {
        guard let sender, !removed, preview.canSend else { return false }
        sender.send(preview.album(contact: contact, replyTo: replyingTo?.id, ttlSecs: ttl))
        replyingTo = nil
        ttl = nil
        return true
    }

    /// Sends a voice draft (plan Decisions "drafts", pre-flight F14): its
    /// recording is cloned into the preparation folder and measured, then
    /// handed to the sender, to the message being answered and with the
    /// delay set, both then dropped as after a text. True once the sender
    /// has it: the caller removes the draft then, and a later refusal of
    /// the core is said as an album's and loses the voice. A recording that
    /// cannot be read says so and keeps the draft (false).
    func sendVoice(_ draft: VoiceDraft) async -> Bool {
        guard let sender else { return false }
        guard !removed else {
            sendError = Self.deviceRemovedText
            return false
        }
        let voice: PreparedVoice
        do {
            voice = try await VoicePreparer.prepare(draft.file, into: try SharedPaths.preparing)
        } catch is CancellationError {
            return false
        } catch {
            notice = .notPrepared(.unreadable(.voice))
            return false
        }
        sender.sendVoice(voice, contact: contact, replyTo: replyingTo?.id, ttlSecs: ttl)
        replyingTo = nil
        ttl = nil
        return true
    }

    /// None of the photos picked could be loaded: said in the banner.
    func photosNotLoaded() { notice = .photosNotLoaded }

    /// The camera's movie could not be copied before the camera removed
    /// it: said in the banner, as a video that could not be prepared.
    func cameraVideoNotKept() { notice = .notPrepared(.unreadable(.video)) }

    /// Watches the sender: each change of its state rebuilds the local
    /// album rows (re-armed after each change, since an observation fires
    /// once). Armed once: a second `onAppear` adds no other observer.
    private func observeSender() {
        guard let sender, !observingSender else { return }
        observingSender = true
        let contact = contact
        withObservationTracking {
            _ = sender.pending(for: contact)
            _ = sender.failure(for: contact)
        } onChange: { [weak self] in
            Task { @MainActor [weak self] in
                self?.observingSender = false
                await self?.senderChanged()
            }
        }
    }

    /// An observation of the sender is armed.
    @ObservationIgnored private var observingSender = false

    private func senderChanged() async {
        observeSender()
        takeSenderFailure()
        let left = noteAlbumsLeft()
        items = items.filter { $0.preparing == nil } + handingOverRows + localAlbumRows()
        // The core's row (or nothing) replaces what left.
        if left { await reload() }
    }

    /// My albums that left the sender since the rows were built. One the
    /// core took keeps its local row until the core's row shows, which then
    /// takes its place (final review M5); a dropped one goes. True when one left.
    private func noteAlbumsLeft() -> Bool {
        guard let sender else { return false }
        let pending = Set(sender.pending(for: contact).map(\.id))
        var left = false
        for (album, local) in localAlbums where !pending.contains(album) {
            left = true
            localAlbums[album] = nil
            guard let id = sender.takeDelivered(album),
                  let row = items.first(where: { $0.id == local.id }) else { continue }
            if let shown = items.firstIndex(where: { $0.id == id }) {
                takeOver(id, from: local.id)
                items[shown].shownAs = local.id
            } else {
                var row = row
                row.handedOver = true
                handingOver[id] = (row, reads)
            }
        }
        return left
    }

    /// The core's row `id` takes the local row `local`'s place. It keeps
    /// that row's view (`rowKey`), whose `onAppear` does not fire again:
    /// on screen as the local row was, so the ticks keep reading it.
    private func takeOver(_ id: Int64, from local: Int64) {
        replaced[id] = local
        if onScreen.remove(local) != nil { onScreen.insert(id) }
    }

    /// The local rows of my albums the core took, oldest first.
    private var handingOverRows: [Item] {
        handingOver.values.map(\.row).sorted { $0.id > $1.id }
    }

    /// The identity in the list of the row `id` (`Item.rowKey`).
    func rowKey(of id: Int64) -> Int64 { items.first { $0.id == id }?.rowKey ?? id }

    /// A dropped album of this conversation is said here once.
    private func takeSenderFailure() {
        guard let sender, let failure = sender.failure(for: contact) else { return }
        sender.clearFailure(for: contact)
        switch failure {
        case .notPrepared(let reason): notice = .notPrepared(reason)
        case .notSent: sendError = "Not sent. Try again in a moment."
        }
    }

    /// My albums the sender holds, as rows at their final size.
    private func localAlbumRows() -> [Item] {
        guard let sender else { return [] }
        let pending = sender.pending(for: contact)
        localAlbums = localAlbums.filter { entry in pending.contains { $0.id == entry.key } }
        return pending.map { album in
            let local = localAlbums[album.id] ?? {
                let entry = (id: nextLocalId, at: now())
                nextLocalId -= 1
                localAlbums[album.id] = entry
                return entry
            }()
            return Item(id: local.id, outgoing: true, text: album.caption, at: local.at,
                        delivery: Delivery(state: .pending, sealedAt: UInt64(local.at.timeIntervalSince1970),
                                           depositedAt: nil, receivedAt: nil, expiredAt: nil, devices: 0,
                                           devicesReceived: 0, devicesLeft: 0, devicesPending: 0),
                        local: true, ttl: album.ttlSecs, preparing: album.items.map(Self.localItem),
                        handedOver: album.handedOver)
        }
    }

    /// One item of my album being prepared, as its cell shows it: a video
    /// at its probed size with the probe's BlurHash and duration, and its
    /// compression's progress (0 while it waits, 1 once ready, nil once
    /// failed) and size estimate; a photo at its source size, its BlurHash
    /// once prepared; a voice with its duration and waveform, no size; a
    /// file with its name and size, its copy's once made, else its peek's.
    static func localItem(_ item: PreviewItem) -> LocalItem {
        var (width, height) = pixels(item.size)
        var blurhash: String?
        if case .ready(let prepared) = item.state { blurhash = prepared.blurhash }
        if item.kind == .file {
            var local = LocalItem(id: item.id, kind: .file, width: 0, height: 0, blurhash: nil, durationMs: nil,
                                  progress: nil, fileName: item.file?.name, bytes: item.file?.bytes)
            if case .ready(.file(let file)) = item.state {
                local.fileName = file.fileName
                local.bytes = file.bytes
            }
            return local
        }
        if item.kind == .voice {
            var voice: PreparedVoice?
            if case .ready(.voice(let ready)) = item.state { voice = ready }
            return LocalItem(id: item.id, kind: .voice, width: 0, height: 0, blurhash: nil,
                             durationMs: voice?.durationMs, progress: nil, waveform: voice?.waveform)
        }
        guard item.kind == .video else {
            return LocalItem(id: item.id, kind: item.kind, width: width, height: height, blurhash: blurhash,
                             durationMs: nil, progress: nil)
        }
        if let probe = item.probe {
            (width, height) = (probe.width, probe.height)
            blurhash = blurhash ?? probe.blurhash
        }
        let progress: Double? = switch item.state {
        case .preparing(let progress): progress ?? 0
        case .ready: 1
        case .failed: nil
        }
        return LocalItem(id: item.id, kind: .video, width: width, height: height, blurhash: blurhash,
                         durationMs: item.probe?.durationMs, progress: progress,
                         estimatedBytes: item.probe?.estimatedBytes)
    }

    /// A source size as a reference's width and height: within 16 bits,
    /// its ratio kept.
    static func pixels(_ size: CGSize) -> (UInt16, UInt16) {
        guard size.width >= 1, size.height >= 1 else { return (0, 0) }
        let scale = min(1, Double(UInt16.max) / max(size.width, size.height))
        return (UInt16(max(1, (size.width * scale).rounded())), UInt16(max(1, (size.height * scale).rounded())))
    }

    /// Reads of an album that came on screen (tests wait for them).
    @ObservationIgnored private(set) var appearRefresh: Task<Void, Never>?

    func bubbleAppeared(_ id: Int64) {
        onScreen.insert(id)
        // Its transfers moved while it was off screen.
        guard let item = items.first(where: { $0.id == id }), movingAlbum(item) else { return }
        appearRefresh = Task { [weak self] in await self?.refreshAttachments(id) }
    }
    func bubbleDisappeared(_ id: Int64) { onScreen.remove(id) }

    /// Says what waits, if the last announcement is 3 s old; otherwise
    /// comes back when it is.
    func flushAnnouncements() {
        if let text = announcements.take(now: now(), name: name, bundle: language.bundle, locale: language.locale) { announce(text) }
        guard let due = announcements.due, announcementFlush == nil else { return }
        let wait = max(0, due.timeIntervalSince(now()))
        announcementFlush = Task { [weak self] in
            try? await Task.sleep(for: .seconds(wait))
            guard let self else { return }
            self.announcementFlush = nil
            self.flushAnnouncements()
        }
    }

    /// Sends the draft; a second call while one runs does nothing.
    func send() async {
        guard canSend else { return }
        sending = true
        defer { sending = false }
        let text = draft
        draft = ""
        sendError = nil
        notice = nil
        let at = now()
        let replyId = replyingTo?.id
        let delay = ttl
        let shown = Item(id: nextLocalId, outgoing: true, text: text, at: at,
                         delivery: Delivery(state: .pending, sealedAt: UInt64(at.timeIntervalSince1970),
                                            depositedAt: nil, receivedAt: nil, expiredAt: nil, devices: 0,
                                            devicesReceived: 0, devicesLeft: 0, devicesPending: 0),
                         local: true)
        nextLocalId -= 1
        shownAtSendAfter = items.filter { !$0.local }.map(\.id).max() ?? 0
        shownAtSend = shown
        items.append(shown)
        do {
            // Sent: the stored draft goes in the same call. Not before, so
            // a failure keeps it.
            let result = try await core.send(text, to: contact, replyTo: replyId, ttlSecs: delay,
                                             clearingDraft: true)
            if result.draftCleared { lastSaved = "" }
            replyingTo = nil
            ttl = nil
            // The core's row replaces the bubble now, read before the sync
            // the send starts: that sync holds the core through its network
            // round, and any later call waits for it.
            if let rows = result.rows { show(rows) }
            // Not awaited, so the next send need not wait for the sync.
            Task {
                // This send's bubble only: a later send keeps its own.
                if shownAtSend?.id == shown.id { shownAtSend = nil }
                await reload()
            }
        } catch {
            draft = text
            switch error as? BarkingError {
            case .StaleCard?:
                sendError = Self.staleCardText
            case .IdentityExcluded?, .ContactExcluded?:
                // A bulletin came in since the screen read it.
                await refreshExclusion()
            default:
                sendError = "Not sent. Try again in a moment."
            }
            // A disappear during the send skipped its save: store it now.
            await persistDraft()
            // The reload drops the bubble.
            shownAtSend = nil
            await reload()
        }
    }

    /// Sends a GIF picked in the picker (spec GIF §9.4), as `send` a text:
    /// to the message being answered and with the delay set, both dropped
    /// once it is queued and kept if it is not. The draft stays as it is.
    /// True once the core queued it; false while another send runs.
    @discardableResult
    func sendGif(_ gif: MediaInfo) async -> Bool {
        // Never "Try again" when it cannot work: a removed device or
        // contact says so in the app's own words.
        guard !removed else {
            sendError = Self.deviceRemovedText
            return false
        }
        guard !sending else {
            sendError = "Not sent. Try again in a moment."
            return false
        }
        sending = true
        defer { sending = false }
        sendError = nil
        notice = nil
        let replyId = replyingTo?.id
        let delay = ttl
        do {
            let rows = try await core.sendGif(gif, to: contact, replyTo: replyId, ttlSecs: delay)
            replyingTo = nil
            ttl = nil
            // Read in the send's own call, before the sync it starts.
            if let rows { show(rows) }
            Task { await reload() }
            return true
        } catch BarkingError.DeviceRemoved {
            removed = true
            sendError = Self.deviceRemovedText
            return false
        } catch BarkingError.NotFound {
            notice = .contactRemoved
            return false
        } catch BarkingError.StaleCard {
            sendError = Self.staleCardText
            return false
        } catch {
            sendError = "Not sent. Try again in a moment."
            return false
        }
    }

    /// Said where a send fails on a card too old (a key of `Localizable.strings`).
    static let staleCardText = "This card is too old. Ask for a new one."

    /// The removed-device banner's title (Settings, Chats), localized by the view.
    static let deviceRemovedText = "This device was removed from your account"

    /// "Use Klipy" was not stored (spec GIF §9.2): said where sends fail.
    func gifsNotSaved() { sendError = "Not saved. Try again." }

    /// Starts answering the row `id`; ignored for a local row, a placeholder
    /// or a row not shown.
    func startReply(_ id: Int64) {
        guard let item = items.first(where: { $0.id == id }), item.canReplyOrReact else { return }
        replyingTo = item
    }

    func cancelReply() { replyingTo = nil }

    /// Fewer than 20 emoji of mine on the row `id`.
    func canAdd(on id: Int64) -> Bool {
        guard let item = items.first(where: { $0.id == id }) else { return false }
        return item.reactions.filter(\.mine).count < Self.maxReactions
    }

    /// Adds my `emoji` on the row `id`, or removes it if it is already mine,
    /// then reloads the chips. A refusal reloads and is said in the banner.
    func toggle(_ emoji: String, on id: Int64) async {
        guard let item = items.first(where: { $0.id == id }), item.canReplyOrReact,
              !reacting.contains(id) else { return }
        var mine = item.reactions.filter(\.mine).map(\.emoji)
        if let at = mine.firstIndex(of: emoji) {
            mine.remove(at: at)
        } else {
            guard mine.count < Self.maxReactions else { return }
            mine.append(emoji)
        }
        reacting.insert(id)
        defer { reacting.remove(id) }
        notice = nil
        do {
            try await core.setReactions(id, emojis: mine, contact: contact)
        } catch BarkingError.TooManyEmoji {
            notice = .reactionTooMany
        } catch BarkingError.NotFound {
            notice = .contactRemoved
        } catch BarkingError.StaleCard {
            notice = .staleCard
        } catch {
            notice = .reactionFailed
        }
        await reload()
    }

    /// The row a quote points at, lit for `highlightDuration`; nil when the
    /// original is unavailable or not among the rows.
    @discardableResult
    func jump(to quote: Quote) -> Int64? {
        guard let id = quote.id, items.contains(where: { $0.id == id }) else { return nil }
        highlighted = id
        highlightClear?.cancel()
        highlightClear = Task { [weak self, duration = highlightDuration] in
            try? await Task.sleep(for: duration)
            guard !Task.isCancelled, let self else { return }
            self.highlighted = nil
        }
        return id
    }

    /// Sends a not delivered message again: same row, back to pending,
    /// patched here without a reload.
    func retry(_ id: Int64) async {
        guard !retrying.contains(id), items.contains(where: { $0.id == id }) else { return }
        retrying.insert(id)
        defer { retrying.remove(id) }
        notice = nil
        do {
            try await core.retryMessage(id, contact: contact)
        } catch BarkingError.NoSession {
            // Every device of the contact left their card.
            notice = .noReachableDevice(name: name)
        } catch BarkingError.StaleCard {
            notice = .staleCard
        } catch {
            // NothingToRetry: it left or was received meanwhile; the row
            // below shows where it is.
        }
        await refresh([id])
    }

    /// Sends my reactions on the row `id` to the contact again (a manual
    /// resend), then patches the row. Whatever the error, the banner says the
    /// resend failed (the reaction itself stays saved).
    func retryReaction(_ id: Int64) async {
        guard !retryingReaction.contains(id), items.contains(where: { $0.id == id }) else { return }
        retryingReaction.insert(id)
        defer { retryingReaction.remove(id) }
        notice = nil
        do {
            try await core.retryReactions(id, contact: contact)
        } catch BarkingError.StaleCard {
            notice = .staleCard
        } catch {
            notice = .reactionResendFailed
        }
        await refresh([id])
    }

    /// Deletes one message. The bubble goes at once; the banner says what
    /// really happened, against `shown` (the delivery the confirmation
    /// showed; the row's own by default).
    @discardableResult
    func delete(_ id: Int64, shown: Delivery? = nil) async -> DeleteOutcome? {
        guard let item = items.first(where: { $0.id == id }), !deleting.contains(id) else { return nil }
        let delivery = shown ?? item.delivery
        deleting.insert(id)
        defer { deleting.remove(id) }
        notice = nil
        do {
            let outcome = try await core.deleteMessage(id)
            items.removeAll { $0.id == id }
            if item.outgoing, let delivery {
                // The device counts come from the deletion's own transaction.
                let devices = (left: Int(outcome.devicesLeft), total: Int(outcome.devicesTotal))
                notice = DeleteBanner.message(shown: delivery.state, outcome: outcome, contactName: name,
                                              devices: devices).map(Notice.deleted)
            }
            return outcome
        } catch {
            notice = .deleteFailed
            return nil
        }
    }

    /// How many of my other devices are linked: the deletion goes to all of
    /// them, and the confirmation's title says "all your devices".
    func otherDevices() async -> Int {
        ((try? await core.myDevices()) ?? []).filter { !$0.thisDevice }.count
    }

    /// After a deletion made in the message sheet: its banner, or none (§6.7).
    func showDeleted(_ message: DeleteBanner.Message?) {
        notice = message.map(Notice.deleted)
    }

    /// The rows showing their time and state line (§6.3): two sent messages
    /// in a row, in the same minute and the same state, show it under the
    /// last only. Not at accessibility sizes, and never for Not delivered
    /// (each keeps its Retry). VoiceOver reads every bubble's state anyway.
    static func metaShown(_ items: [Item], accessibilitySize: Bool) -> Set<Int64> {
        var shown = Set(items.map(\.id))
        guard !accessibilitySize else { return shown }
        let minute = { (d: Date) in Int((d.timeIntervalSince1970 / 60).rounded(.down)) }
        for (a, b) in zip(items, items.dropFirst())
        where a.outgoing && b.outgoing && a.state == b.state && a.state != .notDelivered
            && minute(a.at) == minute(b.at) {
            shown.remove(a.id)
        }
        return shown
    }
}

/// An item of my album while it is prepared (plan, Decisions "preparation
/// runs in the app"): its pixel size, so the bubble takes its final shape
/// at once, and its BlurHash once known. A video also has its duration and
/// its compression's progress: 1 once ready, nil if it failed; a photo's
/// progress is nil.
struct LocalItem: Equatable, Identifiable {
    let id: UUID
    let kind: AttachmentKind
    let width: UInt16
    let height: UInt16
    let blurhash: String?
    let durationMs: UInt32?
    let progress: Double?
    /// A video's compressed size as its probe estimates it; nil for a
    /// photo and for a video not probed yet.
    var estimatedBytes: UInt64? = nil
    /// A voice's 32-byte waveform (`VoiceWaveform.pack`); nil otherwise.
    var waveform: Data? = nil
    /// A file's cleaned name; nil otherwise, or when it has none.
    var fileName: String? = nil
    /// A file's size; nil otherwise, or while unknown.
    var bytes: UInt64? = nil
}

/// One refresh at a time for the `.transfers` ticks (every 250 ms while a
/// run goes, plan "change event"): a tick that comes while one runs asks
/// for one more after it, so the last state is always read, and ticks never
/// queue up behind a slow read (final review M4).
@MainActor
final class CoalescedRefresh {
    private var running = false
    private var again = false

    func run(_ body: () async -> Void) async {
        guard !running else { again = true; return }
        running = true
        defer { running = false }
        repeat {
            again = false
            await body()
        } while again
    }
}

/// VoiceOver announcements of state changes (§8): at most one every 3 s;
/// what comes meanwhile waits and is said together.
struct DeliveryAnnouncements {
    static let interval: TimeInterval = 3
    private(set) var lastAt: Date?
    private var received = 0
    private var notDelivered = 0

    mutating func add(received: Int, notDelivered: Int) {
        self.received += received
        self.notDelivered += notDelivered
    }

    /// When the waiting announcement may be said; nil if none waits.
    var due: Date? {
        guard received + notDelivered > 0 else { return nil }
        return lastAt.map { $0.addingTimeInterval(Self.interval) } ?? .distantPast
    }

    /// The announcement to say at `now`, if one waits and is due.
    mutating func take(now: Date, name: String, bundle: Bundle = .main, locale: Locale = .current) -> String? {
        guard let due, now >= due else { return nil }
        var parts: [String] = []
        if received == 1 {
            parts.append(String(localized: "Message received by \(name).", bundle: bundle, locale: locale))
        } else if received > 1 {
            parts.append(String(localized: "\(received) messages received by \(name).", bundle: bundle, locale: locale))
        }
        if notDelivered > 0 {
            parts.append(String(localized: "Message not delivered. Retry is in the actions.", bundle: bundle, locale: locale))
        }
        received = 0
        notDelivered = 0
        lastAt = now
        return parts.joined(separator: " ")
    }
}

/// Gathers the ephemerals seen on screen and tells the core at most once a
/// second (spec deletion/ephemeral §5.5): the first sighting opens a
/// one-second window, the next ones join it, and its end reports them all
/// in one call. An id is reported once; a failed report forgets its ids,
/// so the next sighting tries again. Leaving (`finish`) reports what waits
/// at once.
@MainActor
final class SeenTracker {
    static let interval: Duration = .seconds(1)
    /// Tells the core; true when it took them.
    var report: @MainActor ([Int64]) async -> Bool
    var sleep: @Sendable (Duration) async throws -> Void
    private var waiting: [Int64] = []
    private var reported: Set<Int64> = []
    /// The window open now, if any.
    private(set) var flushTask: Task<Void, Never>?
    /// The report made on leaving, apart from the windows: a return to the
    /// conversation opens new ones at once.
    private(set) var leaveTask: Task<Void, Never>?

    init(sleep: @escaping @Sendable (Duration) async throws -> Void = { try await Task.sleep(for: $0) },
         report: @escaping @MainActor ([Int64]) async -> Bool = { _ in true }) {
        self.sleep = sleep
        self.report = report
    }

    /// These ids are on screen now.
    func saw(_ ids: [Int64]) {
        for id in ids where !reported.contains(id) && !waiting.contains(id) { waiting.append(id) }
        guard !waiting.isEmpty, flushTask == nil else { return }
        let sleep = self.sleep
        flushTask = Task { [weak self] in
            do { try await sleep(Self.interval) } catch { return }
            await self?.flush()
        }
    }

    private func flush() async {
        let ids = waiting
        waiting = []
        flushTask = nil
        guard !ids.isEmpty else { return }
        reported.formUnion(ids)
        if !(await report(ids)) { reported.subtract(ids) }
    }

    /// The conversation left: what waits in the window is reported now
    /// (leaving within the second must not lose it), then nothing is
    /// remembered.
    func finish() {
        flushTask?.cancel()
        flushTask = nil
        let ids = waiting
        waiting = []
        reported = []
        guard !ids.isEmpty else { return }
        let report = self.report
        leaveTask = Task { _ = await report(ids) }
    }

    /// Tests: waits for the window open now, and the leave report, to report.
    func waitForFlush() async {
        await leaveTask?.value
        await flushTask?.value
    }
}
