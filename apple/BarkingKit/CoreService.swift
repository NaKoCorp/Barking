import Foundation
import os

/// The only holder of the `Device` (spec iOS messaging §4.1). Calls go one at
/// a time through the runner, syncs are never concurrent, and every
/// mutation publishes a `CoreChange`.
public actor CoreService {
    private let device: any DeviceHandle
    private let runner: any CallRunner
    private var inFlight: Task<SyncOutcome, Never>?
    /// The sync in flight is a quick one (`quickSync`).
    private var inFlightQuick = false
    /// Device calls running now (`close` waits for them).
    private var running = 0
    /// Set by `close`: no call reaches the device any more.
    private var closed = false
    private var subscribers: [UUID: AsyncStream<CoreChange>.Continuation] = [:]
    /// Window over which the state changes of sent messages are gathered
    /// into one `.delivery` per contact (spec Lot M §5.9).
    public static let deliveryWindow: Duration = .milliseconds(250)
    private let sleep: @Sendable (Duration) async -> Void
    /// Told, after each sync, which sent messages it found confirmed not
    /// delivered (the app turns them into a notification when it is not in
    /// front, spec Lot M §15.6).
    private let onFailed: (@Sendable ([DeliveryChange]) async -> Void)?
    /// State changes waiting for the end of the window, by contact.
    private var pendingDelivery: [String: Set<Int64>] = [:]
    private var deliveryFlush: Task<Void, Never>?
    public private(set) var lastSync: SyncOutcome?
    /// Where my identity's stamp stood after the last slice (nil before any).
    public private(set) var stampProgress: StampProgress?
    /// `prepareStamp` is running.
    private var stamping = false
    public private(set) var lastSyncAt: Date?
    /// A sync is running now, whoever started it, or one reached nobody and
    /// what follows it (`runRound`) is not over: until then no screen reads
    /// "unreachable".
    public var isSyncing: Bool { inFlight != nil || unsettled }
    /// The `sync(reason:)` running: its sync, then the rescue entry and the
    /// second sync if no relay answered. Its callers share it.
    private var round: Task<SyncOutcome, Never>?
    /// The user asked for a sync (`.pull`) since the round began.
    private var pulled = false
    /// The phone came back online and `resume` runs; it came back once more
    /// since that sync started.
    private var resuming = false
    private var cameBackAgain = false
    /// The round's sync reached nobody: `lastSync` waits for the round's end.
    private var unsettled = false
    /// The app's network monitor: with it this core gives the device its
    /// network before the first sync and runs the attachment transfers
    /// (the app only, plan "network kind"); without it, neither.
    private let network: (any NetworkWatching)?
    /// The app is on screen and active: only then may a rescue entry, and
    /// the sync or restore after it, start. Given by the app; false
    /// otherwise, so that nothing else rescues by accident.
    public let isForeground: @Sendable () async -> Bool
    /// The rescue entry running now; a second caller waits for it.
    private var rescueTask: Task<RescueResult?, Never>?
    /// A rescue entry is running. Its start and its end publish `.network`.
    public var rescuing: Bool { rescueTask != nil }
    /// When the one running started: tells it from the next. Nil without one.
    public private(set) var rescuingSince: Date?
    /// The phone has no network, as the app's monitor sees it.
    public var isOffline: Bool { network?.isOffline == true }
    /// What the last rescue observed, in memory only: cleared by a sync that
    /// reached a relay. `.notTested` never hides an earlier observation:
    /// see `at` for its age.
    public private(set) var lastRescue: (result: RescueResult, at: Date)?
    /// Counts the changes of network the monitor said.
    private var networkChanges = 0
    /// The network `lastRescue` began on.
    private var lastRescueNetwork = 0
    /// The phone changed network since `lastRescue` began: the relays that
    /// were silent then may answer now.
    public var lastRescueIsElsewhere: Bool { lastRescue != nil && lastRescueNetwork != networkChanges }
    /// The monitor's start, which the first sync waits for.
    private var networkStart: Task<Void, Never>?
    /// A transfer run is going; `transfersAgain`: the network changed
    /// meanwhile, another run follows (a run reads the network as it starts).
    private var transfersRunning = false
    private var transfersAgain = false
    /// Interval of the `.transfers` published while a run goes (plan,
    /// "change event"); one more follows the run's end.
    public static let transferTick: Duration = .milliseconds(250)
    /// The run the ticker publishes for: a ticker left asleep from an
    /// earlier run never publishes for the next one.
    private var transferRun = 0
    private var transferTicker: Task<Void, Never>?

    /// `sleep` waits out the delivery window (tests open it by hand).
    /// `network`: the app's monitor (`NetworkKindMonitor`), see `network`.
    public init(device: any DeviceHandle, runner: any CallRunner,
                onFailed: (@Sendable ([DeliveryChange]) async -> Void)? = nil,
                sleep: @escaping @Sendable (Duration) async -> Void = { try? await Task.sleep(for: $0) },
                network: (any NetworkWatching)? = nil,
                isForeground: @escaping @Sendable () async -> Bool = { false }) {
        self.device = device
        self.runner = runner
        self.onFailed = onFailed
        self.sleep = sleep
        self.network = network
        self.isForeground = isForeground
    }

    /// A new stream of changes; ends when the consumer stops iterating.
    public var changes: AsyncStream<CoreChange> {
        let id = UUID()
        let (stream, continuation) = AsyncStream<CoreChange>.makeStream()
        subscribers[id] = continuation
        continuation.onTermination = { [weak self] _ in
            Task { await self?.unsubscribe(id) }
        }
        return stream
    }

    private func unsubscribe(_ id: UUID) { subscribers[id] = nil }

    private func publish(_ change: CoreChange) {
        // The conversation reloads whole: no state change of it follows.
        if case .messages(let contact) = change { pendingDelivery[contact] = nil }
        for c in subscribers.values { c.yield(change) }
    }

    /// Notes state changes; the first one opens the window, the next ones
    /// join it, and the window's end publishes one `.delivery` per contact.
    private func noteDelivery(_ changes: [DeliveryChange]) {
        guard !changes.isEmpty, !closed else { return }
        for c in changes { pendingDelivery[c.contact, default: []].insert(c.messageId) }
        guard deliveryFlush == nil else { return }
        let window = Self.deliveryWindow, sleep = self.sleep
        deliveryFlush = Task { [weak self] in
            await sleep(window)
            await self?.flushDelivery()
        }
    }

    private func flushDelivery() {
        let batch = pendingDelivery
        pendingDelivery = [:]
        deliveryFlush = nil
        guard !closed else { return }
        for contact in batch.keys.sorted() {
            publish(.delivery(contact: contact, ids: batch[contact]!.sorted()))
        }
    }

    /// Publishes what a deletion touched: the conversations to reload whole,
    /// the chat list, and the pending count.
    /// After a deletion: the screens it touched reload; something deleted
    /// syncs at once, so that my other devices hear of it (`SyncDelete`).
    private func publishDeleted(_ outcome: DeleteOutcome) {
        var seen: Set<String> = []
        for c in outcome.changes where seen.insert(c.contact).inserted { publish(.messages(contact: c.contact)) }
        publish(.contacts)
        publish(.network)
        if outcome.deleted > 0 { Task { _ = await self.sync(reason: .afterSend) } }
    }

    /// One device call. An operation that needs the root and finds it
    /// locked (`RootLocked`) asks the app to unlock it (`rootUnlocker`:
    /// Face ID or the passcode), then runs once more.
    private func call<T: Sendable>(_ name: String, _ body: @escaping @Sendable (any DeviceHandle) throws -> T) async throws -> T {
        guard let unlocker = rootUnlocker else { return try await rawCall(name, body) }
        return try await RootRetry.run(unlock: unlocker) { try await rawCall(name, body) }
    }

    /// One device call, never retried: syncs (the core skips what needs the
    /// root while it is locked, and a sync must never raise a prompt) and
    /// the root's own calls.
    /// `onExpire`: what stops the call if the background time ends first.
    private func rawCall<T: Sendable>(_ name: String, onExpire: (@Sendable () -> Void)? = nil,
                                      _ body: @escaping @Sendable (any DeviceHandle) throws -> T) async throws -> T {
        if closed { throw CancellationError() }
        let device = self.device
        running += 1
        defer { running -= 1 }
        guard let onExpire else { return try await runner.run(name) { try body(device) } }
        return try await runner.run(name, onExpire: onExpire) { try body(device) }
    }

    /// Stops using the device before its files are erased (reset of a device
    /// removed from its account): new calls, syncs and transfer runs are
    /// refused, a run going is stopped (within one 64 KiB piece; its jobs
    /// resume at the next run, nothing failed), as is a rescue (at once, for
    /// good), then this waits for the sync and the calls in flight.
    public func close() async {
        closed = true
        // `closed` first: from here no run starts (`startTransfers`,
        // `rawCall`), so the stop below cannot be lost to a run beginning
        // after it, except one already past `rawCall`'s check: the wait
        // below stops that one again.
        device.stopAttachmentTransfers()
        device.stopRescue()
        transferTicker?.cancel()
        transferTicker = nil
        network?.cancel()
        deliveryFlush?.cancel()
        pendingDelivery = [:]
        if let inFlight { _ = await inFlight.value }
        while running > 0 {
            // A run that began after the stop above cleared it (the run's
            // start does): stop it again. Memory only, never the lock.
            if transfersRunning { device.stopAttachmentTransfers() }
            try? await Task.sleep(for: .milliseconds(10))
        }
    }

    // MARK: Root protection (security review M4)

    /// Unlocks the root when an operation finds it locked; `true` once it
    /// is open. Set by the app only (`RootController`): the extension never
    /// asks the owner for anything.
    private var rootUnlocker: (@Sendable () async -> Bool)?

    public func setRootUnlocker(_ unlocker: (@Sendable () async -> Bool)?) { rootUnlocker = unlocker }

    public func rootState() async throws -> RootState { try await rawCall("root-state") { try $0.rootState() } }
    public func rootProtected() async throws -> Bool { try await rawCall("root-protected") { try $0.rootProtected() } }
    /// Seals the seed to this device's protection `key` (32 bytes); the
    /// root stays unlocked until `lockRoot`.
    public func protectRoot(_ key: Data) async throws -> RootState {
        try await rawCall("root-protect") { try $0.protectRoot(key: key) }
    }
    /// Opens the root with `key`, kept in memory until `lockRoot`.
    public func unlockRoot(_ key: Data) async throws {
        try await rawCall("root-unlock") { try $0.unlockRoot(key: key) }
    }
    /// Seals the root again from the 24 words to a new `key` (the old one is gone).
    public func resealRoot(phrase: String, key: Data) async throws -> RootState {
        try await rawCall("root-reseal") { try $0.resealRoot(phrase: phrase, key: key) }
    }
    /// Forgets the key: the root is locked again at the next call. Runs
    /// even after `close` (nothing is read or written).
    public func lockRoot() async {
        let device = self.device
        _ = try? await runner.run("root-lock") { device.lockRoot() }
    }

    // MARK: Identity

    public func fingerprint() async throws -> String { try await call("fingerprint") { try $0.fingerprint() } }
    public func displayName() async throws -> String { try await call("name") { try $0.displayName() } }
    public func setDisplayName(_ name: String) async throws {
        try await call("name") { try $0.setDisplayName(name: name) }
        publish(.identity)
    }
    public func myCard() async throws -> (bytes: Data, text: String) {
        try await call("card") { d in
            (try d.contactCardBytes(), try d.contactCard(displayName: try d.displayName()))
        }
    }
    public func myDevices() async throws -> [MyDeviceInfo] { try await call("devices") { try $0.myDevices() } }
    /// Hands the root key to my device `id`; this one keeps it until the ack.
    public func transferAdmin(to id: String) async throws {
        try await call("transfer") { try $0.transferAdmin(deviceId: id) }
        publish(.devices)
    }
    public func adminTransferPending() async throws -> String? {
        try await call("transfer") { try $0.adminTransferPending() }
    }
    /// Set once a newer device list removed this device from the account.
    public func removed() async throws -> RemovedInfo? { try await call("removed") { try $0.removed() } }
    /// Removes my device `id` (administrator only); a sync sends the new list.
    public func removeDevice(_ id: String) async throws {
        try await call("remove-device") { try $0.removeDevice(deviceId: id) }
        publish(.devices)
        Task { _ = await self.sync(reason: .afterSend) }
    }
    /// This linked device asks my other devices to remove it (`leaveReady`
    /// is then true; a sync sends the request).
    public func leave() async throws {
        try await call("leave") { try $0.leave() }
        publish(.devices)
    }
    /// The administrator hands the root key to `id`, which removes this
    /// device at the ack (`leaveReady`).
    public func transferAndLeave(to id: String) async throws {
        try await call("transfer") { try $0.transferAndLeave(deviceId: id) }
        publish(.devices)
    }
    /// The request to be removed is queued: once sent, this device may be wiped.
    public func leaveReady() async throws -> Bool { try await call("leave-ready") { try $0.leaveReady() } }
    /// Where that request stands: wipe on `.left` only, leave again on `.expired`.
    public func leaveState() async throws -> LeaveState { try await call("leave-state") { try $0.leaveState() } }

    // MARK: Contacts

    public func contacts() async throws -> [Contact] { try await call("contacts") { try $0.contacts() } }
    public func addContact(card: Data, alias: String?) async throws -> String {
        let fp = try await call("add") { try $0.addContactBytes(card: card, alias: alias) }
        publish(.contacts)
        return fp
    }
    public func addContact(text: String, alias: String?) async throws -> String {
        let fp = try await call("add") { try $0.addContact(card: text, alias: alias) }
        publish(.contacts)
        return fp
    }
    public func setAlias(_ contact: String, alias: String) async throws {
        try await call("alias") { try $0.setAlias(contact: contact, alias: alias) }
        publish(.contacts)
    }
    /// Every contact's avatar, kept on this device only (never synced nor
    /// sent). A read: it does not wait for a sync.
    public func contactAvatars() async throws -> [ContactAvatarEntry] {
        try await call("avatars") { try $0.contactAvatars() }
    }
    /// Sets (or, with nil, clears) a contact's avatar on this device; the
    /// lists showing it reload on `.contacts`.
    public func setContactAvatar(_ contact: String, _ avatar: ContactAvatar?) async throws {
        try await call("avatar") { try $0.setContactAvatar(contact: contact, avatar: avatar) }
        publish(.contacts)
    }
    public func removeContact(_ contact: String) async throws {
        try await call("remove") { try $0.removeContact(contact: contact) }
        publish(.contacts)
    }
    /// Keeps the unsent text of a conversation (blank clears it). No change
    /// is published: nothing else shows a draft.
    public func setDraft(_ contact: String, text: String) async throws {
        try await call("draft-set") { try $0.setDraft(contact: contact, text: text) }
    }
    public func draft(_ contact: String) async throws -> String? {
        try await call("draft") { try $0.draft(contact: contact) }
    }
    public func markVerified(_ contact: String) async throws {
        try await call("verify") { try $0.markVerified(contact: contact) }
        publish(.contacts)
    }
    public func unmarkVerified(_ contact: String) async throws {
        try await call("unverify") { try $0.unmarkVerified(contact: contact) }
        publish(.contacts)
    }
    /// Blocks a contact: it leaves the contact and chat lists, its messages
    /// are dropped and nothing is sent to it. Synchronized with my devices.
    public func blockContact(_ contact: String) async throws {
        try await call("block") { try $0.blockContact(contact: contact) }
        publish(.contacts)
    }
    public func unblockContact(_ contact: String) async throws {
        try await call("unblock") { try $0.unblockContact(contact: contact) }
        publish(.contacts)
    }
    public func blockedContacts() async throws -> [Contact] {
        try await call("blocked") { try $0.blockedContacts() }
    }
    /// Blocked fingerprints that are no contact (a blocked requester), for
    /// the same list; `unblockContact` takes them.
    public func blockedFingerprints() async throws -> [String] {
        try await call("blocked-fp") { try $0.blockedFingerprints() }
    }
    public func safetyNumber(for contact: String) async throws -> [String] {
        try await call("safety") { try $0.safetyNumber(contact: contact) }
    }
    public func keyChanges(since: UInt64) async throws -> [KeyChange] {
        try await call("keys") { try $0.keyChanges(since: since) }
    }
    /// A page of the transparency log, newest first: up to `limit` entries
    /// older than the entry `before` (`LogEntry.id`; nil: from the newest).
    public func transparencyLog(limit: UInt32, before: Int64?, securityOnly: Bool) async throws -> [LogEntry] {
        try await call("log") { try $0.transparencyLog(limit: limit, before: before, securityOnly: securityOnly) }
    }
    /// Devices of a contact, as its card lists them.
    public func contactDevices(_ contact: String) async throws -> [MyDeviceInfo] {
        try await call("contactDevices") { try $0.contactDevices(contact: contact) }
    }

    // MARK: Contact requests

    /// Contact requests, hidden ones included (`ContactRequestInfo.hidden`).
    /// The chat list shows them: every change to one publishes `.contacts`.
    public func requests() async throws -> [ContactRequestInfo] {
        try await call("requests") { try $0.requests() }
    }
    public func requestSafetyNumber(_ fp: String) async throws -> [String] {
        try await call("request-safety") { try $0.requestSafetyNumber(fingerprint: fp) }
    }

    // MARK: Reports (anti-abuse spec §5)

    /// Received messages of `contact` a report can carry, oldest first.
    public func reportableMessages(_ contact: String) async throws -> [ReportableMessage] {
        try await call("reportable") { try $0.reportableMessages(contact: contact) }
    }
    /// The sealed report file on `contact` with the messages `ids` (none
    /// is allowed). Nothing is written: the caller attaches the bytes to
    /// the e-mail the person sends.
    public func buildReport(_ contact: String, messages ids: [Int64], category: ReportCategory,
                            moderationPublic: Data) async throws -> ReportFile {
        try await call("report") {
            try $0.buildReport(contact: contact, messageIds: ids, category: category,
                               moderationPublic: moderationPublic)
        }
    }
    /// The sealed report file on the contact request of `fp`.
    public func buildRequestReport(_ fp: String, category: ReportCategory,
                                   moderationPublic: Data) async throws -> ReportFile {
        try await call("report-request") {
            try $0.buildRequestReport(fingerprint: fp, category: category,
                                      moderationPublic: moderationPublic)
        }
    }
    // MARK: Moderation (anti-abuse spec §6.5 to §6.7)

    /// The bulletin applied and whether it excludes my identity. Read after
    /// each sync (`.network`): the bulletin arrives with one.
    public func moderationStatus() async throws -> ModerationStatus {
        try await call("moderation") { try $0.moderationStatus() }
    }
    /// Since when `contact` is excluded (`YYYY-MM-DD`); nil when it is
    /// not. Its conversation stays readable, its composer is off.
    public func contactExcludedSince(_ contact: String) async throws -> String? {
        try await call("contact-excluded") { try $0.contactExcludedSince(contact: contact) }
    }
    /// My appeal, dated now and signed by this device: the line the
    /// Contest e-mail carries.
    public func appeal() async throws -> String {
        try await call("appeal") { try $0.appeal() }
    }

    // MARK: Card (anti-abuse spec §7.2)

    /// A new introduction secret: every card given out before stops
    /// working. The new card goes to my contacts that are not blocked and
    /// to my other devices with the sync that follows.
    public func renewCard() async throws {
        try await call("renew-card") { try $0.renewCard() }
        publish(.identity)
        _ = await sync(reason: .afterSend)
    }

    /// The requester becomes a contact (not verified); returns its
    /// fingerprint. Its held messages show in its conversation. Accepting,
    /// refusing, blocking and inviting queue packets: a sync sends them now.
    public func acceptRequest(_ fp: String, alias: String?) async throws -> String {
        let contact: String
        do {
            contact = try await call("accept") { try $0.acceptRequest(fingerprint: fp, alias: alias) }
        } catch BarkingError.StaleCard {
            // The contact is added and the held packets replayed all the
            // same: only sealing the acceptance failed. The screens read the
            // store again, and the queued sends go out, before the error.
            publish(.contacts)
            publish(.messages(contact: fp))
            Task { _ = await self.sync(reason: .afterSend) }
            throw BarkingError.StaleCard
        }
        publish(.contacts)
        publish(.messages(contact: contact))
        Task { _ = await self.sync(reason: .afterSend) }
        return contact
    }
    /// Drops the request; nothing goes to the requester.
    public func refuseRequest(_ fp: String) async throws {
        try await call("refuse") { try $0.refuseRequest(fingerprint: fp) }
        publish(.contacts)
        Task { _ = await self.sync(reason: .afterSend) }
    }
    /// Drops the request and the requester's later invitations.
    public func blockRequest(_ fp: String) async throws {
        try await call("block-request") { try $0.blockRequest(fingerprint: fp) }
        publish(.contacts)
        Task { _ = await self.sync(reason: .afterSend) }
    }
    public func setRequestHidden(_ fp: String, hidden: Bool) async throws {
        try await call("request-hidden") { try $0.setRequestHidden(fingerprint: fp, hidden: hidden) }
        publish(.contacts)
    }
    /// The requests screen was opened: none is new any more.
    public func markRequestsSeen() async throws {
        try await call("requests-seen") { try $0.markRequestsSeen() }
        publish(.contacts)
    }
    /// What a full list of requests did since the last call, read and set
    /// back to zero in one step (spec B8): the Invitations screen shows it.
    public func takeRequestOverflow() async throws -> RequestOverflow {
        try await call("request-overflow") { try $0.takeRequestOverflow() }
    }
    /// The request's page was opened: a full list never gives it up for a
    /// new sender (spec B8). Nothing shown changes: no publish.
    public func markRequestOpened(_ fp: String) async throws {
        try await call("request-opened") { try $0.markRequestOpened(fingerprint: fp) }
    }
    /// Invites a contact who has not added me yet; within 24 hours of the
    /// last one: `BarkingError.TooSoon(retryAt:)`.
    public func invite(_ contact: String) async throws {
        try await call("invite") { try $0.invite(contact: contact) }
        publish(.contacts)
        Task { _ = await self.sync(reason: .afterSend) }
    }
    public func inviteStatus(_ contact: String) async throws -> InviteStatus {
        try await call("invite-status") { try $0.inviteStatus(contact: contact) }
    }
    public func setInviteNotifications(_ on: Bool) async throws {
        try await call("invite-notifications") { try $0.setInviteNotifications(on: on) }
    }
    /// Contacts whose devices were replaced, logged at or after `since` (Unix seconds).
    public func deviceChanges(since: UInt64) async throws -> [DeviceChange] {
        try await call("device-changes") { try $0.deviceChanges(since: since) }
    }

    // MARK: Messages

    public func messages(with contact: String) async throws -> [Message] {
        try await call("messages") { try $0.messagesWith(contact: contact) }
    }
    /// Recorded steps of the message `id` (`Message.id`), by date.
    public func messageRoute(_ id: Int64) async throws -> [RouteStepInfo] {
        try await call("route") { try $0.messageRoute(messageId: id) }
    }
    /// Queues `text` for `contact`; `replyTo`: the `Message.id` it answers
    /// (`BarkingError.MessageNotFound` if that row is gone or not quotable).
    /// `ttlSecs`: an ephemeral message, erased that long after it is seen
    /// (60 to 604 800 seconds, else `BarkingError.InvalidInput`); nil: a
    /// plain one.
    /// Returns the conversation's rows, read in the same call, before the
    /// sync starts: that sync holds the core through its network round, so
    /// a read after it would leave the sent bubble without its row (no
    /// details, no menu) until the round ends. Nil if that read failed.
    /// `clearingDraft`: the stored draft goes in that call too, once sent
    /// (a failed send keeps it); `false` if clearing it failed.
    @discardableResult
    public func send(_ text: String, to contact: String, replyTo: Int64? = nil,
                     ttlSecs: UInt32? = nil, clearingDraft: Bool = false) async throws -> SendResult {
        let result = try await call("send") { device -> SendResult in
            try device.sendText(contact: contact, text: text, replyTo: replyTo, ttlSecs: ttlSecs)
            let cleared = clearingDraft ? (try? device.setDraft(contact: contact, text: "")) != nil : false
            return SendResult(rows: try? device.messagesWith(contact: contact), draftCleared: cleared)
        }
        publish(.messages(contact: contact))
        Task { _ = await self.sync(reason: .afterSend) }
        return result
    }

    /// What `send` read and did in its call.
    public struct SendResult: Sendable {
        public let rows: [Message]?
        public let draftCleared: Bool
    }
    /// Replaces my reactions on message `messageId` of the conversation with
    /// `contact` (empty: removes mine); the packets leave with the next sync.
    public func setReactions(_ messageId: Int64, emojis: [String], contact: String) async throws {
        try await call("reactions") { try $0.setReactions(message: messageId, emojis: emojis) }
        publish(.messages(contact: contact))
        Task { _ = await self.sync(reason: .afterSend) }
    }
    /// The ephemeral rows `ids` are on screen: seen now. The core ignores
    /// rows that are not ephemeral or already seen; a sync starts at once
    /// so that my other devices start the countdown too (not hours later,
    /// if the app goes to the background first). Nothing is published: the
    /// conversation that reported them reloads itself.
    public func markSeen(_ ids: [Int64]) async throws {
        guard !ids.isEmpty else { return }
        try await call("seen") { try $0.markSeen(ids: ids) }
        Task { _ = await self.sync(reason: .afterSend) }
    }
    /// When the next ephemeral is due (Unix seconds); nil without any.
    public func nextExpiry() async throws -> UInt64? {
        try await call("next-expiry") { try $0.nextExpiry() }
    }
    /// Erases the ephemerals due now and publishes their rows (`.expired`).
    @discardableResult
    public func expireEphemeral() async throws -> [Int64] {
        let ids = try await call("expire") { try $0.expireEphemeral() }
        if !ids.isEmpty { publish(.expired(ids: ids)) }
        return ids
    }

    // MARK: Delivery

    /// Fresh delivery of the messages `ids`, in that order; a deleted or
    /// unknown id comes back `removed`.
    public func deliveriesOf(_ ids: [Int64]) async throws -> [DeliveryUpdate] {
        try await call("deliveries") { try $0.deliveriesOf(ids: ids) }
    }
    /// The message sheet of a sent message (nil: received, or unknown).
    public func messageDelivery(_ id: Int64) async throws -> MessageDelivery? {
        try await call("delivery") { try $0.messageDelivery(messageId: id) }
    }
    /// The send of my reactions on the message `id` toward its contact (nil:
    /// none tracked). It covers the contact send only: `ownCopies.total` can
    /// be 0 after a retry, which does not mean "no copies".
    public func reactionDelivery(_ id: Int64) async throws -> ReactionDelivery? {
        try await call("reaction-delivery") { try $0.reactionDelivery(message: id) }
    }
    /// Sends my reactions on the message `id` to `contact` again (a manual
    /// resend; a sync deposits them). The row is named here so every screen
    /// showing it updates, even offline.
    public func retryReactions(_ id: Int64, contact: String) async throws {
        try await call("retry-reactions") { try $0.retryReactions(message: id) }
        noteDelivery([DeliveryChange(contact: contact, messageId: id)])
        publish(.network)
        Task { _ = await self.sync(reason: .afterSend) }
    }
    /// Sent messages to `contact` per state (the "Sent" group titles).
    public func deliveryCounts(contact: String) async throws -> DeliveryCounts {
        try await call("delivery-counts") { try $0.deliveryCounts(contact: contact) }
    }
    /// A page of the sent messages to `contact` in `state`, newest first.
    public func deliveryPage(contact: String, state: DeliveryState, limit: UInt32, offset: UInt32) async throws -> [DeliveryRowInfo] {
        try await call("delivery-page") { try $0.deliveryPage(contact: contact, state: state, limit: limit, offset: offset) }
    }
    /// Deletes one message; the outcome says what it really did (spec §6.7).
    public func deleteMessage(_ id: Int64) async throws -> DeleteOutcome {
        let outcome = try await call("delete") { try $0.deleteMessage(messageId: id) }
        publishDeleted(outcome)
        return outcome
    }
    public func deleteMessages(_ ids: [Int64]) async throws -> DeleteOutcome {
        let outcome = try await call("delete") { try $0.deleteMessages(ids: ids) }
        publishDeleted(outcome)
        return outcome
    }
    /// Deletes every sent message still pending, all contacts.
    public func cancelAllPending() async throws -> DeleteOutcome {
        let outcome = try await call("cancel-all") { try $0.cancelAllPending() }
        publishDeleted(outcome)
        return outcome
    }
    /// Sends a not delivered message to `contact` again (same row, back to
    /// pending); a sync deposits it. The core returns no change, so the
    /// row is named here: every screen showing it updates, even offline.
    public func retryMessage(_ id: Int64, contact: String) async throws {
        try await call("retry") { try $0.retryMessage(messageId: id) }
        noteDelivery([DeliveryChange(contact: contact, messageId: id)])
        publish(.contacts)
        publish(.network)
        Task { _ = await self.sync(reason: .afterSend) }
    }
    /// Sends every not delivered message to `contact` again; returns how many.
    @discardableResult
    public func retryAll(contact: String) async throws -> Int {
        let n = try await call("retry-all") { try $0.retryAll(contact: contact) }
        publish(.messages(contact: contact))
        publish(.network)
        if n > 0 { Task { _ = await self.sync(reason: .afterSend) } }
        return Int(n)
    }
    /// The pending packets screen.
    public func pendingPackets() async throws -> PendingPackets {
        try await call("pending-packets") { try $0.pendingPackets() }
    }

    /// Reads the contacts back from the backup after a recovery, within `deadlineMs`
    /// (the restore's own budget by default, R56). `Unreachable` can be asked again.
    /// In the foreground, one that no relay answered is followed by a rescue
    /// entry and, if that reached a relay, by one more restore; never when a
    /// relay answered, too few though they were. `manual`: the user
    /// asked again, so the delay between two rescues does not apply.
    public func restoreContacts(manual: Bool, deadlineMs: UInt64 = Budget.restoreMs) async throws -> RestoreSummary {
        let summary = try await restoreOnce(deadlineMs: deadlineMs)
        guard case .unreachable(answered: false) = summary, !closed, await isForeground(), await rescue(manual: manual),
              await isForeground() else { return summary }
        return try await restoreOnce(deadlineMs: deadlineMs)
    }

    private func restoreOnce(deadlineMs: UInt64) async throws -> RestoreSummary {
        let summary = try await call("restore") { try $0.restoreContacts(deadlineMs: deadlineMs) }
        if case .found = summary { publish(.contacts); publish(.network) }
        return summary
    }

    /// Gives up the pending restore (Settings, after the owner confirmed):
    /// nothing is restored and a new backup can be turned on.
    public func abandonRestore() async throws {
        try await call("abandon-restore") { try $0.abandonRestore() }
    }

    // MARK: Contacts backup

    /// State of the contacts backup.
    public func backupStatus() async throws -> BackupStatus {
        try await call("backup-status") { try $0.backupStatus() }
    }
    /// Turns the backup on and writes it within `deadlineMs`. One foreground
    /// sync's budget by default: the call holds the database lock for its
    /// whole round, so it stays under the other calls' lock wait.
    public func enableBackup(deadlineMs: UInt64 = Budget.appSyncMs) async throws -> BackupStatus {
        try await call("backup-enable") { try $0.enableBackup(deadlineMs: deadlineMs) }
    }
    /// Turns the backup off and erases it from its nodes within `deadlineMs`
    /// (same budget as `enableBackup`); how far the erase got (R57).
    @discardableResult
    public func eraseBackup(deadlineMs: UInt64 = Budget.appSyncMs) async throws -> EraseSummary {
        try await call("backup-erase") { try $0.eraseBackup(deadlineMs: deadlineMs) }
    }

    public func chatSummaries() async throws -> [ChatSummary] {
        try await call("chats") { try $0.chatSummaries() }
    }
    public func unreadCounts() async throws -> [String: Int] {
        let counts = try await call("unread") { try $0.unreadCounts() }
        return Dictionary(counts.map { ($0.contact, Int($0.count)) }, uniquingKeysWith: { a, _ in a })
    }
    public func markRead(_ contact: String, upTo: Int64) async throws {
        try await call("read") { try $0.markRead(contact: contact, upTo: upTo) }
        publish(.contacts)
    }

    // MARK: Network

    /// Key maintenance of the app coming to the front (spec PQ §5.2), before
    /// its sync: a rotation of this device's key packets when due. Never
    /// retried and never a prompt; a failure waits for the next return to
    /// the front. The notification extension never calls it.
    public func maintainPrekeys() async {
        _ = try? await rawCall("maintain-prekeys") { try $0.maintainPrekeys() }
    }

    /// Searches my identity's stamp (anti-abuse spec F3 §7.3) in slices of
    /// `Budget.stampSliceMs` while `keepGoing` holds, until it is found;
    /// then a sync sends the invitations that waited for it. Until then no
    /// invitation leaves. One run at a time: a call during a run returns at
    /// once. A failed slice ends the run; the next return to the front
    /// starts another, which loses nothing (each slice starts afresh).
    /// The app only, in the foreground: background priority costs a factor
    /// 12 (anti-abuse plan lot 0.2).
    public func prepareStamp(while keepGoing: @escaping @Sendable () async -> Bool = { true }) async {
        guard !stamping else { return }
        stamping = true
        defer { stamping = false }
        while !closed, await keepGoing() {
            guard let progress = try? await rawCall("stamp", { try $0.computeStamp(budgetMs: Budget.stampSliceMs) })
            else { return }
            stampProgress = progress
            publish(.stamp)
            if progress.ready {
                if progress.found { _ = await sync(reason: .afterSend) }
                return
            }
        }
    }

    /// One sync at a time: a request during a full sync gets that sync's
    /// outcome. During a quick sync it waits for it, then runs its own: a
    /// quick sync deposits no message (a send would wait for the next timer).
    ///
    /// In the foreground, a sync that reached no relay is followed by a
    /// rescue entry and, if that reached one, by one more sync; a request
    /// meanwhile gets the outcome of it all. `.background` never waits for
    /// that: the app is leaving.
    public func sync(reason: SyncReason) async -> SyncOutcome {
        guard reason != .background else {
            await waitForQuickSync()
            return await runSync("sync", quick: false) { try $0.sync(deadlineMs: Budget.appSyncMs) }
        }
        if let round {
            if reason == .pull { pulled = true }
            return await round.value
        }
        pulled = reason == .pull
        let task = Task { await runRound() }
        round = task
        return await task.value
    }

    /// One `sync(reason:)`. It clears `round` itself, as soon as its outcome
    /// is known (`runSync` for a sync that settles it): a request from then
    /// on starts a new one.
    private func runRound() async -> SyncOutcome {
        await waitForQuickSync()
        var outcome = await runSync("sync", quick: false, inRound: true) { try $0.sync(deadlineMs: Budget.appSyncMs) }
        guard outcome.reachedNobody else { return outcome }
        if !closed, await isForeground(), await rescue(manual: pulled), let again = await syncAfterRescue() {
            guard again.reachedNobody else { return again }
            outcome = again
        }
        round = nil
        // Not if a sync beside the round had something to say meanwhile.
        if unsettled { record(outcome) }
        return outcome
    }

    /// The sync that follows a rescue: always one that starts after it. Nil
    /// if the app is no longer in front.
    private func syncAfterRescue() async -> SyncOutcome? {
        while !closed {
            if let task = inFlight {
                _ = await task.value
                finish(task)
                continue
            }
            guard await isForeground() else { return nil }
            guard inFlight == nil else { continue }
            return await runSync("sync", quick: false, inRound: true) { try $0.sync(deadlineMs: Budget.appSyncMs) }
        }
        return nil
    }

    /// Runs a rescue entry, or waits for the one running. True if it reached
    /// a relay: worth one more try.
    private func rescue(manual: Bool) async -> Bool {
        let task: Task<RescueResult?, Never>
        if let rescueTask {
            task = rescueTask
        } else {
            task = Task { await runRescue(manual: manual) }
            rescueTask = task
            rescuingSince = Date()
            publish(.network)
        }
        guard case .reached(let relays)? = await task.value else { return false }
        return relays > 0
    }

    private func runRescue(manual: Bool) async -> RescueResult? {
        let started = Date(), network = networkChanges
        let result = try? await rawCall("rescue") { try $0.rescueEntry(manual: manual, deadlineMs: Budget.rescueMs) }
        rescueTask = nil
        rescuingSince = nil
        // A sync beside it reached a relay: what the rescue saw is outdated.
        let outdated = lastSync?.networkUp == true && lastSyncAt.map { $0 >= started } == true
        if let result, !outdated, result != .notTested || lastRescue == nil {
            lastRescue = (result, Date())
            lastRescueNetwork = network
        }
        publish(.network)
        return result
    }

    /// The app leaves the foreground: the rescue going ends at once, and the
    /// site of the list is no longer contacted.
    public func leftForeground() {
        guard let task = rescueTask else { return }
        let device = self.device
        device.cancelRescue()
        // One that had not begun in the core yet missed it: again, until
        // this rescue is over. A later one is another task.
        Task {
            while rescueTask == task {
                device.cancelRescue()
                try? await Task.sleep(for: .milliseconds(10))
            }
        }
    }

    /// A full sync that starts after the sync in flight, never sharing it: a
    /// setting the core reads at the start of a sync (the push settings)
    /// was just changed, and a sync started before would miss it. The
    /// wake-up subscriptions are placed here, not at the next timer tick.
    public func syncAfterSettings() async -> SyncOutcome {
        while let task = round ?? inFlight {
            _ = await task.value
            finish(task)
        }
        return await sync(reason: .pull)
    }

    /// The short sync of a background (receipt) wake, within
    /// `Budget.appQuickSyncMs`: my mailboxes of yesterday and today, and
    /// those where a sent message awaits its receipt; then receipts only.
    /// During any sync it gets that sync's outcome (a full one fetches all of
    /// these too). A failure gives `networkUp: false`.
    public func quickSync() async -> SyncOutcome {
        await runSync("quick-sync", quick: true) { try $0.quickSync(deadlineMs: Budget.appQuickSyncMs) }
    }

    /// The full sync of a background refresh, within `Budget.refreshSyncMs`.
    /// Its outcome carries the new messages to notify.
    public func refreshSync() async -> SyncOutcome {
        await waitForQuickSync()
        return await runSync("refresh", quick: false) { try $0.sync(deadlineMs: Budget.refreshSyncMs) }
    }

    /// Waits out a quick sync in flight (a full sync must not take its outcome).
    private func waitForQuickSync() async {
        while inFlightQuick, let task = inFlight {
            _ = await task.value
            if inFlight == task { finish(task) }
        }
    }

    /// Clears the sync in flight, if it is still `task`.
    private func finish(_ task: Task<SyncOutcome, Never>) {
        guard inFlight == task else { return }
        inFlight = nil
        inFlightQuick = false
    }

    /// The outcome of a sync is known: it ends the round it ran in
    /// (`inRound`), unless no relay answered.
    private func settle(_ outcome: SyncOutcome, inRound: Bool) -> SyncOutcome {
        if inRound, !outcome.reachedNobody { round = nil }
        return outcome
    }

    private func record(_ outcome: SyncOutcome) {
        unsettled = false
        lastSync = outcome
        lastSyncAt = Date()
        if outcome.networkUp { lastRescue = nil }
        publish(.network)
    }

    private func runSync(_ name: String, quick: Bool, inRound: Bool = false,
                         _ body: @escaping @Sendable (any DeviceHandle) throws -> SyncSummary) async -> SyncOutcome {
        await startNetwork()
        if let inFlight { return settle(await inFlight.value, inRound: inRound) }
        if closed {
            return settle(SyncOutcome(networkUp: false, received: 0, sent: 0, lines: ["$ barking sync"]), inRound: inRound)
        }
        let started = DispatchTime.now()
        let task = Task { () -> SyncOutcome in
            do {
                let summary = try await rawCall(name, body)
                #if BARKING_DEV
                // The batch measured on the phone (anti-abuse plan 10.3).
                if let record = BenchRecord.admission(summary) {
                    try? BenchStore.shared().append(record)
                    SharedPaths.devExportBench()
                }
                #endif
                return SyncOutcome.from(summary)
            } catch {
                return SyncOutcome(networkUp: false, received: 0, sent: 0,
                                   lines: ["$ barking sync", "internet: network unreachable, nothing is lost"])
            }
        }
        inFlight = task
        inFlightQuick = quick
        publish(.syncStarted)
        let outcome = settle(await task.value, inRound: inRound)
        // A full sync waiting for this one may have cleared it and started.
        finish(task)
        // Nobody reached: said at the round's end only (`runRound`).
        if outcome.reachedNobody, inRound || unsettled { unsettled = true } else { record(outcome) }
        // Contact requests show in the chat list: one that moved reloads it.
        if outcome.received > 0 || outcome.sent > 0 || !outcome.requestContacts.isEmpty { publish(.contacts) }
        // It expired first: the rows it erased leave every screen.
        if !outcome.expired.isEmpty { publish(.expired(ids: outcome.expired)) }
        // A new message (or a copy of one I sent from another device)
        // reloads its conversation whole; the others, whose state alone
        // changed, refresh their rows after the window.
        noteDelivery(outcome.deliveryChanges)
        if !outcome.failed.isEmpty { await onFailed?(outcome.failed) }
        for contact in Set(outcome.newMessageContacts + outcome.syncedContacts + outcome.reactionContacts).sorted() {
            publish(.messages(contact: contact))
        }
        // The transfers follow, within what the sync left of the app's work.
        let elapsedMs = (DispatchTime.now().uptimeNanoseconds - started.uptimeNanoseconds) / 1_000_000
        if let deadline = Budget.transferDeadline(elapsedMs: elapsedMs) { startTransfers(deadlineMs: deadline) }
        return outcome
    }

    // MARK: Attachment transfers (plan, "network kind")

    /// Starts the network monitor once and waits until the device has its
    /// network: the first sync's automatic resends read it.
    private func startNetwork() async {
        guard let network, !closed else { return }
        if networkStart == nil {
            let device = self.device
            let changed: @Sendable (Bool) -> Void = { [weak self] backOnline in
                Task { await self?.pathChanged(backOnline: backOnline) }
            }
            networkStart = Task { await network.start(device: device, changed: changed) }
        }
        await networkStart?.value
    }

    /// The monitor says so: also what the last rescue saw of the relays is
    /// no longer said.
    private func pathChanged(backOnline: Bool) async {
        networkChanges += 1
        if lastRescue != nil { publish(.network) }
        await networkChanged(backOnline: backOnline)
    }

    /// A path change: a run on the new network and, when the phone is back
    /// online, a sync if the last one reached nobody.
    private func networkChanged(backOnline: Bool = false) async {
        startTransfers(deadlineMs: Budget.appWorkMs - Budget.shutdownMs)
        guard backOnline else { return }
        guard !resuming else { cameBackAgain = true; return }
        resuming = true
        await resume()
        resuming = false
    }

    /// The phone is back online: "offline" is outdated and, in the
    /// foreground, a sync that reached nobody is tried again at once. Its
    /// rescue is manual (no delay since the last one) only if that one saw
    /// the phone offline. One at a time, however often the path comes back.
    private func resume() async {
        guard !closed, !isOffline else { return }
        var wasOffline = dropOfflineRescue()
        // What began before the return may have missed the network.
        if let task = round ?? inFlight {
            _ = await task.value
            finish(task)
            if dropOfflineRescue() { wasOffline = true }
        }
        guard !closed, lastSync?.reachedNobody == true, await isForeground(), !isOffline else { return }
        cameBackAgain = false
        _ = await sync(reason: wasOffline ? .pull : .foreground)
        // A cut during that sync is over too; the timer does the next one.
        if cameBackAgain, !isOffline { dropOfflineRescue() }
    }

    /// Forgets a rescue that saw the phone offline. True if there was one.
    @discardableResult
    private func dropOfflineRescue() -> Bool {
        guard lastRescue?.result == .offline else { return false }
        lastRescue = nil
        publish(.network)
        return true
    }

    /// One run at a time; a request during a run gives one more after it.
    /// The app's core only (`network`), never after `close`: every run
    /// starts here, checked on this actor, so none begins once `close` set
    /// `closed`.
    private func startTransfers(deadlineMs: UInt64) {
        guard network != nil, !closed else { return }
        guard !transfersRunning else { transfersAgain = true; return }
        transfersRunning = true
        transferRun += 1
        startTicker(run: transferRun)
        Task { await runTransfers(deadlineMs: deadlineMs) }
    }

    /// Messages whose attachments are all up are sealed by the run: they
    /// leave with a sync at once rather than the next timer.
    private func runTransfers(deadlineMs: UInt64) async {
        // The background time running out stops the run within one piece
        // (memory only, never the lock): no chunk is written under the
        // database lock while the app is suspended (final review R1). Its
        // jobs resume at the next run.
        let device = self.device
        let expired = OSAllocatedUnfairLock(initialState: false)
        let summary = try? await rawCall("transfers", onExpire: {
            expired.withLock { $0 = true }
            device.stopAttachmentTransfers()
        }) {
            try $0.runAttachmentTransfers(deadlineMs: deadlineMs)
        }
        // Out of background time: no new run until the next sync (the
        // return to the foreground starts one), which would get no time.
        if expired.withLock({ $0 }) { transfersAgain = false }
        transfersRunning = false
        transferTicker?.cancel()
        transferTicker = nil
        if !closed { publish(.transfers) }
        if (summary?.sealed ?? 0) > 0 { Task { _ = await self.sync(reason: .afterSend) } }
        if transfersAgain {
            transfersAgain = false
            await networkChanged()
        }
    }

    /// Publishes `.transfers` every `transferTick` (through `sleep`) while
    /// run `run` goes.
    private func startTicker(run: Int) {
        transferTicker?.cancel()
        let sleep = self.sleep, interval = Self.transferTick
        transferTicker = Task { [weak self] in
            while true {
                await sleep(interval)
                guard !Task.isCancelled, let self, await self.tick(run: run) else { return }
            }
        }
    }

    /// One tick of run `run`; `false` once it is over.
    private func tick(run: Int) -> Bool {
        guard transfersRunning, transferRun == run, !closed else { return false }
        publish(.transfers)
        return true
    }

    // MARK: Attachments (spec partie C)

    /// Sends `items` (prepared files, moved into the attachment directory)
    /// with `caption` to `contact`; `replyTo` and `ttlSecs` as `send`. The
    /// message shows at once, `Pending`, its attachments `Uploading`; a run
    /// starts with the app's work budget and seals it once they are up.
    /// Returns its `Message.id`.
    public func sendAttachments(_ items: [AttachmentInput], to contact: String, caption: String,
                                replyTo: Int64? = nil, ttlSecs: UInt32? = nil) async throws -> Int64 {
        let ids = try await call("send-attachments") {
            try $0.sendAttachments(contacts: [contact], items: items, caption: caption,
                                   replyTo: replyTo, ttlSecs: ttlSecs)
        }
        guard let id = ids.first else { throw BarkingError.InvalidInput(detail: "no message") }
        publish(.messages(contact: contact))
        publish(.contacts)
        startTransfers(deadlineMs: Budget.appWorkMs - Budget.shutdownMs)
        return id
    }

    // MARK: Share queue (spec partie G)

    /// Queues `items` (sources the share extension staged, moved into the
    /// attachment directory) with `caption` to each of `contacts`: one
    /// message each, shown at once with its items "Préparation" until the
    /// app prepares them. Returns the messages, in the order of `contacts`.
    public func queueAttachments(_ items: [QueuedInput], to contacts: [String], caption: String) async throws -> [Int64] {
        let ids = try await call("queue-attachments") {
            try $0.queueAttachments(contacts: contacts, items: items, caption: caption)
        }
        for contact in Set(contacts) { publish(.messages(contact: contact)) }
        publish(.contacts)
        return ids
    }
    /// The queued batches to prepare, oldest first. The app only.
    public func queuedBatches() async throws -> [QueuedBatch] {
        try await call("queued-batches") { try $0.queuedBatches() }
    }
    /// Completes queued `batch` with what the app prepared (`nil`: an item
    /// not prepared). The messages continue as a send: a run starts with
    /// the app's work budget, as after `sendAttachments`. `NotFound` when
    /// the batch is gone. Returns the messages still waiting for it.
    public func completeQueued(_ batch: Int64, items: [AttachmentInput?]) async throws -> [Int64] {
        let ids = try await call("complete-queued") { try $0.completeQueued(batch: batch, items: items) }
        // The bubbles leave "Préparation" (or become "Plus disponible").
        publish(.transfers)
        publish(.contacts)
        if !ids.isEmpty { startTransfers(deadlineMs: Budget.appWorkMs - Budget.shutdownMs) }
        return ids
    }
    /// The contacts a share may go to: not blocked, the most recent first.
    public func shareTargets() async throws -> [ShareTarget] {
        try await call("share-targets") { try $0.shareTargets() }
    }

    /// The attachments of message `messageId`, in album order, with the
    /// progress of a run going now. A read.
    public func attachments(of messageId: Int64) async throws -> [AttachmentInfo] {
        try await call("attachments") { try $0.attachments(messageId: messageId) }
    }
    /// "Toucher pour télécharger": the attachment downloads in a run started now.
    public func downloadAttachment(_ messageId: Int64, index: UInt8) async throws {
        try await call("attachment-download") { try $0.downloadAttachment(messageId: messageId, index: index) }
        startTransfers(deadlineMs: Budget.appWorkMs - Budget.shutdownMs)
    }
    /// Cancels a transfer of the conversation with `contact`: a download
    /// stops; an upload not sealed yet erases its message (nothing was
    /// sent), so the conversation and the chat list reload.
    public func cancelAttachment(_ messageId: Int64, index: UInt8, contact: String) async throws {
        try await call("attachment-cancel") { try $0.cancelAttachment(messageId: messageId, index: index) }
        publish(.messages(contact: contact))
        // The erased message may have been the chat list's last one.
        publish(.contacts)
    }
    /// "Réessayer": the failed transfers of the message, in a run started now.
    public func retryAttachment(_ messageId: Int64) async throws {
        try await call("attachment-retry") { try $0.retryAttachment(messageId: messageId) }
        startTransfers(deadlineMs: Budget.appWorkMs - Budget.shutdownMs)
    }
    /// "Demander à nouveau": the ask leaves with a sync started at once.
    public func askAgain(_ messageId: Int64, index: UInt8) async throws -> AskOutcome {
        let outcome = try await call("attachment-ask") { try $0.askAttachmentAgain(messageId: messageId, index: index) }
        Task { _ = await self.sync(reason: .afterSend) }
        return outcome
    }

    /// A received voice was played for the first time: it stays on this
    /// device and publishes nothing (the bubble reads the player's
    /// `playedNow`). True when it was marked now.
    public func markVoicePlayed(_ messageId: Int64, index: UInt8) async throws -> Bool {
        try await call("voice-played") { try $0.markVoicePlayed(messageId: messageId, index: index) }
    }
    /// The next voice of `contact` to play after message `after`: unplayed,
    /// `Ready`, alone in its message; nil at the end. A read.
    public func nextUnplayedVoice(contact: String, after: Int64) async throws -> Int64? {
        try await call("voice-next") { try $0.nextUnplayedVoice(contact: contact, after: after) }
    }

    /// Whether a rescue entry may fetch the relay list from its site.
    public func relayListWeb() async throws -> Bool { try await call("list-web") { try $0.relayListWeb() } }
    public func setRelayListWeb(_ on: Bool) async throws {
        try await call("list-web-set") { try $0.setRelayListWeb(on: on) }
    }
    /// Contacts with that site by UTC day since 1970, newest first.
    public func relayListUsage() async throws -> [RelayListUsage] {
        try await call("list-usage") { try $0.relayListUsage() }
    }

    public func nodes() async throws -> [NodeInfo] { try await call("nodes") { try $0.nodes() } }
    public func addNode(id: String, addr: String) async throws {
        try await call("node") { try $0.addNode(id: id, addr: addr) }
        publish(.network)
    }
    public func nodeDetail(id: String) async throws -> NodeDetail {
        try await call("node-detail") { try $0.nodeDetail(id: id) }
    }
    public func refreshNodeInfo(id: String) async throws -> NodeDetail {
        let detail = try await call("node-refresh") { try $0.refreshNodeInfo(id: id) }
        publish(.network)
        return detail
    }
    /// `refreshNodeInfo` for a relay just added: one that answers carries the
    /// next sync.
    public func checkAddedNode(id: String) async throws -> NodeDetail {
        let detail = try await call("node-check") { try $0.checkAddedNode(id: id) }
        publish(.network)
        return detail
    }
    public func removeNode(id: String) async throws {
        try await call("node-remove") { try $0.removeNode(id: id) }
        publish(.network)
    }
    public func blockNode(id: String) async throws {
        try await call("node-block") { try $0.blockNode(id: id) }
        publish(.network)
    }
    public func unblockNode(id: String) async throws {
        try await call("node-unblock") { try $0.unblockNode(id: id) }
        publish(.network)
    }
    public func blockedNodes() async throws -> [BlockedNode] {
        try await call("blocked-nodes") { try $0.blockedNodes() }
    }
    /// Adds the nodes the app was built with (one call), unless dismissed.
    public func addDefaultNodes(_ entries: [DefaultNode]) async throws {
        try await call("default-nodes") { try $0.addDefaultNodes(entries: entries) }
        publish(.network)
    }
    /// Restores the dismissed default nodes; how many came back.
    public func resetDefaultNodes(_ entries: [DefaultNode]) async throws -> Int {
        let restored = try await call("default-nodes-reset") { try $0.resetDefaultNodes(entries: entries) }
        publish(.network)
        return Int(restored)
    }
    public func dismissedDefaultsCount() async throws -> Int {
        Int(try await call("dismissed-defaults") { try $0.dismissedDefaultsCount() })
    }
    /// How many nodes would still be usable if `id` were blocked.
    public func usableNodesIfBlocked(id: String) async throws -> Int {
        Int(try await call("usable-if-blocked") { try $0.usableNodesIfBlocked(id: id) })
    }
    /// Wake-up settings (`nil`: push off), used from the next full sync.
    public func setPush(_ settings: PushSettings?) async throws {
        try await call("push") { try $0.setPush(settings: settings) }
    }
    public func notificationPrefs() async throws -> NotificationPrefs {
        try await call("notification-prefs") { try $0.notificationPrefs() }
    }
    public func setInstant(_ on: Bool) async throws {
        try await call("instant") { try $0.setInstant(on: on) }
    }
    public func setPreview(_ preview: PushPreview) async throws {
        try await call("preview") { try $0.setPreview(preview: preview) }
    }
    /// Notes that a push woke the app now; a failure changes nothing.
    public func noteWake() async {
        let now = UInt64(Date().timeIntervalSince1970)
        try? await call("note-wake") { try $0.noteWake(atSecs: now) }
    }
    public func wakeStatus() async throws -> WakeStatus {
        try await call("wake-status") { try $0.wakeStatus() }
    }
    /// Packets no node accepted yet (the pending packets screen's count).
    public func pendingCount() async throws -> Int { Int(try await call("pending") { try $0.pendingCount() }) }

    // MARK: Media (spec GIF §6.6, spec media §6)

    /// The provider of `kind`: its tab's brand, warning and consent.
    public func mediaProvider(for kind: MediaKindInfo) async throws -> MediaProviderInfo {
        try await call("media-provider") { $0.mediaProviderFor(kind: kind) }
    }
    /// The providers the app uses now, each once, in the order of the kinds.
    public func mediaProviders() async throws -> [MediaProviderInfo] {
        try await call("media-providers") { $0.mediaProviders() }
    }
    /// The settings; `enabled` is the consent of the provider of GIFs.
    public func mediaSettings() async throws -> MediaSettingsInfo { try await call("media-settings") { try $0.mediaSettings() } }
    /// After the warning was accepted. The change leaves for my other
    /// devices with the next sync, started at once (as after a send).
    /// Returns the settings read in the same call, before that sync holds
    /// the core (nil if that read failed; the write stands).
    @discardableResult
    public func enableMediaProvider(_ provider: UInt8, warningVersion: UInt16) async throws -> MediaSettingsInfo? {
        try await mediaWrite("media-enable") { try $0.enableMediaProvider(provider: provider, warningVersion: warningVersion) }
    }
    /// As `enableMediaProvider`.
    @discardableResult
    public func disableMediaProvider(_ provider: UInt8) async throws -> MediaSettingsInfo? {
        try await mediaWrite("media-disable") { try $0.disableMediaProvider(provider: provider) }
    }
    /// As `enableMediaProvider`.
    @discardableResult
    public func setMediaAutoLoad(_ on: Bool) async throws -> MediaSettingsInfo? {
        try await mediaWrite("media-auto-load") { try $0.setMediaAutoLoad(on: on) }
    }
    /// As `enableMediaProvider`. Only has an effect with auto-play.
    @discardableResult
    public func setMediaClipSound(_ on: Bool) async throws -> MediaSettingsInfo? {
        try await mediaWrite("media-clip-sound") { try $0.setMediaClipSound(on: on) }
    }
    /// A media settings write, the settings read back in the same call, then the sync.
    private func mediaWrite(_ name: String,
                            _ body: @escaping @Sendable (any DeviceHandle) throws -> Void) async throws -> MediaSettingsInfo? {
        let settings = try await call(name) { device -> MediaSettingsInfo? in
            try body(device)
            return try? device.mediaSettings()
        }
        Task { _ = await self.sync(reason: .afterSend) }
        return settings
    }
    // Each call that may reach the provider, or sends a GIF, carries the
    // phone's UTC offset at that moment: its use counts on the user's own
    // date (`GifDay`), DST and travel included.
    public func mediaSearch(kind: MediaKindInfo, _ query: String, page: UInt32) async throws -> MediaPageInfo {
        let offset = GifDay.utcOffset()
        return try await call("media-search") { try $0.mediaSearch(kind: kind, query: query, page: page, utcOffsetSecs: offset) }
    }
    public func mediaTrending(kind: MediaKindInfo, page: UInt32) async throws -> MediaPageInfo {
        let offset = GifDay.utcOffset()
        return try await call("media-trending") { try $0.mediaTrending(kind: kind, page: page, utcOffsetSecs: offset) }
    }
    /// A sheet preview's bytes, from the core (consent, hosts, counted).
    public func mediaPreview(kind: MediaKindInfo, url: String) async throws -> Data {
        let offset = GifDay.utcOffset()
        return try await call("media-preview") { try $0.mediaPreview(kind: kind, url: url, utcOffsetSecs: offset) }
    }
    public func gifData(kind: UInt8, provider: UInt8, id: String) async throws -> MediaDataInfo {
        let offset = GifDay.utcOffset()
        return try await call("gif-data") { try $0.mediaData(kind: kind, provider: provider, id: id, utcOffsetSecs: offset) }
    }
    /// Queues `gif` for `contact`, as `send` a text (same `replyTo` and
    /// `ttlSecs` rules); the conversation's rows, read in the same call.
    @discardableResult
    public func sendGif(_ gif: MediaInfo, to contact: String, replyTo: Int64? = nil,
                        ttlSecs: UInt32? = nil) async throws -> [Message]? {
        let offset = GifDay.utcOffset()
        let rows = try await call("send-gif") { device -> [Message]? in
            try device.sendMedia(contact: contact, media: gif, utcOffsetSecs: offset, replyTo: replyTo, ttlSecs: ttlSecs)
            return try? device.messagesWith(contact: contact)
        }
        publish(.messages(contact: contact))
        Task { _ = await self.sync(reason: .afterSend) }
        return rows
    }
    /// Usage of the last `days` local days with a use, newest first (this
    /// device). `day` is a date (`GifDay`), not an instant.
    public func mediaUsage(days: UInt8) async throws -> [MediaUsageDayInfo] {
        try await call("media-usage") { try $0.mediaUsage(days: days) }
    }

    // MARK: Linking

    public func linkOffer() async throws -> Data { try await call("offer") { try $0.linkOffer() } }
    public func linkDevice(request: Data, history: Bool) async throws -> Data {
        let package = try await call("link") { try $0.linkDevice(request: request, withHistory: history) }
        publish(.devices)
        return package
    }
    public func isPendingLink() async throws -> Bool { try await call("pending") { try $0.isPendingLink() } }
    public func finishLink(_ package: Data) async throws {
        try await call("finish") { try $0.finishLink(package: package) }
        publish(.contacts)
        publish(.devices)
    }
}
