import Foundation
@testable import BarkingKit

/// In-memory stand-in for the FFI `Device`: records calls, returns canned data.
final class FakeDevice: DeviceHandle, @unchecked Sendable {
    private let lock = NSLock()
    private var _syncCalls = 0
    private var _sent: [(contact: String, text: String, replyTo: Int64?)] = []
    private var _reactions: [Int64: [String]] = [:]
    var syncDelay: TimeInterval = 0
    /// Models the core's lock: a sync holds it this long (its network
    /// round) and a write (`setDraft`) waits for it, as in barking-ffi
    /// (`with_core`). Reads join the sync's lock and do not wait.
    var networkDelay: TimeInterval = 0
    private let coreGate = NSLock()
    /// `sendText` writes its row, as the core does, so a read sees it.
    var sentRowsAppear = false
    private var nextSentId: Int64 = 1000
    var summary = SyncSummary(itemsReceived: 0, sent: 0, newMessages: [], networkUp: true, error: nil)
    var contactList: [Contact] = []
    var messageList: [String: [Message]] = [:]
    /// Route of each message, by message id.
    var routes: [Int64: [RouteStepInfo]] = [:]
    var verified: Set<String> = []
    var reads: [(String, Int64)] = []
    var unread: [UnreadCount] = []
    var keyChangeList: [KeyChange] = []
    /// The transparency log, newest first.
    var logEntries: [LogEntry] = []
    /// Devices of each contact's card.
    var contactDeviceList: [String: [MyDeviceInfo]] = [:]
    var devicesList: [MyDeviceInfo] = []
    var removedInfo: RemovedInfo?
    var removedError: Error?
    private var _transferredTo: [String] = []
    var transferredTo: [String] { lock.withLock { _transferredTo } }
    var pending = false
    /// Packets no node accepted yet (`pendingCount`).
    var pendingCountValue: UInt32 = 0
    var sendError: Error?
    /// Thrown by markVerified / unmarkVerified when set.
    var verifyError: Error?
    private var _linkCalls = 0
    private var _summaryCalls = 0
    var summaryCalls: Int { lock.withLock { _summaryCalls } }
    var linkCalls: Int { lock.withLock { _linkCalls } }

    var syncCalls: Int { lock.withLock { _syncCalls } }
    var sent: [(contact: String, text: String, replyTo: Int64?)] { lock.withLock { _sent } }
    /// My reactions by message row, as `setReactions` last set them.
    var reactions: [Int64: [String]] { lock.withLock { _reactions } }

    func fingerprint() throws -> String { "fp-me" }
    func displayName() throws -> String { "Me" }
    func setDisplayName(name: String) throws {}
    /// When set, `contacts()` throws it.
    var contactsError: Error?
    func contacts() throws -> [Contact] {
        if let contactsError { throw contactsError }
        return contactList
    }
    private var _messagesCalls = 0
    /// How many times `messagesWith` ran (a conversation's full reloads).
    var messagesCalls: Int { lock.withLock { _messagesCalls } }
    /// While on, a read of the messages waits in the fake until it is
    /// turned off (5 s at most); the messages are read after the wait.
    var holdMessages: Bool {
        get { messagesGate.withLock { _holdMessages } }
        set {
            messagesGate.lock()
            _holdMessages = newValue
            messagesGate.broadcast()
            messagesGate.unlock()
        }
    }
    private let messagesGate = NSCondition()
    private var _holdMessages = false
    private var _messagesHeld = 0
    /// Reads of the messages that reached the hold.
    var messagesHeld: Int { messagesGate.withLock { _messagesHeld } }
    func messagesWith(contact: String) throws -> [Message] {
        lock.withLock { _messagesCalls += 1 }
        messagesGate.lock()
        if _holdMessages {
            _messagesHeld += 1
            let limit = Date().addingTimeInterval(5)
            while _holdMessages, messagesGate.wait(until: limit) {}
        }
        messagesGate.unlock()
        return (messageList[contact] ?? []).map { m in
            var m = m
            if let state = reactionStates[m.id] { m.myReactionState = state }
            return m
        }
    }
    /// Thrown by `messageRoute` only, when set.
    var routeError: Error?
    func messageRoute(messageId: Int64) throws -> [RouteStepInfo] {
        if let routeError { throw routeError }
        return routes[messageId] ?? []
    }
    func sendText(contact: String, text: String, replyTo: Int64?, ttlSecs: UInt32?) throws {
        if let sendError { throw sendError }
        Thread.sleep(forTimeInterval: syncDelay)
        lock.withLock {
            _sent.append((contact, text, replyTo))
            _sentTtls.append(ttlSecs)
            if sentRowsAppear {
                nextSentId += 1
                messageList[contact, default: []].append(Message(
                    id: nextSentId, outgoing: true, body: text, at: UInt64(Date().timeIntervalSince1970),
                    delivery: .state(.pending)))
            }
        }
    }
    private var _sentTtls: [UInt32?] = []
    /// The delay of each `sendText`, in the order of `sent`.
    var sentTtls: [UInt32?] { lock.withLock { _sentTtls } }
    func setReactions(message: Int64, emojis: [String]) throws {
        if let sendError { throw sendError }
        lock.withLock { _reactions[message] = emojis }
    }
    /// How long `addContactBytes` takes, and how many times it ran.
    var addDelay: TimeInterval = 0
    private var _addCalls = 0
    var addCalls: Int { lock.withLock { _addCalls } }
    /// What `addContactBytes` throws, if anything.
    var addError: BarkingError?
    func addContactBytes(card: Data, alias: String?) throws -> String {
        Thread.sleep(forTimeInterval: addDelay)
        lock.withLock { _addCalls += 1 }
        if let addError { throw addError }
        return "fp-new"
    }
    func addContact(card: String, alias: String?) throws -> String {
        Thread.sleep(forTimeInterval: addDelay)
        return "fp-new"
    }
    func contactCardBytes() throws -> Data { Data([1, 2, 3]) }
    func contactCard(displayName: String) throws -> String { "barking1:abc" }
    func setAlias(contact: String, alias: String) throws {}
    private var _avatars: [String: ContactAvatar] = [:]
    var avatars: [String: ContactAvatar] { lock.withLock { _avatars } }
    var avatarError: Error?
    func setContactAvatar(contact: String, avatar: ContactAvatar?) throws {
        if let avatarError { throw avatarError }
        lock.withLock { _avatars[contact] = avatar }
    }
    func contactAvatars() throws -> [ContactAvatarEntry] {
        lock.withLock { _avatars.map { ContactAvatarEntry(fingerprint: $0.key, avatar: $0.value) } }
    }
    private var _removedContacts: [String] = []
    var removedContacts: [String] { lock.withLock { _removedContacts } }
    func removeContact(contact: String) throws { lock.withLock { _removedContacts.append(contact) } }
    /// Stored drafts by contact.
    private var _drafts: [String: String] = [:]
    var drafts: [String: String] { get { lock.withLock { _drafts } } set { lock.withLock { _drafts = newValue } } }
    /// Thrown by `setDraft` when set.
    var setDraftError: Error?
    /// Slows `draft` down, to type while it loads.
    var draftDelay: TimeInterval = 0
    private var _setDraftCalls = 0
    /// How many times `setDraft` ran, failed ones included.
    var setDraftCalls: Int { lock.withLock { _setDraftCalls } }
    func setDraft(contact: String, text: String) throws {
        if networkDelay > 0 { coreGate.lock(); coreGate.unlock() }
        lock.withLock { _setDraftCalls += 1 }
        if let setDraftError { throw setDraftError }
        lock.withLock { _drafts[contact] = text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : text }
    }
    func draft(contact: String) throws -> String? {
        Thread.sleep(forTimeInterval: draftDelay)
        return lock.withLock { _drafts[contact] }
    }
    /// Slows markVerified / unmarkVerified down.
    var verifyDelay: TimeInterval = 0
    private var _verifyCalls = 0
    /// How many times markVerified / unmarkVerified ran, failed ones included.
    var verifyCalls: Int { lock.withLock { _verifyCalls } }
    /// Writes: they wait for the core's lock while a sync holds it
    /// (`networkDelay`), as in barking-ffi.
    func markVerified(contact: String) throws {
        if networkDelay > 0 { coreGate.lock(); coreGate.unlock() }
        Thread.sleep(forTimeInterval: verifyDelay)
        lock.withLock { _verifyCalls += 1 }
        if let verifyError { throw verifyError }
        verified.insert(contact)
    }
    func unmarkVerified(contact: String) throws {
        if networkDelay > 0 { coreGate.lock(); coreGate.unlock() }
        Thread.sleep(forTimeInterval: verifyDelay)
        lock.withLock { _verifyCalls += 1 }
        if let verifyError { throw verifyError }
        verified.remove(contact)
    }
    /// Blocked contacts move from `contactList` to `blockedList`.
    var blockedList: [Contact] = []
    var blockError: Error?
    func blockContact(contact: String) throws {
        if let blockError { throw blockError }
        guard let i = contactList.firstIndex(where: { $0.fingerprint == contact }) else { throw BarkingError.NotFound }
        var c = contactList.remove(at: i)
        c.blocked = true
        blockedList.append(c)
    }
    /// Blocked fingerprints that are no contact (`blockedFingerprints`):
    /// a blocked requester. `unblockContact` removes one.
    var blockedFingerprintList: [String] = []
    func blockedFingerprints() throws -> [String] { blockedFingerprintList }
    func unblockContact(contact: String) throws {
        if let blockError { throw blockError }
        blockedFingerprintList.removeAll { $0 == contact }
        guard let i = blockedList.firstIndex(where: { $0.fingerprint == contact }) else { return }
        var c = blockedList.remove(at: i)
        c.blocked = false
        contactList.append(c)
    }
    func blockedContacts() throws -> [Contact] { blockedList }
    func safetyNumber(contact: String) throws -> [String] { Array(repeating: "12345", count: 12) }
    func unreadCounts() throws -> [UnreadCount] { unread }
    /// When set, `chatSummaries()` throws it.
    var summariesError: Error?
    func chatSummaries() throws -> [ChatSummary] {
        lock.withLock { _summaryCalls += 1 }
        if let summariesError { throw summariesError }
        return contactList.map { c in
            ChatSummary(contact: c, last: messageList[c.fingerprint]?.last,
                        unread: unread.first { $0.contact == c.fingerprint }?.count ?? 0,
                        route: messageList[c.fingerprint]?.last?.route,
                        attachments: attachmentPreviews[c.fingerprint])
        }
    }
    /// What the attachments of each contact's last message are (`ChatSummary.attachments`).
    var attachmentPreviews: [String: AttachmentPreview] = [:]
    func markRead(contact: String, upTo: Int64) throws { reads.append((contact, upTo)) }
    func keyChanges(since: UInt64) throws -> [KeyChange] { keyChangeList }
    func transparencyLog(limit: UInt32, before: Int64?, securityOnly: Bool) throws -> [LogEntry] {
        let all = securityOnly ? logEntries.filter(\.security) : logEntries
        return Array(all.filter { before == nil || $0.id < before! }.prefix(Int(limit)))
    }
    func contactDevices(contact: String) throws -> [MyDeviceInfo] { contactDeviceList[contact] ?? [] }
    /// What `restoreContacts` answers, in order (the last one repeats); an
    /// error to throw is `restoreError`. Each call's deadline is recorded.
    var restoreAnswers: [RestoreSummary] = [.noBackup]
    var restoreError: Error?
    private var _restoreDeadlines: [UInt64] = []
    var restoreDeadlines: [UInt64] { lock.withLock { _restoreDeadlines } }
    private var _abandonCalls = 0
    /// How many times `abandonRestore` ran.
    var abandonCalls: Int { lock.withLock { _abandonCalls } }
    func abandonRestore() throws {
        lock.withLock {
            _abandonCalls += 1
            backup.restorePending = false
        }
    }
    /// What `backupStatus` answers; `enableBackup` turns it on and applies
    /// `enableResult` when set, `eraseBackup` turns it off.
    var backup = BackupStatus(enabled: false, isAdmin: true, restorePending: false, lastWritten: nil,
                              nodes: [], sizeBucket: 0, lastError: nil)
    var enableResult: BackupStatus?
    /// Thrown by `enableBackup` / `eraseBackup` when set (erase still turns it off).
    var backupError: Error?
    /// How many of the last write's nodes `eraseBackup` reaches (R57): as
    /// the core, it keeps an erase that is not done in `backup.erase`.
    var eraseNodes: UInt32 = 5
    private var _enableDeadlines: [UInt64] = []
    private var _eraseDeadlines: [UInt64] = []
    /// Each `enableBackup` call's deadline.
    var enableDeadlines: [UInt64] { lock.withLock { _enableDeadlines } }
    /// Each `eraseBackup` call's deadline.
    var eraseDeadlines: [UInt64] { lock.withLock { _eraseDeadlines } }
    /// Thrown by `backupStatus` when set.
    var backupStatusError: Error?
    func backupStatus() throws -> BackupStatus {
        try lock.withLock {
            if let backupStatusError { throw backupStatusError }
            return backup
        }
    }
    func enableBackup(deadlineMs: UInt64) throws -> BackupStatus {
        try lock.withLock {
            _enableDeadlines.append(deadlineMs)
            if let backupError { throw backupError }
            backup = enableResult ?? backup
            backup.enabled = true
            backup.erase = nil
            return backup
        }
    }
    func eraseBackup(deadlineMs: UInt64) throws -> EraseSummary {
        try lock.withLock {
            _eraseDeadlines.append(deadlineMs)
            let expected = backup.erase?.expected ?? UInt32(max(backup.nodes.count, 1))
            let before = backup.erase?.reached ?? 0
            backup.enabled = false
            backup.lastWritten = nil
            backup.nodes = []
            backup.lastError = nil
            let reached = backupError == nil ? min(expected, before + eraseNodes) : before
            let summary = EraseSummary(reached: reached, expected: expected, done: reached == expected)
            backup.erase = summary.done ? nil : summary
            if let backupError { throw backupError }
            return summary
        }
    }
    func restoreContacts(deadlineMs: UInt64) throws -> RestoreSummary {
        let i = lock.withLock { () -> Int in _restoreDeadlines.append(deadlineMs); return _restoreDeadlines.count - 1 }
        if let restoreError { throw restoreError }
        let answer = restoreAnswers[min(i, restoreAnswers.count - 1)]
        // Found or no backup ends the restore, as in the core.
        // Found turns the backup on again (barking-ffi `RestoreSummary::Found`).
        if case .unreachable = answer {} else {
            lock.withLock {
                backup.restorePending = false
                if case .found = answer { backup.enabled = true }
            }
        }
        return answer
    }
    /// Returned by `rescueEntry`.
    var rescueResult = RescueResult.notTested
    /// Thrown by `rescueEntry` when set.
    var rescueError: Error?
    var rescueDelay: TimeInterval = 0
    /// Runs at the end of a rescue: what the relays found change.
    var onRescue: (() -> Void)?
    private var _rescues: [(manual: Bool, deadlineMs: UInt64)] = []
    /// Each `rescueEntry` call, in order.
    var rescues: [(manual: Bool, deadlineMs: UInt64)] { lock.withLock { _rescues } }
    /// As the core: the database is free for the whole call.
    /// A rescue waits in the fake until `stopRescue` or `cancelRescue` (5 s
    /// at most).
    var holdRescue = false
    private let rescueGate = NSCondition()
    private var rescueStopped = false
    private var rescueCancels = 0
    func stopRescue() {
        rescueGate.lock()
        rescueStopped = true
        rescueGate.broadcast()
        rescueGate.unlock()
    }
    func cancelRescue() {
        rescueGate.lock()
        rescueCancels += 1
        rescueGate.broadcast()
        rescueGate.unlock()
    }

    func rescueEntry(manual: Bool, deadlineMs: UInt64) throws -> RescueResult {
        lock.withLock { _rescues.append((manual, deadlineMs)) }
        Thread.sleep(forTimeInterval: rescueDelay)
        if holdRescue {
            // As the core: a stop lasts, a rescue after it ends at once.
            rescueGate.lock()
            let limit = Date().addingTimeInterval(5)
            // A cancel ends the rescue going, not one that begins after it.
            let cancels = rescueCancels
            while !rescueStopped, rescueCancels == cancels, rescueGate.wait(until: limit) {}
            let stopped = rescueStopped || rescueCancels != cancels
            rescueGate.unlock()
            if stopped { return .notTested }
        }
        if let rescueError { throw rescueError }
        onRescue?()
        return rescueResult
    }
    var listWeb = true
    /// Thrown by `setRelayListWeb` when set.
    var listWebError: Error?
    var listUsage: [RelayListUsage] = []
    func relayListWeb() throws -> Bool { listWeb }
    func setRelayListWeb(on: Bool) throws {
        if let listWebError { throw listWebError }
        listWeb = on
    }
    func relayListUsage() throws -> [RelayListUsage] { listUsage }
    /// Thrown by `sync` when set.
    var syncError: Error?
    /// Runs during a sync: what it changes at the relays.
    var onSync: (() -> Void)?
    func sync(deadlineMs: UInt64) throws -> SyncSummary {
        // A sync deposits what was queued when it started.
        let queued = lock.withLock {
            _syncCalls += 1
            _syncEvents.append("sync")
            _order.append("sync")
            _events.append("sync")
            return _leaveReady && !_leaveExpired
        }
        defer { lock.withLock { _syncEvents.append("sync-done") } }
        Thread.sleep(forTimeInterval: syncDelay)
        if let syncError { throw syncError }
        onSync?()
        if networkDelay > 0 { coreGate.lock(); Thread.sleep(forTimeInterval: networkDelay); coreGate.unlock() }
        if queued, summary.networkUp, !depositFails { lock.withLock { _leaveDeposited = true } }
        return summary
    }
    private var _quickSyncDeadlines: [UInt64] = []
    /// Deadline of each quick sync, in call order.
    var quickSyncDeadlines: [UInt64] { lock.withLock { _quickSyncDeadlines } }
    /// Thrown by `quickSync` when set.
    var quickSyncError: Error?
    func quickSync(deadlineMs: UInt64) throws -> SyncSummary {
        lock.withLock { _quickSyncDeadlines.append(deadlineMs); _syncEvents.append("quick") }
        defer { lock.withLock { _syncEvents.append("quick-done") } }
        if let quickSyncError { throw quickSyncError }
        Thread.sleep(forTimeInterval: syncDelay)
        return summary
    }
    private var _syncEvents: [String] = []
    /// Starts and ends of syncs, in order ("sync", "sync-done", "quick", "quick-done").
    var syncEvents: [String] { lock.withLock { _syncEvents } }
    /// Returned by `nodes`.
    var nodeList: [NodeInfo] = []
    /// Thrown by `nodes` when set.
    var nodesError: Error?
    func nodes() throws -> [NodeInfo] {
        if let nodesError { throw nodesError }
        return nodeList
    }
    private var _addedNodes: [String] = []
    /// `id@addr` of each `addNode` call, in order.
    var addedNodes: [String] { lock.withLock { _addedNodes } }
    /// Thrown by `addNode` when set (nothing recorded).
    var addNodeError: Error?
    func addNode(id: String, addr: String) throws {
        if let addNodeError { throw addNodeError }
        lock.withLock { _addedNodes.append("\(id)@\(addr)") }
    }
    private var _nodeCalls: [String] = []
    /// `refresh:`, `check:`, `block:`, `unblock:` and `remove:` calls with their node id, in order.
    var nodeCalls: [String] { lock.withLock { _nodeCalls } }
    /// Returned by `nodeDetail` and `refreshNodeInfo`; they throw while it is `nil`.
    var nodeDetailResult: NodeDetail?
    var blockedNodeList: [BlockedNode] = []
    var usableIfBlocked: UInt32 = 4
    var dismissedCount: UInt32 = 1
    var resetDefaultsResult: UInt32 = 0
    var resetDefaultsError: Error?
    private var _defaultNodeCalls: [[String]] = []
    private var _resetCalls: [[String]] = []
    /// `id@addr` entries of each `addDefaultNodes` call.
    var defaultNodeCalls: [[String]] { lock.withLock { _defaultNodeCalls } }
    /// `id@addr` entries of each `resetDefaultNodes` call.
    var resetCalls: [[String]] { lock.withLock { _resetCalls } }
    private func nodeDetailOrThrow() throws -> NodeDetail {
        guard let nodeDetailResult else { throw NSError(domain: "FakeDevice", code: 1) }
        return nodeDetailResult
    }
    /// Returned by `refreshNodeInfo` instead of `nodeDetailResult` when set.
    var refreshedDetail: NodeDetail?
    /// Thrown by `refreshNodeInfo` and `checkAddedNode` when set (the node is unreachable).
    var refreshError: Error?
    var refreshDelay: TimeInterval = 0
    /// Thrown by `blockNode` and `removeNode` when set (nothing recorded).
    var nodeActionError: Error?
    /// Thrown by `nodeDetail` when set.
    var nodeDetailError: Error?
    /// Thrown by `usableNodesIfBlocked` when set.
    var usableError: Error?
    /// Thrown by `blockedNodes` when set.
    var blockedNodesError: Error?
    /// Thrown by `unblockNode` when set.
    var unblockError: Error?
    private var _blockLockedLeft = 0
    /// `blockNode` throws `Locked` this many times first (a sync running).
    var blockLockedTimes: Int {
        get { lock.withLock { _blockLockedLeft } }
        set { lock.withLock { _blockLockedLeft = newValue } }
    }
    private var _blockAttempts = 0
    /// Every `blockNode` call, the `Locked` ones included.
    var blockAttempts: Int { lock.withLock { _blockAttempts } }
    func nodeDetail(id: String) throws -> NodeDetail {
        if let nodeDetailError { throw nodeDetailError }
        return try nodeDetailOrThrow()
    }
    func refreshNodeInfo(id: String) throws -> NodeDetail {
        lock.withLock { _nodeCalls.append("refresh:\(id)") }
        Thread.sleep(forTimeInterval: refreshDelay)
        if let refreshError { throw refreshError }
        return try refreshedDetail ?? nodeDetailOrThrow()
    }
    func checkAddedNode(id: String) throws -> NodeDetail {
        lock.withLock { _nodeCalls.append("check:\(id)") }
        Thread.sleep(forTimeInterval: refreshDelay)
        if let refreshError { throw refreshError }
        return try refreshedDetail ?? nodeDetailOrThrow()
    }
    func removeNode(id: String) throws {
        if let nodeActionError { throw nodeActionError }
        lock.withLock { _nodeCalls.append("remove:\(id)") }
    }
    func blockNode(id: String) throws {
        let locked = lock.withLock { () -> Bool in
            _blockAttempts += 1
            guard _blockLockedLeft > 0 else { return false }
            _blockLockedLeft -= 1
            return true
        }
        if locked { throw BarkingError.Locked }
        if let nodeActionError { throw nodeActionError }
        lock.withLock { _nodeCalls.append("block:\(id)") }
    }
    func unblockNode(id: String) throws {
        if let unblockError { throw unblockError }
        lock.withLock { _nodeCalls.append("unblock:\(id)") }
    }
    func blockedNodes() throws -> [BlockedNode] {
        if let blockedNodesError { throw blockedNodesError }
        return blockedNodeList
    }
    func addDefaultNodes(entries: [DefaultNode]) throws {
        lock.withLock { _defaultNodeCalls.append(entries.map { "\($0.id)@\($0.addr)" }) }
    }
    func resetDefaultNodes(entries: [DefaultNode]) throws -> UInt32 {
        lock.withLock { _resetCalls.append(entries.map { "\($0.id)@\($0.addr)" }) }
        if let resetDefaultsError { throw resetDefaultsError }
        return resetDefaultsResult
    }
    func dismissedDefaultsCount() throws -> UInt32 { dismissedCount }
    func usableNodesIfBlocked(id: String) throws -> UInt32 {
        if let usableError { throw usableError }
        return usableIfBlocked
    }
    private var _pushSettings: [PushSettings?] = []
    /// Every `setPush` call, in order (`nil`: push off).
    var pushSettings: [PushSettings?] { lock.withLock { _pushSettings } }
    private var _order: [String] = []
    /// `setPush`, `maintainPrekeys` and `sync` calls interleaved, in call order.
    var order: [String] { lock.withLock { _order } }
    func maintainPrekeys() throws { lock.withLock { _order.append("maintainPrekeys") } }
    /// What each `computeStamp` call returns, in order; ready once spent.
    var stampSlices: [StampProgress] = []
    private var _stampCalls = 0
    var stampCalls: Int { lock.withLock { _stampCalls } }
    func computeStamp(budgetMs: UInt32) throws -> StampProgress {
        lock.withLock {
            _stampCalls += 1
            _order.append("computeStamp")
            return stampSlices.isEmpty ? StampProgress(ready: true, found: false, evaluated: 0, expected: 0) : stampSlices.removeFirst()
        }
    }
    func setPush(settings: PushSettings?) throws {
        lock.withLock { _pushSettings.append(settings); _order.append("setPush") }
    }
    func pendingCount() throws -> UInt32 { pendingCountValue }
    /// Thrown by `myDevices` when set.
    var devicesError: Error?
    func myDevices() throws -> [MyDeviceInfo] {
        if let devicesError { throw devicesError }
        return devicesList
    }
    func linkOffer() throws -> Data { Data([0xAA]) }
    func linkDevice(request: Data, withHistory: Bool) throws -> Data {
        lock.withLock { _linkCalls += 1 }
        Thread.sleep(forTimeInterval: syncDelay)
        return Data([0xBB])
    }
    func isPendingLink() throws -> Bool { pending }
    func transferAdmin(deviceId: String) throws { lock.withLock { _transferredTo.append(deviceId) } }
    func adminTransferPending() throws -> String? {
        if let readError { throw readError }
        return lock.withLock { transferExpired ? nil : _transferredTo.last }
    }
    func removed() throws -> RemovedInfo? {
        if let removedError { throw removedError }
        return removedInfo
    }
    private var _removedIds: [String] = []
    var removedIds: [String] { lock.withLock { _removedIds } }
    /// Thrown by `removeDevice` when set.
    var removeError: Error?
    func removeDevice(deviceId: String) throws {
        if let removeError { throw removeError }
        lock.withLock { _removedIds.append(deviceId) }
    }
    private var _leaveCalls = 0
    var leaveCalls: Int { lock.withLock { _leaveCalls } }
    /// Thrown by `leave` when set.
    var leaveError: Error?
    func leave() throws {
        if let leaveError { throw leaveError }
        lock.withLock {
            _leaveCalls += 1
            _leaveReady = true
            _leaveExpired = false
            _leaveDeposited = false
        }
    }
    private var _leavingTo: [String] = []
    var leavingTo: [String] { lock.withLock { _leavingTo } }
    /// Runs first in `transferAndLeave`, which throws what it throws.
    var beforeHandover: (() throws -> Void)?
    func transferAndLeave(deviceId: String) throws {
        try beforeHandover?()
        lock.withLock {
            _leavingTo.append(deviceId)
            _transferredTo.append(deviceId)
        }
    }
    private var _leaveReady = false
    var leaveReadyValue: Bool {
        get { lock.withLock { _leaveReady } }
        set { lock.withLock { _leaveReady = newValue } }
    }
    func leaveReady() throws -> Bool {
        if let readError { throw readError }
        return leaveReadyValue
    }
    private var _leaveDeposited = false
    /// Nodes refuse the deposits (the network is up).
    var depositFails = false
    private var _leaveExpired = false
    /// The queued request expired before any node took it.
    var leaveExpired: Bool {
        get { lock.withLock { _leaveExpired } }
        set { lock.withLock { _leaveExpired = newValue } }
    }
    func leaveState() throws -> LeaveState {
        lock.withLock {
            if !_leaveReady { return .notQueued }
            if _leaveDeposited { return .left }
            return _leaveExpired ? .expired : .waiting
        }
    }
    /// Thrown by `leaveReady` and `adminTransferPending` (lock held elsewhere).
    var readError: Error?
    /// The root key transfer expired without its ack.
    var transferExpired = false
    func finishLink(package: Data) throws {}

    // MARK: Delivery

    /// Answers of `deliveriesOf`, by message id (an unknown id comes back removed).
    var deliveryUpdates: [Int64: DeliveryUpdate] = [:]
    var messageDeliveries: [Int64: MessageDelivery] = [:]
    var deliveryCountsByContact: [String: DeliveryCounts] = [:]
    var deliveryRows: [String: [DeliveryState: [DeliveryRowInfo]]] = [:]
    var pendingInfo = PendingPackets(messages: [], sync: [], packets: 0)
    /// What the next deletion rates (`deleteMessage`, `deleteMessages`, `cancelAllPending`).
    var deleteResult = FakeDevice.nothingDeleted
    /// Thrown by the delivery reads and writes when set.
    var deliveryError: Error?
    private var _deleted: [[Int64]] = []
    private var _retried: [Int64] = []
    private var _retriedAll: [String] = []
    private var _cancelAllCalls = 0
    /// Ids given to each deletion call, in order.
    var deleted: [[Int64]] { lock.withLock { _deleted } }
    var retried: [Int64] { lock.withLock { _retried } }
    var retriedAll: [String] { lock.withLock { _retriedAll } }
    var cancelAllCalls: Int { lock.withLock { _cancelAllCalls } }
    var retryAllCount: UInt32 = 0
    /// Thrown by `retryAll` only, when set (before `deliveryError`).
    var retryAllError: Error?
    /// Thrown by `deliveryPage` only, when set.
    var pageError: Error?
    /// Seconds `deliveryPage` takes (a page in flight while something changes).
    var pageDelay: TimeInterval = 0
    private var _deliveryPageCalls = 0
    /// Calls of `deliveryPage`.
    var deliveryPageCalls: Int { lock.withLock { _deliveryPageCalls } }

    static let nothingDeleted = DeleteOutcome(deleted: 0, cancelled: 0, partlyCancelled: 0, alreadyLeft: 0,
                                              stillReceiving: [], ownCopiesKept: false, devicesLeft: 0, devicesTotal: 0, changes: [])

    func deliveriesOf(ids: [Int64]) throws -> [DeliveryUpdate] {
        if let deliveryError { throw deliveryError }
        return ids.map { id in
            var u = deliveryUpdates[id] ?? DeliveryUpdate(messageId: id, delivery: nil, removed: true)
            if !u.removed, let state = reactionStates[id] { u.myReactionState = state }
            return u
        }
    }
    /// Send state of my reactions by message row (`Message.myReactionState`,
    /// `DeliveryUpdate.myReactionState`); wins over the canned messages.
    var reactionStates: [Int64: DeliveryState] = [:]
    /// Answers of `reactionDelivery`, by message row.
    var reactionDeliveries: [Int64: ReactionDelivery] = [:]
    /// Thrown by `retryReactions` when set.
    var retryReactionsError: Error?
    private var _retryReactionsCalls: [Int64] = []
    /// Message rows given to `retryReactions`, in order.
    var retryReactionsCalls: [Int64] { lock.withLock { _retryReactionsCalls } }
    /// Thrown by `reactionDelivery` only, when set.
    var reactionDeliveryError: Error?
    func reactionDelivery(message: Int64) throws -> ReactionDelivery? {
        if let reactionDeliveryError { throw reactionDeliveryError }
        if let deliveryError { throw deliveryError }
        return reactionDeliveries[message]
    }
    func retryReactions(message: Int64) throws {
        if let retryReactionsError { throw retryReactionsError }
        lock.withLock { _retryReactionsCalls.append(message) }
    }
    func messageDelivery(messageId: Int64) throws -> MessageDelivery? {
        if let deliveryError { throw deliveryError }
        return messageDeliveries[messageId]
    }
    func deliveryCounts(contact: String) throws -> DeliveryCounts {
        if let deliveryError { throw deliveryError }
        return deliveryCountsByContact[contact] ?? DeliveryCounts(pending: 0, onNetwork: 0, received: 0, notDelivered: 0)
    }
    func deliveryPage(contact: String, state: DeliveryState, limit: UInt32, offset: UInt32) throws -> [DeliveryRowInfo] {
        if let deliveryError { throw deliveryError }
        if let pageError { throw pageError }
        lock.withLock { _deliveryPageCalls += 1 }
        if pageDelay > 0 { Thread.sleep(forTimeInterval: pageDelay) }
        let all = deliveryRows[contact]?[state] ?? []
        return Array(all.dropFirst(Int(offset)).prefix(Int(limit)))
    }
    func deleteMessage(messageId: Int64) throws -> DeleteOutcome {
        if let deliveryError { throw deliveryError }
        lock.withLock { _deleted.append([messageId]) }
        return deleteResult
    }
    func deleteMessages(ids: [Int64]) throws -> DeleteOutcome {
        if let deliveryError { throw deliveryError }
        lock.withLock { _deleted.append(ids) }
        return deleteResult
    }
    func cancelAllPending() throws -> DeleteOutcome {
        if let deliveryError { throw deliveryError }
        lock.withLock { _cancelAllCalls += 1 }
        return deleteResult
    }
    /// Thrown by `retryMessage` only, when set (before `deliveryError`).
    var retryError: Error?
    func retryMessage(messageId: Int64) throws {
        if let retryError { throw retryError }
        if let deliveryError { throw deliveryError }
        Thread.sleep(forTimeInterval: syncDelay)
        lock.withLock { _retried.append(messageId) }
    }
    func retryAll(contact: String) throws -> UInt32 {
        if let retryAllError { throw retryAllError }
        if let deliveryError { throw deliveryError }
        lock.withLock { _retriedAll.append(contact) }
        return retryAllCount
    }
    /// What `notificationPrefs`, `setInstant` and `setPreview` keep.
    var prefs = NotificationPrefs(instant: true, preview: .nameAndText, lastWake: nil)
    var wakeStatusValue = WakeStatus(configSet: false, nodes: [])
    private var _wakeNotes: [UInt64] = []
    /// Every `noteWake` time, in call order.
    var wakeNotes: [UInt64] { lock.withLock { _wakeNotes } }
    /// Thrown by `notificationPrefs` when set.
    var prefsError: Error?
    func notificationPrefs() throws -> NotificationPrefs {
        if let prefsError { throw prefsError }
        return lock.withLock { prefs }
    }
    /// Thrown by `setInstant` / `setPreview` when set (nothing is stored then).
    var setInstantError: Error?
    var setPreviewError: Error?
    func setInstant(on: Bool) throws {
        if let setInstantError { throw setInstantError }
        lock.withLock { prefs.instant = on }
    }
    func setPreview(preview: PushPreview) throws {
        if let setPreviewError { throw setPreviewError }
        lock.withLock { prefs.preview = preview }
    }
    func noteWake(atSecs: UInt64) throws {
        lock.withLock { _wakeNotes.append(atSecs); prefs.lastWake = atSecs }
    }
    /// Thrown by `wakeStatus` when set.
    var wakeStatusError: Error?
    func wakeStatus() throws -> WakeStatus {
        if let wakeStatusError { throw wakeStatusError }
        return wakeStatusValue
    }
    func pendingPackets() throws -> PendingPackets {
        if let deliveryError { throw deliveryError }
        return pendingInfo
    }

    // MARK: Ephemeral messages

    private var _seen: [[Int64]] = []
    /// The ids of each `markSeen` call, in order.
    var seen: [[Int64]] { lock.withLock { _seen } }
    func markSeen(ids: [Int64]) throws {
        lock.withLock { _seen.append(ids) }
    }
    /// What `nextExpiry` returns.
    var nextExpiryValue: UInt64?
    func nextExpiry() throws -> UInt64? { lock.withLock { nextExpiryValue } }
    /// What the next `expireEphemeral` returns (then empty).
    var expiring: [Int64] = []
    private var _expireCalls = 0
    var expireCalls: Int { lock.withLock { _expireCalls } }
    func expireEphemeral() throws -> [Int64] {
        lock.withLock {
            _expireCalls += 1
            defer { expiring = [] }
            return expiring
        }
    }

    // MARK: Contact requests

    /// What `requests` returns; `acceptRequest` removes the accepted one.
    var requestList: [ContactRequestInfo] {
        get { lock.withLock { _requestList } }
        set { lock.withLock { _requestList = newValue } }
    }
    private var _requestList: [ContactRequestInfo] = []
    /// What `inviteStatus` returns per contact (missing: `.none`).
    var inviteStatusByContact: [String: InviteStatus] = [:]
    /// Thrown by `invite` when set (nothing is recorded then).
    var inviteError: BarkingError?
    /// Thrown by `inviteStatus` when set.
    var inviteStatusError: BarkingError?
    /// Thrown by `acceptRequest` when set (nothing is recorded then).
    var acceptError: BarkingError?
    /// Thrown by `refuseRequest`, `blockRequest` and `requests` when set
    /// (nothing is recorded then).
    var refuseError: BarkingError?
    var blockRequestError: BarkingError?
    var requestsError: BarkingError?
    /// What `deviceChanges` returns (filtered by `since`).
    var deviceChangeList: [DeviceChange] = []
    private var _invited: [String] = []
    private var _accepted: [(fingerprint: String, alias: String?)] = []
    private var _refused: [String] = []
    private var _blockedRequests: [String] = []
    private var _hidden: [(String, Bool)] = []
    private var _seenMarks = 0
    private var _inviteNotifications: [Bool] = []
    /// Contacts `invite` ran for, in order.
    var invited: [String] { lock.withLock { _invited } }
    /// Each `acceptRequest`, in order.
    var accepted: [(fingerprint: String, alias: String?)] { lock.withLock { _accepted } }
    var refused: [String] { lock.withLock { _refused } }
    /// Requesters `blockRequest` ran for (`blockedList` is for contacts).
    var blockedRequests: [String] { lock.withLock { _blockedRequests } }
    /// Each `setRequestHidden` (fingerprint, hidden), in order.
    var hidden: [(String, Bool)] { lock.withLock { _hidden } }
    /// How many times `markRequestsSeen` ran (`seen` is for `markSeen`).
    var seenMarks: Int { lock.withLock { _seenMarks } }
    /// Each `setInviteNotifications`, in order (it also sets `prefs.invites`).
    var inviteNotifications: [Bool] { lock.withLock { _inviteNotifications } }

    func requests() throws -> [ContactRequestInfo] {
        if let requestsError { throw requestsError }
        return requestList
    }
    func requestSafetyNumber(fingerprint: String) throws -> [String] { Array(repeating: "54321", count: 12) }
    func acceptRequest(fingerprint: String, alias: String?) throws -> String {
        if let acceptError { throw acceptError }
        return try lock.withLock {
            guard let i = _requestList.firstIndex(where: { $0.fingerprint == fingerprint }) else {
                throw BarkingError.NotFound
            }
            _requestList.remove(at: i)
            _accepted.append((fingerprint, alias))
            return fingerprint
        }
    }
    func refuseRequest(fingerprint: String) throws {
        if let refuseError { throw refuseError }
        lock.withLock {
            _requestList.removeAll { $0.fingerprint == fingerprint }
            _refused.append(fingerprint)
        }
    }
    func blockRequest(fingerprint: String) throws {
        if let blockRequestError { throw blockRequestError }
        lock.withLock {
            _requestList.removeAll { $0.fingerprint == fingerprint }
            _blockedRequests.append(fingerprint)
        }
    }
    func setRequestHidden(fingerprint: String, hidden: Bool) throws {
        lock.withLock {
            if let i = _requestList.firstIndex(where: { $0.fingerprint == fingerprint }) {
                _requestList[i].hidden = hidden
            }
            _hidden.append((fingerprint, hidden))
        }
    }
    func markRequestsSeen() throws {
        lock.withLock {
            for i in _requestList.indices { _requestList[i].unseen = false }
            _seenMarks += 1
        }
    }
    /// The counts `takeRequestOverflow` returns, then zeroes.
    var overflow: RequestOverflow {
        get { lock.withLock { _overflow } }
        set { lock.withLock { _overflow = newValue } }
    }
    private var _overflow = RequestOverflow(evicted: 0, ignored: 0)
    /// How many times `takeRequestOverflow` ran.
    var overflowTakes: Int { lock.withLock { _overflowTakes } }
    private var _overflowTakes = 0
    func takeRequestOverflow() throws -> RequestOverflow {
        lock.withLock {
            let taken = _overflow
            _overflow = RequestOverflow(evicted: 0, ignored: 0)
            _overflowTakes += 1
            return taken
        }
    }
    /// Each `markRequestOpened`, in order.
    var openedRequests: [String] { lock.withLock { _openedRequests } }
    private var _openedRequests: [String] = []
    func markRequestOpened(fingerprint: String) throws {
        lock.withLock { _openedRequests.append(fingerprint) }
    }

    // MARK: Reports

    /// What `reportableMessages` returns, per contact.
    var reportable: [String: [ReportableMessage]] {
        get { lock.withLock { _reportable } }
        set { lock.withLock { _reportable = newValue } }
    }
    private var _reportable: [String: [ReportableMessage]] = [:]
    /// Each report built: `(contact or requester, message ids, category,
    /// from a request)`, in order.
    var builtReports: [(String, [Int64], ReportCategory, Bool)] { lock.withLock { _builtReports } }
    private var _builtReports: [(String, [Int64], ReportCategory, Bool)] = []
    func reportableMessages(contact: String) throws -> [ReportableMessage] {
        lock.withLock { _reportable[contact] ?? [] }
    }
    func buildReport(contact: String, messageIds: [Int64], category: ReportCategory,
                     moderationPublic: Data) throws -> ReportFile {
        lock.withLock { _builtReports.append((contact, messageIds, category, false)) }
        return ReportFile(name: "signalement.barkingreport", bytes: Data([1, 2, 3]))
    }
    func buildRequestReport(fingerprint: String, category: ReportCategory,
                            moderationPublic: Data) throws -> ReportFile {
        lock.withLock { _builtReports.append((fingerprint, [], category, true)) }
        return ReportFile(name: "signalement.barkingreport", bytes: Data([1, 2, 3]))
    }
    // MARK: Moderation

    /// What `moderationStatus` returns.
    var moderation: ModerationStatus {
        get { lock.withLock { _moderation } }
        set { lock.withLock { _moderation = newValue } }
    }
    private var _moderation = ModerationStatus(issuedAt: nil, expiresAt: nil, exclusions: 0,
                                               stale: false, identityExcluded: false, identityExcludedSince: nil)
    /// What `contactExcludedSince` answers, per contact (absent: not excluded).
    var excludedContacts: [String: String] {
        get { lock.withLock { _excludedContacts } }
        set { lock.withLock { _excludedContacts = newValue } }
    }
    private var _excludedContacts: [String: String] = [:]
    /// How many times `renewCard` ran.
    var renewals: Int { lock.withLock { _renewals } }
    private var _renewals = 0
    func moderationStatus() throws -> ModerationStatus { moderation }
    func contactExcludedSince(contact: String) throws -> String? { excludedContacts[contact] }
    func appeal() throws -> String { "barking-appeal1:FAKE" }
    /// Thrown by `renewCard` when set.
    var renewError: BarkingError?
    func renewCard() throws {
        if let renewError { throw renewError }
        lock.withLock { _renewals += 1 }
    }

    /// Run after a successful `invite`: a test records the invitation the
    /// way the core would (its contact's line, its status).
    var onInvite: ((String) -> Void)?
    func invite(contact: String) throws {
        if let inviteError { throw inviteError }
        lock.withLock { _invited.append(contact) }
        onInvite?(contact)
    }
    func inviteStatus(contact: String) throws -> InviteStatus {
        if let inviteStatusError { throw inviteStatusError }
        return inviteStatusByContact[contact] ?? .none
    }
    /// Thrown by `setInviteNotifications` when set (nothing is recorded then).
    var setInviteNotificationsError: Error?
    func setInviteNotifications(on: Bool) throws {
        if let setInviteNotificationsError { throw setInviteNotificationsError }
        lock.withLock { _inviteNotifications.append(on); prefs.invites = on }
    }
    func deviceChanges(since: UInt64) throws -> [DeviceChange] { deviceChangeList.filter { $0.at >= since } }

    // MARK: Root protection

    /// Where the root stands, as the core's `root_state`; `protectRoot`,
    /// `unlockRoot`, `resealRoot` and `lockRoot` move it as the core does.
    var root: RootState = .unprotected
    /// The protection key the seed is sealed to; nil: not protected.
    var rootKey: Data?
    /// The phrase `resealRoot` accepts.
    var rootPhrase = "right phrase"
    /// Thrown by `rootState` when set (a database that could not be read).
    var rootStateError: Error?
    /// Thrown by `protectRoot` when set.
    var protectRootError: Error?
    /// Thrown by `unlockRoot` when set, before the key is checked.
    var unlockRootError: Error?
    private var _rootCalls: [String] = []
    /// `protect`, `unlock`, `lock`, `reseal`, in order.
    var rootCalls: [String] { lock.withLock { _rootCalls } }
    func protectRoot(key: Data) throws -> RootState {
        try lock.withLock {
            _rootCalls.append("protect")
            if let protectRootError { throw protectRootError }
            rootKey = key
            if root == .unprotected { root = .unlocked }
            return root
        }
    }
    func unlockRoot(key: Data) throws {
        try lock.withLock {
            _rootCalls.append("unlock")
            if let unlockRootError { throw unlockRootError }
            guard key == rootKey else { throw BarkingError.Internal(detail: "cryptographic error") }
            if root == .locked { root = .unlocked }
        }
    }
    func lockRoot() {
        lock.withLock {
            _rootCalls.append("lock")
            if root == .unlocked { root = .locked }
        }
    }
    func rootState() throws -> RootState {
        if let rootStateError { throw rootStateError }
        return lock.withLock { root }
    }
    func rootProtected() throws -> Bool { lock.withLock { rootKey != nil } }
    func resealRoot(phrase: String, key: Data) throws -> RootState {
        try lock.withLock {
            _rootCalls.append("reseal")
            guard phrase == rootPhrase else { throw BarkingError.InvalidInput(detail: "phrase") }
            rootKey = key
            root = .unlocked
            return root
        }
    }

    // MARK: GIFs

    var gifProviderInfo = MediaProviderInfo(id: 1, name: "Klipy", warningVersion: 1,
                                          privacyUrl: "https://klipy.com/support/privacy-policy", kinds: [.gif, .sticker, .clip, .meme])
    /// What `gifSettings` returns; enabling and disabling change it, as the core does.
    var gifSettingsInfo = MediaSettingsInfo(enabled: false, autoLoad: false, enabledFromOtherDevice: nil, enabledAt: nil,
                                          consentOutdated: false, enabledFromUnlistedDevice: false, clipSound: false)
    /// Thrown by every GIF write when set (nothing changes then).
    var gifError: Error?
    private var _klipyKeys: [String?] = []
    private var _gifEnabled: [(provider: UInt8, warningVersion: UInt16)] = []
    private var _gifDisabled: [UInt8] = []
    private var _gifAutoLoad: [Bool] = []
    private var _mediaClipSound: [Bool] = []
    private var _gifSent: [(contact: String, gif: MediaInfo, replyTo: Int64?, ttlSecs: UInt32?)] = []
    private var _gifSearches: [String] = []
    private var _gifTrendingCalls = 0
    var klipyKeys: [String?] { lock.withLock { _klipyKeys } }
    var gifEnabled: [(provider: UInt8, warningVersion: UInt16)] { lock.withLock { _gifEnabled } }
    var gifDisabled: [UInt8] { lock.withLock { _gifDisabled } }
    var gifAutoLoad: [Bool] { lock.withLock { _gifAutoLoad } }
    /// The values `setMediaClipSound` was called with, in order.
    var mediaClipSound: [Bool] { lock.withLock { _mediaClipSound } }
    var gifSent: [(contact: String, gif: MediaInfo, replyTo: Int64?, ttlSecs: UInt32?)] { lock.withLock { _gifSent } }
    /// The queries `gifSearch` was called with, in order.
    var gifSearches: [String] { lock.withLock { _gifSearches } }
    var gifTrendingCalls: Int { lock.withLock { _gifTrendingCalls } }
    /// Thrown by `gifSearch` and `gifTrending` when set (the call is still recorded).
    var gifSearchError: Error?
    var gifPage = MediaPageInfo(slots: [], next: nil)
    var gifUsageDays: [MediaUsageDayInfo] = []

    private var _networkCalls: [NetworkKind] = []
    /// Each `setNetwork`, in order.
    var networkCalls: [NetworkKind] { lock.withLock { _networkCalls } }
    private var _events: [String] = []
    /// `setNetwork`, `sync`, `transfers` and `stop` calls, in order.
    var events: [String] { lock.withLock { _events } }
    private var _transferDeadlines: [UInt64] = []
    /// Deadline of each `runAttachmentTransfers`, in call order.
    var transferDeadlines: [UInt64] { lock.withLock { _transferDeadlines } }
    private static let noTransfer = TransferSummary(sealed: 0, uploaded: 0, downloaded: 0, erased: 0, failed: 0)
    /// What the next `runAttachmentTransfers` answers; the runs after it
    /// find nothing to do.
    var transferSummary = FakeDevice.noTransfer
    /// How long a transfer run lasts.
    var transferDelay: TimeInterval = 0
    func setNetwork(kind: NetworkKind) {
        lock.withLock { _networkCalls.append(kind); _events.append("network") }
    }
    func runAttachmentTransfers(deadlineMs: UInt64) throws -> TransferSummary {
        lock.withLock { _transferDeadlines.append(deadlineMs); _events.append("transfers") }
        Thread.sleep(forTimeInterval: transferDelay)
        if holdTransfers {
            // As the core's `begin`: a stop given before the run is lost.
            transferGate.lock()
            transferReleased = false
            lock.withLock { _transfersHeld += 1 }
            let limit = Date().addingTimeInterval(5)
            while !transferReleased, transferGate.wait(until: limit) {}
            transferGate.unlock()
        }
        return lock.withLock {
            defer { transferSummary = Self.noTransfer }
            return transferSummary
        }
    }

    // MARK: Attachments (spec partie C)

    /// A run waits in the fake until `releaseTransfers` or
    /// `stopAttachmentTransfers` (5 s at most).
    var holdTransfers = false
    private let transferGate = NSCondition()
    private var transferReleased = false
    private var _transfersHeld = 0
    /// Runs that reached the hold (they wait now, or did).
    var transfersHeld: Int { lock.withLock { _transfersHeld } }
    /// Lets a held run end.
    func releaseTransfers() {
        transferGate.lock()
        transferReleased = true
        transferGate.broadcast()
        transferGate.unlock()
    }
    private var _stopCalls = 0
    /// How many times `stopAttachmentTransfers` ran.
    var stopCalls: Int { lock.withLock { _stopCalls } }
    func stopAttachmentTransfers() {
        lock.withLock { _stopCalls += 1; _events.append("stop") }
        releaseTransfers()
    }

    struct AttachmentSend {
        let contacts: [String]
        let items: [AttachmentInput]
        let caption: String
        let replyTo: Int64?
        let ttlSecs: UInt32?
    }
    private var _attachmentSends: [AttachmentSend] = []
    var attachmentSends: [AttachmentSend] { lock.withLock { _attachmentSends } }
    /// Attachment calls other than sends, as `"download:7:0"`, in order.
    private var _attachmentCalls: [String] = []
    var attachmentCalls: [String] { lock.withLock { _attachmentCalls } }
    var attachmentList: [Int64: [AttachmentInfo]] = [:]
    var askOutcome = AskOutcome.sent
    /// A send waits in the fake while set (5 s at most), as the core's lock
    /// held by a sync makes it wait.
    var holdSends: Bool {
        get { sendsGate.withLock { _holdSends } }
        set {
            sendsGate.lock()
            _holdSends = newValue
            sendsGate.broadcast()
            sendsGate.unlock()
        }
    }
    private let sendsGate = NSCondition()
    private var _holdSends = false
    private var _sendsHeld = 0
    /// Sends that reached the hold.
    var sendsHeld: Int { sendsGate.withLock { _sendsHeld } }
    func sendAttachments(contacts: [String], items: [AttachmentInput], caption: String,
                         replyTo: Int64?, ttlSecs: UInt32?) throws -> [Int64] {
        sendsGate.lock()
        if _holdSends {
            _sendsHeld += 1
            let limit = Date().addingTimeInterval(5)
            while _holdSends, sendsGate.wait(until: limit) {}
        }
        sendsGate.unlock()
        if let sendError { throw sendError }
        return lock.withLock {
            _attachmentSends.append(AttachmentSend(contacts: contacts, items: items, caption: caption,
                                                   replyTo: replyTo, ttlSecs: ttlSecs))
            return contacts.map { _ in nextSentId += 1; return nextSentId }
        }
    }
    // The share queue (partie G): a plain record of the calls.
    private var _queuedBatches: [QueuedBatch] = []
    /// What `queuedBatches` returns.
    var queuedBatchList: [QueuedBatch] {
        get { lock.withLock { _queuedBatches } }
        set { lock.withLock { _queuedBatches = newValue } }
    }
    private var _completions: [(batch: Int64, items: [AttachmentInput?])] = []
    /// The `completeQueued` calls, in order.
    var completions: [(batch: Int64, items: [AttachmentInput?])] { lock.withLock { _completions } }
    private var _queueCalls: [(contacts: [String], items: [QueuedInput], caption: String)] = []
    /// The `queueAttachments` calls, in order.
    var queueCalls: [(contacts: [String], items: [QueuedInput], caption: String)] { lock.withLock { _queueCalls } }
    /// Thrown by `completeQueued` when set.
    var completeError: Error? {
        get { lock.withLock { _completeError } }
        set { lock.withLock { _completeError = newValue } }
    }
    private var _completeError: Error?
    /// What `shareTargets` returns.
    var shareTargetList: [ShareTarget] {
        get { lock.withLock { _shareTargets } }
        set { lock.withLock { _shareTargets = newValue } }
    }
    private var _shareTargets: [ShareTarget] = []
    func queueAttachments(contacts: [String], items: [QueuedInput], caption: String) throws -> [Int64] {
        if let sendError { throw sendError }
        return lock.withLock {
            _queueCalls.append((contacts, items, caption))
            return contacts.map { _ in nextSentId += 1; return nextSentId }
        }
    }
    func queuedBatches() throws -> [QueuedBatch] { lock.withLock { _queuedBatches } }
    func completeQueued(batch: Int64, items: [AttachmentInput?]) throws -> [Int64] {
        if let error = lock.withLock({ _completeError }) { throw error }
        return lock.withLock {
            _completions.append((batch, items))
            _queuedBatches.removeAll { $0.batch == batch }
            return items.contains { $0 != nil } ? [batch] : []
        }
    }
    func shareTargets() throws -> [ShareTarget] { lock.withLock { _shareTargets } }
    private var _attachmentReads: [Int64] = []
    /// The messages `attachments` was read for, in order.
    var attachmentReads: [Int64] { lock.withLock { _attachmentReads } }
    func attachments(messageId: Int64) throws -> [AttachmentInfo] {
        lock.withLock { _attachmentReads.append(messageId) }
        return attachmentList[messageId] ?? []
    }
    func downloadAttachment(messageId: Int64, index: UInt8) throws {
        lock.withLock { _attachmentCalls.append("download:\(messageId):\(index)") }
    }
    func cancelAttachment(messageId: Int64, index: UInt8) throws {
        lock.withLock { _attachmentCalls.append("cancel:\(messageId):\(index)") }
    }
    func retryAttachment(messageId: Int64) throws {
        lock.withLock { _attachmentCalls.append("retry:\(messageId)") }
    }
    func askAttachmentAgain(messageId: Int64, index: UInt8) throws -> AskOutcome {
        lock.withLock { _attachmentCalls.append("ask:\(messageId):\(index)") }
        return askOutcome
    }
    /// Voice calls, as `"played:7:0"` and `"next:b:7"`, in order.
    private var _voiceCalls: [String] = []
    var voiceCalls: [String] { lock.withLock { _voiceCalls } }
    /// What `nextUnplayedVoice` answers, by `after`; under the lock, as
    /// the core's runner reads it off the main actor (T8).
    private var _nextUnplayed: [Int64: Int64] = [:]
    var nextUnplayed: [Int64: Int64] {
        get { lock.withLock { _nextUnplayed } }
        set { lock.withLock { _nextUnplayed = newValue } }
    }
    func markVoicePlayed(messageId: Int64, index: UInt8) throws -> Bool {
        lock.withLock { _voiceCalls.append("played:\(messageId):\(index)") }
        return true
    }
    func nextUnplayedVoice(contact: String, after: Int64) throws -> Int64? {
        return lock.withLock {
            _voiceCalls.append("next:\(contact):\(after)")
            return _nextUnplayed[after]
        }
    }
    func configureMedia(klipyKey: String?) { lock.withLock { _klipyKeys.append(klipyKey) } }
    /// The provider of a kind, when it is not `gifProviderInfo`.
    var kindProviders: [MediaKindInfo: MediaProviderInfo] = [:]
    func mediaProviderFor(kind: MediaKindInfo) -> MediaProviderInfo { kindProviders[kind] ?? gifProviderInfo }
    /// Each provider of the kinds once, in the order of the kinds, as the core lists them.
    func mediaProviders() -> [MediaProviderInfo] {
        var out: [MediaProviderInfo] = []
        for kind in [MediaKindInfo.gif, .sticker, .clip, .meme] {
            let p = mediaProviderFor(kind: kind)
            if !out.contains(where: { $0.id == p.id }) { out.append(p) }
        }
        return out
    }
    /// Thrown by `gifSettings` when set (a read that fails, the write aside).
    var gifSettingsError: Error?
    func mediaSettings() throws -> MediaSettingsInfo {
        if let gifSettingsError { throw gifSettingsError }
        return lock.withLock { gifSettingsInfo }
    }
    /// How long `enableMediaProvider` takes to answer once it stored the
    /// consent (a device call still on the way).
    var enableDelay: TimeInterval?
    func enableMediaProvider(provider: UInt8, warningVersion: UInt16) throws {
        if let gifError { throw gifError }
        lock.withLock {
            _gifEnabled.append((provider, warningVersion))
            gifSettingsInfo.enabled = true
            gifSettingsInfo.enabledFromOtherDevice = nil
            gifSettingsInfo.enabledFromUnlistedDevice = false
            gifSettingsInfo.enabledAt = UInt64(Date().timeIntervalSince1970)
            gifSettingsInfo.consentOutdated = false
        }
        if let enableDelay { Thread.sleep(forTimeInterval: enableDelay) }
    }
    func disableMediaProvider(provider: UInt8) throws {
        if let gifError { throw gifError }
        lock.withLock {
            _gifDisabled.append(provider)
            gifSettingsInfo.enabled = false
            gifSettingsInfo.enabledFromOtherDevice = nil
            gifSettingsInfo.enabledFromUnlistedDevice = false
            gifSettingsInfo.enabledAt = nil
            gifSettingsInfo.consentOutdated = false
        }
    }
    func setMediaAutoLoad(on: Bool) throws {
        if let gifError { throw gifError }
        lock.withLock { _gifAutoLoad.append(on); gifSettingsInfo.autoLoad = on }
    }
    func setMediaClipSound(on: Bool) throws {
        if let gifError { throw gifError }
        lock.withLock { _mediaClipSound.append(on); gifSettingsInfo.clipSound = on }
    }
    /// The page of a kind, when it is not `gifPage`.
    var mediaPages: [MediaKindInfo: MediaPageInfo] = [:]
    /// The page of a number, for any kind, before `mediaPages` and `gifPage`.
    var mediaPagesByNumber: [UInt32: MediaPageInfo] = [:]
    /// How long the page of a number takes (a request on the way).
    var mediaPageDelays: [UInt32: TimeInterval] = [:]
    /// Thrown for the page of a number.
    var mediaPageErrors: [UInt32: Error] = [:]
    private func mediaPage(_ kind: MediaKindInfo, _ page: UInt32) throws -> MediaPageInfo {
        if let delay = mediaDelays[kind] ?? mediaPageDelays[page] { Thread.sleep(forTimeInterval: delay) }
        if let gifSearchError { throw gifSearchError }
        if let error = mediaPageErrors[page] { throw error }
        return mediaPagesByNumber[page] ?? mediaPages[kind] ?? gifPage
    }
    /// How long a search or trending of a kind takes (a request on the way).
    var mediaDelays: [MediaKindInfo: TimeInterval] = [:]
    private var _mediaCalls: [MediaCall] = []
    /// Every search and trending call, in order, with its kind.
    var mediaCalls: [MediaCall] { lock.withLock { _mediaCalls } }
    struct MediaCall: Equatable {
        let kind: MediaKindInfo
        /// Nil for trending.
        let query: String?
        let page: UInt32
    }
    func mediaSearch(kind: MediaKindInfo, query: String, page: UInt32, utcOffsetSecs: Int32) throws -> MediaPageInfo {
        lock.withLock {
            _gifSearches.append(query)
            _mediaCalls.append(MediaCall(kind: kind, query: query, page: page))
        }
        return try mediaPage(kind, page)
    }
    func mediaTrending(kind: MediaKindInfo, page: UInt32, utcOffsetSecs: Int32) throws -> MediaPageInfo {
        lock.withLock {
            _gifTrendingCalls += 1
            _mediaCalls.append(MediaCall(kind: kind, query: nil, page: page))
        }
        return try mediaPage(kind, page)
    }
    /// What `gifPreview` answers; `gifPreviewError` is thrown first when set.
    var gifPreviewData = Data("MP4".utf8)
    var gifPreviewError: Error?
    private var _gifPreviews: [String] = []
    /// The URLs `gifPreview` was called with.
    var gifPreviews: [String] { lock.withLock { _gifPreviews } }
    /// How long `gifPreview` takes (a request on the way).
    var gifPreviewDelay: TimeInterval = 0
    private var _previewsNow = 0
    private var _maxPreviewsAtOnce = 0
    /// The most `gifPreview` calls running at the same time.
    var maxPreviewsAtOnce: Int { lock.withLock { _maxPreviewsAtOnce } }
    /// The UTC offsets the GIF calls were given, in order.
    private var _gifOffsets: [Int32] = []
    var gifOffsets: [Int32] { lock.withLock { _gifOffsets } }
    func mediaPreview(kind: MediaKindInfo, url: String, utcOffsetSecs: Int32) throws -> Data {
        lock.withLock {
            _gifPreviews.append(url)
            _gifOffsets.append(utcOffsetSecs)
            _previewsNow += 1
            _maxPreviewsAtOnce = max(_maxPreviewsAtOnce, _previewsNow)
        }
        defer { lock.withLock { _previewsNow -= 1 } }
        if gifPreviewDelay > 0 { Thread.sleep(forTimeInterval: gifPreviewDelay) }
        if let gifPreviewError { throw gifPreviewError }
        return gifPreviewData
    }
    /// What `gifData` answers; `gifDataError` is thrown first when set.
    var gifMedia = MediaDataInfo(bytes: Data("MP4".utf8), format: .mp4, author: nil, title: "", tags: [])
    var gifDataError: Error?
    /// How long `gifData` takes (a request on the way).
    var gifDataDelay: TimeInterval = 0
    private var _gifDataCalls: [String] = []
    /// The GIF ids `gifData` was called with, in order.
    var gifDataCalls: [String] { lock.withLock { _gifDataCalls } }
    func mediaData(kind: UInt8, provider: UInt8, id: String, utcOffsetSecs: Int32) throws -> MediaDataInfo {
        lock.withLock { _gifDataCalls.append(id) }
        if gifDataDelay > 0 { Thread.sleep(forTimeInterval: gifDataDelay) }
        if let gifDataError { throw gifDataError }
        return gifMedia
    }
    func sendMedia(contact: String, media gif: MediaInfo, utcOffsetSecs: Int32, replyTo: Int64?, ttlSecs: UInt32?) throws {
        if let sendError { throw sendError }
        lock.withLock { _gifSent.append((contact, gif, replyTo, ttlSecs)) }
    }
    func mediaUsage(days: UInt8) throws -> [MediaUsageDayInfo] { gifUsageDays }
}

/// Runs device calls directly (no background task) in tests.
struct DirectRunner: CallRunner {
    func run<T: Sendable>(_ name: String, _ body: @escaping @Sendable () throws -> T) async throws -> T {
        try await Task.detached { try body() }.value
    }
}

extension Delivery {
    /// A one-device delivery in `state`, for canned messages.
    static func state(_ state: DeliveryState) -> Delivery {
        Delivery(state: state, sealedAt: 1, depositedAt: nil, receivedAt: nil, expiredAt: nil,
                 devices: 1, devicesReceived: state == .received ? 1 : 0,
                 devicesLeft: state == .onNetwork || state == .received ? 1 : 0,
                 devicesPending: state == .pending ? 1 : 0)
    }
}
