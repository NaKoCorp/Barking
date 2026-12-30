import Foundation

/// The FFI `Device` calls the app uses: the real `Device` conforms, tests
/// use a fake.
public protocol DeviceHandle: ShareDevice {
    func fingerprint() throws -> String
    func displayName() throws -> String
    func setDisplayName(name: String) throws
    func contacts() throws -> [Contact]
    func messagesWith(contact: String) throws -> [Message]
    func messageRoute(messageId: Int64) throws -> [RouteStepInfo]
    /// `ttlSecs`: an ephemeral message (60 to 604 800 seconds); nil: a plain one.
    func sendText(contact: String, text: String, replyTo: Int64?, ttlSecs: UInt32?) throws
    func setReactions(message: Int64, emojis: [String]) throws
    func addContactBytes(card: Data, alias: String?) throws -> String
    func addContact(card: String, alias: String?) throws -> String
    func contactCardBytes() throws -> Data
    func contactCard(displayName: String) throws -> String
    func setAlias(contact: String, alias: String) throws
    /// The contact's avatar on this device only (emoji or JPEG); nil clears it.
    func setContactAvatar(contact: String, avatar: ContactAvatar?) throws
    func contactAvatars() throws -> [ContactAvatarEntry]
    func removeContact(contact: String) throws
    func setDraft(contact: String, text: String) throws
    func draft(contact: String) throws -> String?
    func markVerified(contact: String) throws
    func unmarkVerified(contact: String) throws
    func blockContact(contact: String) throws
    func unblockContact(contact: String) throws
    func blockedContacts() throws -> [Contact]
    /// Blocked fingerprints that are no contact (a blocked requester);
    /// `unblockContact` takes them.
    func blockedFingerprints() throws -> [String]
    func safetyNumber(contact: String) throws -> [String]
    func unreadCounts() throws -> [UnreadCount]
    func chatSummaries() throws -> [ChatSummary]
    func markRead(contact: String, upTo: Int64) throws
    func keyChanges(since: UInt64) throws -> [KeyChange]
    func transparencyLog(limit: UInt32, before: Int64?, securityOnly: Bool) throws -> [LogEntry]
    func contactDevices(contact: String) throws -> [MyDeviceInfo]
    /// Key maintenance of the app coming to the front, before its sync:
    /// rotation when due, then the new bundle queued for my contacts. Never
    /// from the notification extension.
    func maintainPrekeys() throws
    /// Searches my identity's stamp for at most `budgetMs` (anti-abuse spec
    /// F3 §7.3), then records it: `ready` once found, after which the
    /// invitations that waited for it go out at the next sync.
    func computeStamp(budgetMs: UInt32) throws -> StampProgress
    func sync(deadlineMs: UInt64) throws -> SyncSummary
    func quickSync(deadlineMs: UInt64) throws -> SyncSummary
    /// After a recovery: reads the contacts back from the backup, within `deadlineMs`.
    /// `NotFound` / `NotAdmin`: no restore pending here; `BackupUnreadable`: the
    /// backup was served but does not open (the restore stays pending).
    func restoreContacts(deadlineMs: UInt64) throws -> RestoreSummary
    /// Gives up the pending restore (Settings only; never from the restore screen).
    func abandonRestore() throws
    /// State of the contacts backup (a read).
    func backupStatus() throws -> BackupStatus
    /// Turns the backup on and writes it within `deadlineMs`; the state after
    /// the write. `NotAdmin` on a linked device, `RestorePending` before the
    /// backup was read.
    func enableBackup(deadlineMs: UInt64) throws -> BackupStatus
    /// Turns the backup off and erases it from its nodes within `deadlineMs`;
    /// what is left to erase, nil once every node took the deletion. Off even
    /// when it throws `Network`.
    func eraseBackup(deadlineMs: UInt64) throws -> EraseSummary?
    /// After a sync or a restore that reached no relay: tries the relays of
    /// the signed lists, within `deadlineMs`, without holding the database
    /// meanwhile. `manual`: the user asked. The app in the foreground only.
    func rescueEntry(manual: Bool, deadlineMs: UInt64) throws -> RescueResult
    /// Ends the rescue going in this process at once and refuses every later
    /// one on this device: before its account is erased. Memory only.
    func stopRescue()
    /// Ends the rescue going, if any, at once, but not the later ones: the
    /// app leaves the foreground. What it contacted is recorded. Memory only.
    func cancelRescue()
    /// Whether a rescue may fetch the list from its site (on by default).
    func relayListWeb() throws -> Bool
    /// Off, it ends the rescue going too: the site is no longer contacted.
    func setRelayListWeb(on: Bool) throws
    /// Contacts with that site by UTC day since 1970, newest first.
    func relayListUsage() throws -> [RelayListUsage]
    func nodes() throws -> [NodeInfo]
    func addNode(id: String, addr: String) throws
    func nodeDetail(id: String) throws -> NodeDetail
    func refreshNodeInfo(id: String) throws -> NodeDetail
    /// `refreshNodeInfo` for a relay just added by hand: if it answers, its
    /// record is kept, the relays it names are learned, and the next sync
    /// starts with it.
    func checkAddedNode(id: String) throws -> NodeDetail
    func removeNode(id: String) throws
    func blockNode(id: String) throws
    func unblockNode(id: String) throws
    func blockedNodes() throws -> [BlockedNode]
    func addDefaultNodes(entries: [DefaultNode]) throws
    func resetDefaultNodes(entries: [DefaultNode]) throws -> UInt32
    func dismissedDefaultsCount() throws -> UInt32
    func usableNodesIfBlocked(id: String) throws -> UInt32
    func setPush(settings: PushSettings?) throws
    func pendingCount() throws -> UInt32
    func myDevices() throws -> [MyDeviceInfo]
    func linkOffer() throws -> Data
    func linkDevice(request: Data, withHistory: Bool) throws -> Data
    func isPendingLink() throws -> Bool
    func finishLink(package: Data) throws
    func transferAdmin(deviceId: String) throws
    func adminTransferPending() throws -> String?
    func removed() throws -> RemovedInfo?
    func removeDevice(deviceId: String) throws
    func leave() throws
    func transferAndLeave(deviceId: String) throws
    func leaveReady() throws -> Bool
    func leaveState() throws -> LeaveState
    func deliveriesOf(ids: [Int64]) throws -> [DeliveryUpdate]
    func messageDelivery(messageId: Int64) throws -> MessageDelivery?
    func reactionDelivery(message: Int64) throws -> ReactionDelivery?
    func retryReactions(message: Int64) throws
    func deliveryCounts(contact: String) throws -> DeliveryCounts
    func deliveryPage(contact: String, state: DeliveryState, limit: UInt32, offset: UInt32) throws -> [DeliveryRowInfo]
    func deleteMessage(messageId: Int64) throws -> DeleteOutcome
    func deleteMessages(ids: [Int64]) throws -> DeleteOutcome
    func cancelAllPending() throws -> DeleteOutcome
    func retryMessage(messageId: Int64) throws
    func retryAll(contact: String) throws -> UInt32
    func pendingPackets() throws -> PendingPackets
    func notificationPrefs() throws -> NotificationPrefs
    func setInstant(on: Bool) throws
    func setPreview(preview: PushPreview) throws
    func noteWake(atSecs: UInt64) throws
    func wakeStatus() throws -> WakeStatus
    /// Ephemeral messages of rows `ids` are on screen: seen now.
    func markSeen(ids: [Int64]) throws
    /// When the next ephemeral is due (Unix seconds); nil without any.
    func nextExpiry() throws -> UInt64?
    /// Erases the ephemeral messages due now; their rows.
    func expireEphemeral() throws -> [Int64]
    /// Contact requests (people who added me and sent an invitation).
    func requests() throws -> [ContactRequestInfo]
    func requestSafetyNumber(fingerprint: String) throws -> [String]
    /// The new contact's fingerprint; an alias in use: `InvalidInput("alias taken")`.
    func acceptRequest(fingerprint: String, alias: String?) throws -> String
    func refuseRequest(fingerprint: String) throws
    func blockRequest(fingerprint: String) throws
    func setRequestHidden(fingerprint: String, hidden: Bool) throws
    func markRequestsSeen() throws
    /// What a full list of requests did since the last call, read and set
    /// back to zero in one step (spec B8).
    func takeRequestOverflow() throws -> RequestOverflow
    /// The request's page was opened: a full list never gives it up.
    func markRequestOpened(fingerprint: String) throws
    /// Received messages of `contact` a report can carry, oldest first
    /// (anti-abuse spec §5.1, step 2).
    func reportableMessages(contact: String) throws -> [ReportableMessage]
    /// The report file on `contact` with the messages `messageIds`, sealed
    /// to the moderation key `moderationPublic`.
    func buildReport(contact: String, messageIds: [Int64], category: ReportCategory,
                     moderationPublic: Data) throws -> ReportFile
    /// The report file on the contact request of `fingerprint`: its card
    /// and the proof of its invitation.
    func buildRequestReport(fingerprint: String, category: ReportCategory,
                            moderationPublic: Data) throws -> ReportFile
    /// The moderation bulletin applied and whether it excludes my identity
    /// (anti-abuse spec §6.5, §6.6).
    func moderationStatus() throws -> ModerationStatus
    /// Since when `contact` is excluded (`YYYY-MM-DD`); nil when it is not.
    /// Its conversation stays readable; sending to it fails with
    /// `ContactExcluded`.
    func contactExcludedSince(contact: String) throws -> String?
    /// My appeal against an exclusion (spec §6.7): one line, dated now and
    /// signed by this device, for the Contest e-mail.
    func appeal() throws -> String
    /// A new introduction secret (spec §7.2): every card given out before
    /// stops working; my contacts that are not blocked get the new one.
    func renewCard() throws
    /// Again within 24 hours: `TooSoon(retryAt:)`.
    func invite(contact: String) throws
    func inviteStatus(contact: String) throws -> InviteStatus
    func setInviteNotifications(on: Bool) throws
    func deviceChanges(since: UInt64) throws -> [DeviceChange]

    // Root protection (security review M4)
    func protectRoot(key: Data) throws -> RootState
    func unlockRoot(key: Data) throws
    func lockRoot()
    func rootState() throws -> RootState
    func rootProtected() throws -> Bool
    func resealRoot(phrase: String, key: Data) throws -> RootState

    // Media (spec GIF §6.6, spec media §6.4)
    /// The provider keys the app was built with (memory only); nil: none.
    func configureMedia(klipyKey: String?)
    /// The provider of `kind`: name, warning version and privacy link.
    func mediaProviderFor(kind: MediaKindInfo) -> MediaProviderInfo
    /// The providers the app uses now, each once, in the order of the kinds.
    func mediaProviders() -> [MediaProviderInfo]
    /// `enabled` only while a still accepted warning stands.
    func mediaSettings() throws -> MediaSettingsInfo
    /// Once the user accepted version `warningVersion` of the warning.
    func enableMediaProvider(provider: UInt8, warningVersion: UInt16) throws
    func disableMediaProvider(provider: UInt8) throws
    func setMediaAutoLoad(on: Bool) throws
    /// Clips start with sound on their own; kept, without effect, while
    /// auto-play is off.
    func setMediaClipSound(on: Bool) throws
    /// Refused (`Media(kind: .notEnabled)`) without consent: nothing is sent.
    /// `utcOffsetSecs` (the phone's, now) picks the local day each call
    /// counts on (`GifDay`).
    func mediaSearch(kind: MediaKindInfo, query: String, page: UInt32, utcOffsetSecs: Int32) throws -> MediaPageInfo
    func mediaTrending(kind: MediaKindInfo, page: UInt32, utcOffsetSecs: Int32) throws -> MediaPageInfo
    func mediaData(kind: UInt8, provider: UInt8, id: String, utcOffsetSecs: Int32) throws -> MediaDataInfo
    /// A picker preview, fetched by the core with consent checked first.
    func mediaPreview(kind: MediaKindInfo, url: String, utcOffsetSecs: Int32) throws -> Data
    func sendMedia(contact: String, media: MediaInfo, utcOffsetSecs: Int32, replyTo: Int64?, ttlSecs: UInt32?) throws
    func mediaUsage(days: UInt8) throws -> [MediaUsageDayInfo]

    // Attachments (spec partie B)
    /// The network the phone uses (`NetworkKindMonitor`), before the first
    /// sync and on each change; memory only.
    func setNetwork(kind: NetworkKind)
    /// Uploads, downloads and erasures due, within `deadlineMs`. The app's
    /// device only (`InvalidInput` without an attachment directory).
    func runAttachmentTransfers(deadlineMs: UInt64) throws -> TransferSummary
    /// Stops the run going in this process within one 64 KiB piece; its
    /// jobs are neither failed nor done (the next run resumes them). Memory
    /// only. A stop given before a run begins is lost (the run clears it).
    func stopAttachmentTransfers()
    /// Sends `items` (1 to 10 prepared files, moved into the attachment
    /// directory) with `caption` to each of `contacts`: one row per contact,
    /// in their order, its attachments `Uploading` until a run seals it.
    func sendAttachments(contacts: [String], items: [AttachmentInput], caption: String,
                         replyTo: Int64?, ttlSecs: UInt32?) throws -> [Int64]
    /// The attachments of a message, in album order, with the progress of
    /// a run going now; empty for a message without any.
    func attachments(messageId: Int64) throws -> [AttachmentInfo]
    /// Queues `items` (1 to 10 sources the share extension staged, moved
    /// into the attachment directory) with `caption` to each of `contacts`:
    /// one row per contact, in their order, its attachments `Preparing`
    /// until the app prepares them (spec partie G).
    func queueAttachments(contacts: [String], items: [QueuedInput], caption: String) throws -> [Int64]
    /// The queued batches the app has to prepare, oldest first (dead ones
    /// dropped first). The app's device only.
    func queuedBatches() throws -> [QueuedBatch]
    /// Completes a queued batch with what the app prepared, one entry per
    /// item in album order (`nil`: not prepared, never sent). `NotFound`
    /// when the batch is gone. Returns the messages still waiting for it.
    func completeQueued(batch: Int64, items: [AttachmentInput?]) throws -> [Int64]
    /// The contacts a share may go to, the most recent first.
    func shareTargets() throws -> [ShareTarget]
    /// "Toucher pour télécharger": downloads at the next run, whatever the network.
    func downloadAttachment(messageId: Int64, index: UInt8) throws
    /// Stops a download, or erases a message whose upload is not sealed yet.
    func cancelAttachment(messageId: Int64, index: UInt8) throws
    /// "Réessayer": every failed transfer of the message, at the next run.
    func retryAttachment(messageId: Int64) throws
    /// "Demander à nouveau" on an expired received attachment: once a day,
    /// 3 times at most.
    func askAttachmentAgain(messageId: Int64, index: UInt8) throws -> AskOutcome
    /// A contact's voice was played for the first time on this device: no
    /// longer `unplayed`. False when nothing changed (played already, mine,
    /// not ready, not a voice).
    func markVoicePlayed(messageId: Int64, index: UInt8) throws -> Bool
    /// The message of `contact` after `after` whose only attachment is a
    /// voice `unplayed` and `Ready`, in the conversation's order; nil at
    /// the end.
    func nextUnplayedVoice(contact: String, after: Int64) throws -> Int64?
}

extension Device: DeviceHandle {}

/// Runs one device call. The app's runner wraps it in a background task
/// (`DeviceCall`, app only: `UIApplication` is off limits here, in the
/// extension's framework); tests run it directly.
public protocol CallRunner: Sendable {
    func run<T: Sendable>(_ name: String, _ body: @escaping @Sendable () throws -> T) async throws -> T
    /// The same; `onExpire` runs if the background time ends first (the
    /// app's runner: iOS's expiration handler), to stop the call quickly.
    func run<T: Sendable>(_ name: String, onExpire: @escaping @Sendable () -> Void,
                          _ body: @escaping @Sendable () throws -> T) async throws -> T
}

public extension CallRunner {
    /// Without a background time to run out (tests, the extension): the call alone.
    func run<T: Sendable>(_ name: String, onExpire: @escaping @Sendable () -> Void,
                          _ body: @escaping @Sendable () throws -> T) async throws -> T {
        try await run(name, body)
    }
}

/// What changed, for the screen models to reload.
public enum CoreChange: Sendable, Equatable {
    case contacts
    /// A new message or a deletion: the conversation reloads whole.
    case messages(contact: String)
    /// Only the delivery state of these messages changed (`Message.id`),
    /// bursts coalesced: a screen refreshes those rows
    /// (`CoreService.deliveriesOf`).
    case delivery(contact: String, ids: [Int64])
    case network
    /// A sync started (any: the launch, the timer, a pull): the Network
    /// tab shows it running. Its end publishes `.network`.
    case syncStarted
    case devices
    case identity
    /// A slice of my identity's stamp search ended (`CoreService.stampProgress`):
    /// "Preparing your identity…" moves, or goes once it is ready.
    case stamp
    /// Ephemeral rows erased (`Message.id`): the expiry names no contact,
    /// so each screen checks whether it shows one of them.
    case expired(ids: [Int64])
    /// A transfer run is going (every `CoreService.transferTick`) or just
    /// ended: the screens reload the attachments whose phase can move.
    case transfers
}

public enum SyncReason: Sendable {
    /// `background`: the last sync as the app leaves the screen.
    case launch, foreground, afterSend, timer, pull, background
}

/// A sync's outcome, as the Network screen shows it.
public struct SyncOutcome: Sendable, Equatable {
    /// Some relay answered. False says so only when `failedLocally` is false.
    public let networkUp: Bool
    /// Something on this iPhone stopped the sync (the core closed, its
    /// database held or unreadable): no relay is at fault, and without
    /// `networkUp` nothing is known of the network.
    public var failedLocally = false
    public let received: Int
    public let sent: Int
    /// CLI-style lines (`$ barking sync`, …), in English like the CLI.
    public let lines: [String]
    /// Items fetched (messages, receipts…): a receipt changes a message's
    /// status without adding one to `received`.
    public var items: Int = 0
    /// Sent messages whose delivery changed during the sync.
    public var deliveryChanges: [DeliveryChange] = []
    /// Contacts a new message came in from.
    public var newMessageContacts: [String] = []
    /// Sent messages that became not delivered during the sync.
    public var failed: [DeliveryChange] = []
    /// Contacts a copy of a message I sent from another device arrived for.
    public var syncedContacts: [String] = []
    /// The new messages themselves, for the notifications of a background refresh.
    public var newMessages: [NewMessage] = []
    /// Reactions a contact added (never a removal), for the notifications.
    public var newReactions: [NewReaction] = []
    /// Contacts whose conversation a reaction changed (a contact's, or one of
    /// mine from another device, a removal included): it reloads.
    public var reactionContacts: [String] = []
    /// Ephemeral rows the sync erased (it expires first).
    public var expired: [Int64] = []
    /// Contact requests to notify (already filtered by the invitations setting).
    public var newRequests: [NewRequest] = []
    /// Requesters whose request moved during the sync, notified or not.
    public var requestContacts: [String] = []

    /// The sync ran and no relay answered: what a rescue entry is for. False
    /// when it failed for another reason (the database, a closed service).
    public var reachedNobody = false

    /// Something came in or went out: what a background wake reports.
    public var changed: Bool { items > 0 || received > 0 || sent > 0 }

    /// A sync that did not run, or was stopped, on this iPhone.
    static var localFailure: SyncOutcome {
        SyncOutcome(networkUp: false, failedLocally: true, received: 0, sent: 0, lines: ["$ barking sync", localLine])
    }
    private static let localLine = "sync: stopped by an error on this iPhone"

    static func from(_ s: SyncSummary) -> SyncOutcome {
        let received = s.newMessages.count
        let sent = Int(s.sent)
        // The core's `error` is local: it could not read its own state.
        let failed = s.error != nil
        let result = s.networkUp ? "internet: \(received) messages received, \(sent) sent"
            : failed ? nil : "internet: network unreachable"
        return SyncOutcome(networkUp: s.networkUp, failedLocally: failed, received: received, sent: sent,
                           lines: ["$ barking sync", result, failed ? localLine : nil].compactMap(\.self), items: Int(s.itemsReceived),
                           deliveryChanges: s.deliveryChanges,
                           newMessageContacts: s.newMessages.map(\.contact), failed: s.failed,
                           syncedContacts: s.syncedContacts, newMessages: s.newMessages,
                           newReactions: s.newReactions, reactionContacts: s.reactionContacts,
                           expired: s.expired, newRequests: s.newRequests,
                           requestContacts: s.requestContacts,
                           reachedNobody: !s.networkUp && s.error == nil)
    }
}

/// Foreground sync cadence (spec iOS messaging §4.2).
public struct SyncScheduler: Sendable {
    public var conversationOpen: Bool
    public init(conversationOpen: Bool) { self.conversationOpen = conversationOpen }
    public func nextDelay() -> Duration { conversationOpen ? .seconds(15) : .seconds(60) }
}
