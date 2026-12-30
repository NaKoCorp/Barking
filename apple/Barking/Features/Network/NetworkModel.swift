import BarkingKit
import Foundation
import Observation
import SwiftUI

/// What the Network page says under its drawing, in a sentence.
enum NetworkState: Equatable {
    case answered, silent, notSynced, syncing
    /// No relay answered, and those of the signed lists are being tried.
    case rescuing
    /// Something on this iPhone stopped the last sync: no relay is at fault.
    case failedHere
    /// The relays were read and there is none: nothing can leave.
    case noRelay
    /// Some are known, none is in use.
    case noneInUse
    /// The relays are not read yet, or could not be: never "No relay".
    case loading, unreadable

    var title: String.LocalizationValue {
        switch self {
        case .answered: "The network answers"
        case .silent: "No relay answers"
        case .notSynced: "Not synced yet"
        case .failedHere: "Could not sync just now"
        case .syncing: "Syncing…"
        case .rescuing: "Looking for other relays…"
        case .noRelay: "No relay"
        case .noneInUse: "No relay in use"
        case .loading: "Loading the relays…"
        case .unreadable: "Relays unavailable"
        }
    }

    /// What it means for the messages.
    var note: String.LocalizationValue? {
        switch self {
        case .silent: "Your messages wait here. Barking tries again on its own while the app is open."
        case .failedHere: "Something on this iPhone stopped the sync. Your messages wait here. Barking tries again on its own while the app is open."
        case .noRelay: "Barking needs at least one relay to send and receive. Until then, your messages stay on this iPhone."
        default: nil
        }
    }

    /// Without a relay, a sync would reach nobody: adding one comes first.
    var canSync: Bool { self != .noRelay }
}

/// Network tab (screen 7, spec §5.7): Internet only in this block.
@MainActor @Observable
final class NetworkModel {
    /// What "Sync now" did, from the counts the core gave.
    enum SyncResult: Equatable {
        /// `waiting`: nil when what waits could not be read.
        case unreachable(waiting: Int?)
        case failedHere
        case done(sent: Int, received: Int)

        func text(bundle: Bundle = .main, locale: Locale = .current) -> String {
            switch self {
            case .failedHere: String(localized: "Could not sync just now", bundle: bundle, locale: locale)
            case .unreachable(nil): String(localized: "No relay answers", bundle: bundle, locale: locale)
            case .unreachable(let n?):
                n > 0 ? String(localized: "Still unreachable · \(n) packets wait", bundle: bundle, locale: locale)
                    : String(localized: "Still unreachable · nothing waits", bundle: bundle, locale: locale)
            case .done(let sent, let received):
                if sent == 0, received == 0 { String(localized: "Up to date", bundle: bundle, locale: locale) }
                else {
                    [sent > 0 ? String(localized: "Sent \(sent) packets", bundle: bundle, locale: locale) : nil,
                     received > 0 ? String(localized: "\(received) messages received", bundle: bundle, locale: locale) : nil]
                        .compactMap { $0 }.joined(separator: " · ")
                }
            }
        }
    }

    /// Why no relay answers, from what the last rescue entry observed.
    enum Trouble: Equatable {
        /// The phone has no network.
        case offline
        /// The site of the relay list did not answer either.
        case connection
        /// That site answered, no relay did.
        case relaysSilent

        func text(bundle: Bundle = .main, locale: Locale = .current) -> String {
            switch self {
            case .offline: String(localized: "No internet connection", bundle: bundle, locale: locale)
            case .connection: String(localized: "Check your connection", bundle: bundle, locale: locale)
            case .relaysSilent:
                String(localized: "Internet works, but no relay answers. This network may block them, or they are down. Try another network first.",
                       bundle: bundle, locale: locale)
            }
        }
    }

    /// What came of a relay just added. It is kept unless `refused`.
    enum AddCheck: Equatable {
        case answers
        /// It does not answer, and another one does.
        case silent
        /// No relay answers: this one is not accused.
        case nobodyAnswers
        /// Not added: `addError` says why.
        case refused

        func text(bundle: Bundle = .main, locale: Locale = .current) -> String? {
            switch self {
            case .answers: String(localized: "This relay answers", bundle: bundle, locale: locale)
            case .silent: String(localized: "This relay does not answer", bundle: bundle, locale: locale)
            case .nobodyAnswers:
                String(localized: "Relay added. No relay answers for now, check your connection.", bundle: bundle, locale: locale)
            case .refused: nil
            }
        }
    }

    /// What a load reads, each kept from its latest one.
    private enum Read { case sync, queue, nodes, blocked, dismissed, moderation, trouble, listWeb, outcome }

    private let core: CoreService
    /// Whether a relay answered the last sync; nil when it is not known,
    /// also after a sync stopped on this iPhone.
    private(set) var internetReachable: Bool?
    /// "Backup relay list": the signed list may be downloaded from its site
    /// when no relay answers. Nil until read.
    private(set) var listWeb: Bool?
    /// The last change of it was not stored.
    private(set) var listWebNotSaved = false
    /// Something on this iPhone stopped the last sync.
    private(set) var syncFailedHere = false
    private(set) var lastSync: Date?
    /// Nil unless the last sync reached nobody, and without a recent test of
    /// the connection: then the tab only says "No relay answers".
    private(set) var trouble: Trouble?
    /// How long what a rescue observed stands.
    static let testStandsFor: TimeInterval = 15 * 60
    /// A rescue entry has run for `rescueNotice`: "Looking for other relays…".
    private(set) var rescuing = false
    /// An automatic rescue is often over within milliseconds: it is not said
    /// before that long, so that the text never flashes.
    static let rescueNotice: Duration = .milliseconds(500)
    /// Waits out `rescueNotice` for the rescue started at `rescueSeen`.
    private var rescueWait: Task<Void, Never>?
    private var rescueSeen: Date?
    /// What waits on this iPhone, nil until read.
    private(set) var queue: PendingPackets?
    /// The last read of what waits failed: what was shown stays.
    private(set) var queueFailed = false
    /// Nodes in use (§7.1), by reliability then latency.
    private(set) var inUse: [NodeInfo] = []
    /// The rest of the view, behind "Other known nodes", in the same order.
    private(set) var others: [NodeInfo] = []
    private(set) var blockedCount = 0
    /// The moderation bulletin applied (anti-abuse spec §6.6): its age is
    /// shown, a stale one still applies. Nil until read.
    private(set) var moderation: ModerationStatus?
    /// Default nodes the user removed: "Restore the default nodes" shows
    /// only above zero.
    private(set) var dismissedDefaults = 0
    /// Said under the link when the restore failed.
    private(set) var resetError: String?
    private(set) var terminal: [String] = []
    /// "Sync now" (or the sync joined on opening) runs: its button spins.
    private(set) var syncing = false
    /// A sync started elsewhere (the launch, the timer, Chats) runs.
    private(set) var coreSyncing = false
    /// The relays were read once: until then the card does not say "No
    /// relay yet", which would be false while they load.
    private(set) var loaded = false
    /// The last read of the relays failed: what was shown stays, and a
    /// line says so (never taken for an empty list).
    private(set) var loadFailed = false
    /// On opening, a sync older than this runs again (the foreground timer's
    /// cadence, `SyncScheduler`).
    static let staleAfter: TimeInterval = 60
    /// The line of the last "Sync now" (or the sync run or joined on
    /// opening the tab), while no other sync came after it.
    var result: SyncResult? { resultSync == lastSync ? lastResult : nil }
    private var lastResult: SyncResult?
    /// The sync time the result belongs to: a later (background) sync
    /// moves `lastSync` and retires the line (review B4 #7).
    private var resultSync: Date?
    var addError: String?
    /// A relay just added is being asked, then a sync runs.
    private(set) var checkingRelay = false
    /// What came of it, while no other sync came after.
    var addCheck: AddCheck? { checkSync == lastSync ? lastCheck : nil }
    private var lastCheck: AddCheck?
    private var checkSync: Date?
    /// The latest relay added: only its outcome is said.
    private var checkRun = 0
    /// The time and the wait of `rescueNotice`; replaced in tests.
    private let clock: () -> Date
    private let sleep: (Duration) async -> Void
    private var loads = 0
    private var latest: [Read: Int] = [:]
    /// Posts a VoiceOver announcement (tests record it).
    var announce: (String) -> Void = { AccessibilityNotification.Announcement($0).post() }

    init(core: CoreService, clock: @escaping () -> Date = { Date() },
         sleep: @escaping (Duration) async -> Void = { try? await Task.sleep(for: $0) }) {
        self.core = core
        self.clock = clock
        self.sleep = sleep
    }

    private var isSyncing: Bool { syncing || coreSyncing }

    /// The relays were read and there is none.
    var hasNoRelay: Bool { loaded && inUse.isEmpty && others.isEmpty }

    var state: NetworkState {
        // First: a sync runs all along a rescue.
        if rescuing { return .rescuing }
        if hasNoRelay { return .noRelay }
        if isSyncing { return .syncing }
        guard loaded else { return loadFailed ? .unreadable : .loading }
        if inUse.isEmpty { return .noneInUse }
        return switch NetworkSky.reach(internetReachable, failed: syncFailedHere) {
        case .answered: .answered
        case .silent: .silent
        case .failed: .failedHere
        case .unknown, .syncing: .notSynced
        }
    }

    /// The trouble to show: none during a search, whose outcome replaces it.
    var notice: Trouble? { rescuing ? nil : trouble }
    /// Never merely because the app is unreachable: the user's own
    /// connection may be at fault. Kept on another network, where `trouble`
    /// no longer says it.
    var offersScan: Bool { !rescuing && relaysWereSilent }
    /// The last test found the internet working and every relay silent, on
    /// this network or the one before.
    private var relaysWereSilent = false

    /// The network as it is known here, with what still waits of `queue` at
    /// `now`: a packet whose lifetime is over is drawn nowhere.
    func sky(waiting queue: PendingPackets?, at now: Date) -> NetworkSky {
        .make(nodes: loaded ? inUse : nil, pending: queue?.alive(at: now), up: internetReachable, failed: syncFailedHere,
              syncing: isSyncing)
    }

    /// One relay alone, without what waits. Its path is dim when it did not
    /// answer just now, whatever the last sync said of the network, and
    /// there is none to a relay not in use: this iPhone may never have asked
    /// it anything.
    func sky(of node: NodeInfo, unreachable: Bool) -> NetworkSky {
        .make(nodes: [node], pending: nil, up: internetReachable, failed: syncFailedHere, syncing: isSyncing,
              lights: !unreachable)
    }

    /// "last sync 14:02 · Sent 3 packets", or "last try 14:02" when no relay
    /// answered or it was stopped here; nil before the first.
    func lastSyncLine(bundle: Bundle = .main, locale: Locale = .current) -> String? {
        guard let lastSync else { return nil }
        let time = lastSync.formatted(Date.FormatStyle(date: .omitted, time: .shortened, locale: locale))
        guard internetReachable == true, !syncFailedHere else { return String(localized: "last try \(time)", bundle: bundle, locale: locale) }
        let line = String(localized: "last sync \(time)", bundle: bundle, locale: locale)
        return ([line] + (isSyncing ? [] : [result?.text(bundle: bundle, locale: locale)].compactMap(\.self))).joined(separator: " · ")
    }

    /// "Moderation list updated 2 hours ago", "out of date" past its expiry
    /// (it still applies), or "No moderation list yet" before the first.
    static func bulletinLine(_ status: ModerationStatus?, now: Date = Date(),
                             bundle: Bundle = .main, locale: Locale = .current) -> String {
        guard let issued = status?.issuedAt else {
            return String(localized: "No moderation list yet", bundle: bundle, locale: locale)
        }
        let at = Date(timeIntervalSince1970: TimeInterval(issued))
        let relative = RelativeDateTimeFormatter()
        relative.locale = locale
        relative.unitsStyle = .full
        // "now" rather than "in 0 seconds"; "2 hours ago" stays in numbers.
        relative.dateTimeStyle = .named
        let age = relative.localizedString(for: min(at, now), relativeTo: now)
        return status?.stale == true
            ? String(localized: "Moderation list out of date, updated \(age)", bundle: bundle, locale: locale)
            : String(localized: "Moderation list updated \(age)", bundle: bundle, locale: locale)
    }

    /// Reads what the tab shows. A read that fails keeps what was shown (a
    /// database held by the notification extension, say) and sets
    /// `loadFailed`: the relays never vanish behind "No relay yet". Loads may
    /// overlap: a read that ends late never replaces a newer one.
    func load() async {
        loads += 1
        let turn = loads
        let last = await core.lastSync, at = await core.lastSyncAt, running = await core.isSyncing
        if isNewest(.sync, turn) {
            syncFailedHere = last?.failedLocally ?? false
            internetReachable = last.flatMap { $0.failedLocally && !$0.networkUp ? nil : $0.networkUp }
            lastSync = at
            coreSyncing = running
        }
        await readTrouble(turn)
        var failed = false
        func read<T>(_ what: Read, _ body: () async throws -> T, _ keep: (T) -> Void) async {
            do {
                let value = try await body()
                if isNewest(what, turn) { keep(value) }
            } catch { failed = true }
        }
        await readQueue(turn)
        await read(.nodes) { try await core.nodes() } _: { nodes in
            inUse = Self.sorted(nodes.filter(\.inUse))
            others = Self.sorted(nodes.filter { !$0.inUse })
            loaded = true
        }
        await read(.blocked) { try await core.blockedNodes().count } _: { blockedCount = $0 }
        await read(.dismissed) { try await core.dismissedDefaultsCount() } _: { dismissedDefaults = $0 }
        await read(.moderation) { try await core.moderationStatus() } _: { moderation = $0 }
        // Not over a change being stored, which it may have been read before.
        await read(.listWeb) { try await core.relayListWeb() } _: { if storingListWeb == nil { listWeb = $0 } }
        if isNewest(.outcome, turn) { loadFailed = failed }
    }

    /// What waits alone: a delivery that moved does not touch the relays.
    func loadQueue() async {
        loads += 1
        await readQueue(loads)
    }

    private func readQueue(_ turn: Int) async {
        do {
            let packets = try await core.pendingPackets()
            if isNewest(.queue, turn) { (queue, queueFailed) = (packets, false) }
        } catch {
            if isNewest(.queue, turn) { queueFailed = true }
        }
    }

    /// The title over `queue`. Never "nothing" before what waits was read,
    /// and a later read that fails does not hide what is still shown.
    func title(of queue: NetworkQueue?, locale: Locale) -> String {
        if let queue { return queue.title(locale: locale) }
        let key: String.LocalizationValue = queueFailed ? "What waits could not be read" : "Reading what waits…"
        return String(localized: key, bundle: .strings(for: locale), locale: locale)
    }

    private func isNewest(_ what: Read, _ turn: Int) -> Bool {
        guard turn > latest[what, default: 0] else { return false }
        latest[what] = turn
        return true
    }

    /// A sync started elsewhere: only the status moves.
    func syncStarted() async {
        loads += 1
        let turn = loads
        coreSyncing = await core.isSyncing
        await readTrouble(turn)
    }

    private func readTrouble(_ turn: Int) async {
        let since = await core.rescuingSince
        let reachedNobody = await core.lastSync?.reachedNobody == true
        let offline = await core.isOffline
        let last = await core.lastRescue
        let elsewhere = await core.lastRescueIsElsewhere
        guard isNewest(.trouble, turn) else { return }
        watchRescue(since: since)
        relaysWereSilent = false
        guard reachedNobody else { trouble = nil; return }
        if offline { trouble = .offline; return }
        // `abs`: the clock may have been set back since.
        guard let last, abs(clock().timeIntervalSince(last.at)) < Self.testStandsFor else { trouble = nil; return }
        relaysWereSilent = last.result == .relaysSilent
        trouble = switch last.result {
        case .offline: .offline
        case .siteUnreachable: .connection
        // On another network they may answer: not said before a new test.
        case .relaysSilent: elsewhere ? nil : .relaysSilent
        // `reached`: the sync that followed failed all the same.
        case .reached, .notTested: nil
        }
    }

    private func watchRescue(since: Date?) {
        guard since != rescueSeen else { return }
        rescueSeen = since
        rescuing = false
        rescueWait?.cancel()
        rescueWait = since.map { since in
            Task { [weak self, core, sleep] in
                await sleep(Self.rescueNotice)
                let lasts = await core.rescuingSince == since
                guard lasts, !Task.isCancelled else { return }
                self?.rescuing = true
            }
        }
    }

    /// The tab opens: what is known shows at once, then a sync runs if
    /// none ran lately, or the one running is joined, so that the button
    /// spins and its outcome is said (a failure included).
    func appear(now: Date = Date()) async {
        await load()
        guard !syncing else { return }
        let stale = lastSync.map { now.timeIntervalSince($0) > Self.staleAfter } ?? true
        if coreSyncing || stale { await syncNow() }
    }

    var showsReset: Bool { dismissedDefaults > 0 }

    /// Good, fair, new, weak, avoided; then the fastest; an unknown latency
    /// last; the id breaks a tie so the list never reshuffles.
    static func sorted(_ nodes: [NodeInfo]) -> [NodeInfo] {
        func rank(_ r: Reliability) -> Int {
            switch r {
            case .good: 0
            case .fair: 1
            case .new: 2
            case .weak: 3
            case .avoided: 4
            }
        }
        return nodes.sorted {
            (rank($0.reliability), $0.latencyMs ?? .max, $0.id) < (rank($1.reliability), $1.latencyMs ?? .max, $1.id)
        }
    }

    /// Brings back the default nodes the user removed (Ruling J: the core
    /// is called here, so a failure is told apart from "nothing to
    /// restore"); how many came back, 0 on failure with `resetError` set.
    func resetDefaults(info: [String: Any] = Bundle.main.infoDictionary ?? [:]) async -> Int {
        var info = info
        #if BARKING_DEV
        // As at launch: a UI test never dials a developer's nodes.
        if UITestNetwork.isolated { info["BarkingBootstrapNodes"] = nil }
        #endif
        let entries = BootstrapNodes.entries(info: info).map { DefaultNode(id: $0.id, addr: $0.addr) }
        do {
            let restored = try await core.resetDefaultNodes(entries)
            resetError = nil
            await load()
            return restored
        } catch {
            resetError = String(localized: "The default nodes could not be restored.")
            await load()
            return 0
        }
    }

    /// What "Backup relay list" does, on and off, and who sees it.
    static func listWebText(bundle: Bundle = .main, locale: Locale = .current) -> String {
        String(localized: "When no relay answers, Barking downloads a signed list of relays from www.nakocorp.com. GitHub, which hosts the site, then sees your IP address and can tell you use Barking. Off, the list comes from relays only.",
               bundle: bundle, locale: locale)
    }

    /// The changes of the switch being stored, one at a time, and the last
    /// one asked for.
    private var storingListWeb: Task<Void, Never>?
    private var wantedListWeb: Bool?

    /// Shown at once; a change the core refused shows what it holds. After
    /// quick taps, the core holds the last one.
    @discardableResult
    func setListWeb(_ on: Bool) -> Task<Void, Never> {
        listWeb = on
        wantedListWeb = on
        if let storingListWeb { return storingListWeb }
        let task = Task { await storeListWeb() }
        storingListWeb = task
        return task
    }

    private func storeListWeb() async {
        while let on = wantedListWeb {
            wantedListWeb = nil
            var held: Bool?
            var refused = false
            do {
                try await core.setRelayListWeb(on)
            } catch {
                refused = true
                held = try? await core.relayListWeb()
            }
            // Changed again meanwhile: only the last one is said.
            guard wantedListWeb == nil else { continue }
            listWebNotSaved = refused
            listWeb = refused ? held ?? !on : on
        }
        storingListWeb = nil
    }

    /// The button: VoiceOver, still on it, hears what the sync did, and
    /// why no relay answered if that is known.
    func syncAndSay(locale: Locale = .current) async {
        await syncNow()
        guard let result else { return }
        // In one announcement: a second one would cut the first.
        let said = [result.text(bundle: .strings(for: locale), locale: locale), notice?.text(bundle: .strings(for: locale), locale: locale)]
        announce(said.compactMap(\.self).joined(separator: ". "))
    }

    func syncNow() async {
        syncing = true
        defer { syncing = false }
        let outcome = await core.sync(reason: .pull)
        terminal = outcome.lines
        await load()
        lastResult = outcome.failedLocally ? .failedHere
            : outcome.networkUp ? .done(sent: outcome.sent, received: outcome.received)
            : .unreachable(waiting: queue.map { Int($0.alive(at: Date()).packets) })
        resultSync = lastSync
    }

    /// `barking://node#<52-char id>@<ip:port>`.
    /// A `barking://node#<id>@<ip:port>` link, or its universal link (`AppLink`).
    static func parseRelay(link: String) -> (id: String, addr: String)? {
        guard let url = URL(string: AppLink.appScheme(link)), url.scheme == "barking", url.host() == "node",
              let frag = url.fragment(percentEncoded: false),
              let at = frag.lastIndex(of: "@") else { return nil }
        return validRelay(id: String(frag[..<at]), addr: String(frag[frag.index(after: at)...]))
    }

    /// A scanned QR code: its bytes as UTF-8, else the scanner's own text,
    /// whichever holds a relay link.
    static func scannedRelay(_ data: Data?, text: String?) -> (id: String, addr: String)? {
        [data.flatMap { String(data: $0, encoding: .utf8) }, text]
            .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }
            .lazy.compactMap(parseRelay(link:)).first
    }

    /// The link a relay is shared with, as `parseRelay` reads it.
    static func relayLink(id: String, addr: String) -> URL? {
        URL(string: "barking://node#\(id)@\(addr)")
    }

    static func validRelay(id: String, addr: String) -> (id: String, addr: String)? {
        let id = id.trimmingCharacters(in: .whitespaces).uppercased()
        let addr = addr.trimmingCharacters(in: .whitespaces)
        let base32 = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567")
        guard id.count == 52, id.unicodeScalars.allSatisfy(base32.contains),
              let colon = addr.lastIndex(of: ":"), Int(addr[addr.index(after: colon)...]) != nil
        else { return nil }
        return (id, addr)
    }

    func addRelay(id: String, addr: String) async -> Bool {
        guard let r = Self.validRelay(id: id, addr: addr) else {
            addError = "Check the identifier (52 characters) and the address (ip:port)."
            return false
        }
        do {
            try await core.addNode(id: r.id, addr: r.addr)
            addError = nil
            await load()
            return true
        } catch {
            addError = "This relay could not be added."
            return false
        }
    }

    /// Adds a relay, asks it, then syncs. `kept` runs as soon as it is
    /// added: the rest takes seconds when nobody answers.
    func addAndCheck(id: String, addr: String, kept: () -> Void = {}) async -> AddCheck {
        guard await addRelay(id: id, addr: addr), let r = Self.validRelay(id: id, addr: addr) else { return .refused }
        kept()
        checkRun += 1
        let run = checkRun
        checkingRelay = true
        let check = await self.check(r.id)
        await load()
        if run == checkRun {
            checkingRelay = false
            lastCheck = check
            checkSync = lastSync
        }
        return check
    }

    private func check(_ id: String) async -> AddCheck {
        if (try? await core.checkAddedNode(id: id)) != nil {
            _ = await core.syncAfterSettings()
            return .answers
        }
        guard await core.syncAfterSettings().networkUp else { return .nobodyAnswers }
        // The relay the sync reached may be this one: asked once more
        // before it is accused.
        do {
            _ = try await core.checkAddedNode(id: id)
            return .answers
        } catch BarkingError.Network {
            return .silent
        } catch {
            // It could not be asked (the database): nothing to blame it for.
            return .nobodyAnswers
        }
    }
}

/// Settings tab (screen 8): language, appearance, display name.
@MainActor @Observable
final class SettingsModel {
    private let core: CoreService
    private(set) var displayName = ""
    private(set) var fingerprint = ""

    init(core: CoreService) { self.core = core }

    /// 1 to 64 characters, edges trimmed (the core's limit is 64 bytes).
    static func validName(_ s: String) -> String? {
        let t = s.trimmingCharacters(in: .whitespacesAndNewlines)
        return (1...64).contains(t.utf8.count) ? t : nil
    }

    func load() async {
        displayName = (try? await core.displayName()) ?? ""
        fingerprint = (try? await core.fingerprint()) ?? ""
    }

    func rename(_ s: String) async {
        guard let n = Self.validName(s) else { return }
        try? await core.setDisplayName(n)
        await load()
    }

    var fingerprintShort: String { FingerprintFormat.grouped(fingerprint, form: .short) }
}

/// Linked devices (screen 9): linking, the admin transfer, removing a
/// device, and leaving the account (spec §8.2). One for the app, beside its
/// core: a departure goes on, and its failure stays, when the screen closes.
@MainActor @Observable
final class DevicesModel {
    /// What "Disconnect this device" does here.
    enum DisconnectPlan: Equatable {
        /// A linked device: my other devices remove it, then the wipe.
        case leave
        /// The administrator with other devices: one of them takes the root
        /// key, removes this one at its ack, then the wipe.
        case handOver(candidates: [MyDeviceInfo])
        /// The administrator alone: the wipe, nobody is told.
        case erase
    }

    /// Where a departure stands.
    enum Departure: Equatable {
        case idle
        /// The root key is on its way to `name`; the wipe follows its ack.
        case handingOver(name: String)
        /// The transfer expired: nothing erased, this device keeps the root.
        case handoverFailed(name: String)
        /// The request to be removed is queued; a sync sends it.
        case sending
        /// The request has not left this iPhone yet (offline, deposit
        /// refused, or a sync started before it): nothing erased yet.
        case notSent
        case failed
        /// The wipe runs: the core is closing or closed.
        case erasing
        /// The wipe did not finish: its marker blocks a new identity.
        case wipeFailed
        /// Erased: back to the welcome screen.
        case wiped
    }

    private let core: CoreService
    /// Asks the owner with a reason (`SensitiveAction`); replaced in tests.
    private let owner: (String) async -> Bool
    private var askingLink = false
    /// `finishLeaving` runs: a second "Try again" adds nothing.
    private var leaving = false
    private let wipe: (CoreService) async throws -> Void
    /// Where a handover under way is kept, so that it is still told after a
    /// relaunch; nil keeps nothing.
    private let defaults: UserDefaults?
    /// The name of the device it goes to, and the id of this one, which
    /// confirmed it: a backup brings the settings back without the identity.
    /// Goes with a wipe, as every `barking.` setting.
    nonisolated static let handoverKey = "barking.handoverTo"
    /// The core is asked to start a handover, which is kept already.
    private var startingHandover = false

    nonisolated static func keepHandover(by device: String, to name: String, in defaults: UserDefaults) {
        defaults.set(["device": device, "name": name], forKey: handoverKey)
    }

    /// Also for a new identity: made, recovered or linked.
    nonisolated static func forgetHandover(in defaults: UserDefaults) { defaults.removeObject(forKey: handoverKey) }
    private(set) var devices: [MyDeviceInfo] = []
    /// The device a root key transfer awaits the ack of.
    private(set) var pendingTarget: String?
    /// Removed from the account by a newer device list.
    private(set) var removed = false
    private(set) var transferFailed = false
    private(set) var removeFailed = false
    private(set) var departure: Departure = .idle

    init(core: CoreService,
         owner: @escaping (String) async -> Bool = Owner.check,
         wipe: @escaping (CoreService) async throws -> Void = { try await Wipe.run(closing: $0) },
         defaults: UserDefaults? = nil) {
        self.core = core
        self.owner = owner
        self.wipe = wipe
        self.defaults = defaults
    }

    /// The app's: a departure ends with the router's one erase, which leads
    /// to the welcome screen whatever screen is shown. Never erases another
    /// identity than its own, already gone by then.
    convenience init(core: CoreService, router: AppRouter,
                     owner: @escaping (String) async -> Bool = Owner.check,
                     erase: ((CoreService?) async throws -> Void)? = nil,
                     defaults: UserDefaults = .standard) {
        self.init(core: core, owner: owner, wipe: { core in
            guard router.core === core else { return }
            try await router.eraseAndRestart(wipe: erase)
        }, defaults: defaults)
    }

    private var isAdmin: Bool { devices.contains { $0.thisDevice && $0.admin } }
    var canLink: Bool { isAdmin && pendingTarget == nil && !removed && departure == .idle }
    var count: Int { devices.count }

    /// Only the administrator, to another device, one transfer at a time.
    func canTransfer(to device: MyDeviceInfo) -> Bool { canLink && !device.thisDevice }
    /// Only the administrator removes, and never itself (it disconnects).
    func canRemove(_ device: MyDeviceInfo) -> Bool { canLink && !device.thisDevice }
    /// This device, while it still belongs to the account (a removed device
    /// resets from its banner) and no transfer is under way.
    func canDisconnect(_ device: MyDeviceInfo) -> Bool {
        device.thisDevice && !removed && pendingTarget == nil && departure == .idle
    }

    /// On its way out by its own choice, up to the wipe: being removed is what
    /// it asked for, not news to tell.
    var erasesItself: Bool {
        switch departure {
        case .handingOver, .sending, .notSent, .erasing, .wipeFailed, .wiped: true
        case .idle, .handoverFailed, .failed: false
        }
    }

    /// There is something to say of a departure (`DepartureRow`).
    var isDeparting: Bool { departure != .idle && departure != .wiped }

    var disconnectPlan: DisconnectPlan {
        guard isAdmin else { return .leave }
        let others = devices.filter { !$0.thisDevice }
        return others.isEmpty ? .erase : .handOver(candidates: others)
    }

    /// The screen opens: what it said about an earlier request goes.
    func opened() async {
        transferFailed = false
        removeFailed = false
        await load()
    }

    func load() async {
        // The core is closed: reading it would only empty the list.
        if [.erasing, .wipeFailed, .wiped].contains(departure) { return }
        devices = (try? await core.myDevices()) ?? []
        pendingTarget = try? await core.adminTransferPending()
        // An error keeps what was known: a removed device stays one.
        do { removed = try await core.removed() != nil } catch {}
        await resume()
    }

    /// The app was killed on the way out: after `leave` or the handover's
    /// ack, the request is queued and the departure finishes here; before the
    /// ack, the handover goes on.
    private func resume() async {
        guard canResume, let ready = try? await core.leaveReady(), canResume else { return }
        if ready {
            departure = .sending
            await finishLeaving()
            return
        }
        // Whose handover it was decides; unread, nothing is decided.
        guard let defaults, defaults.object(forKey: Self.handoverKey) != nil,
              let me = try? await core.myDevices().first(where: \.thisDevice)?.id, canResume else { return }
        let kept = defaults.dictionary(forKey: Self.handoverKey) as? [String: String]
        if let name = kept?["name"], kept?["device"] == me {
            departure = .handingOver(name: name)
        } else {
            Self.forgetHandover(in: defaults)
        }
    }

    private var canResume: Bool { departure == .idle && !startingHandover }

    /// What became of a request to be removed.
    private enum Request { case queued, failed, alreadyRemoved }

    /// Asks my other devices to remove this one. Only for a departure that
    /// was confirmed here. Removed already, by another way (the account
    /// recovered elsewhere): only the erase is left.
    private func requestRemoval() async -> Request {
        do {
            try await core.leave()
            return .queued
        } catch BarkingError.DeviceRemoved {
            return .alreadyRemoved
        } catch {
            return .failed
        }
    }

    /// The request, then what follows it, from `.sending`.
    private func leave() async {
        let request = await requestRemoval()
        guard departure == .sending else { return }
        switch request {
        case .queued: await finishLeaving()
        case .alreadyRemoved: await finish()
        case .failed: departure = .failed
        }
    }

    /// Follows a departure from the tabs: now, then after each sync.
    func watch() async {
        // Listening first: a sync that ends meanwhile is not missed.
        let changes = await core.changes
        await follow()
        for await change in changes where change == .network { await follow() }
    }

    /// One look after a sync. It reads what the sync did and never starts
    /// one: its end would call this again. Only a request found queued, once
    /// per launch, is sent at once (`resume`).
    private func follow() async {
        switch departure {
        case .idle: await resume()
        case .handingOver: await checkHandover()
        case .notSent: await checkRequest()
        default: break
        }
    }

    /// The request that had not left: gone with an ordinary sync, the wipe
    /// follows; expired, a new one leaves with the next.
    private func checkRequest() async {
        guard !leaving, let state = try? await core.leaveState(), !leaving, departure == .notSent else { return }
        switch state {
        case .left:
            await finish()
        case .expired:
            leaving = true
            defer { leaving = false }
            if await requestRemoval() == .alreadyRemoved, departure == .notSent { await finish() }
        default:
            break
        }
    }

    /// An erase asked for elsewhere ("Erase Barking") closed the core: the
    /// departure can only follow it.
    func follow(erase: AppRouter.EraseState?) {
        guard isDeparting, let erase else { return }
        departure = erase == .running ? .erasing : .wipeFailed
    }

    /// "Link a new device" (F2, spec B11): Face ID straight from the button,
    /// before the sheet shows. A second tap while it is up asks nothing more.
    func confirmLink() async -> Bool {
        guard !askingLink else { return false }
        askingLink = true
        defer { askingLink = false }
        return await SensitiveAction.confirm(.link, owner: owner)
    }

    /// Sends the root to `device` (F12): the owner first; a refusal sends
    /// and shows nothing.
    func transfer(to device: MyDeviceInfo) async {
        guard await SensitiveAction.confirm(.transferAdmin, owner: owner) else { return }
        transferFailed = false
        do {
            try await core.transferAdmin(to: device.id)
        } catch BarkingError.RootLocked {
            // Face ID for the identity cancelled: nothing shown.
        } catch {
            transferFailed = true
        }
        await load()
    }

    func remove(_ device: MyDeviceInfo) async {
        guard await SensitiveAction.confirm(.removeDevice, owner: owner) else { return }
        removeFailed = false
        do {
            try await core.removeDevice(device.id)
        } catch BarkingError.RootLocked {
        } catch {
            removeFailed = true
        }
        await load()
    }

    /// "Disconnect this device", once confirmed, for `.leave` and `.erase`
    /// (`.handOver` goes through `handOver(to:)`).
    func disconnect() async {
        guard departure == .idle, await SensitiveAction.confirm(.disconnect, owner: owner),
              departure == .idle else { return }
        switch disconnectPlan {
        case .erase:
            await finish()
        case .leave:
            departure = .sending
            await leave()
        case .handOver:
            break
        }
    }

    /// The administrator leaves through `device`.
    func handOver(to device: MyDeviceInfo) async {
        guard canResume, await SensitiveAction.confirm(.handOver, owner: owner), canResume else { return }
        transferFailed = false
        startingHandover = true
        // Before the core is asked: a kill between the two loses nothing.
        if let defaults, let me = devices.first(where: \.thisDevice) {
            Self.keepHandover(by: me.id, to: device.name, in: defaults)
        }
        do {
            try await core.transferAndLeave(to: device.id)
            departure = .handingOver(name: device.name)
        } catch {
            if let defaults { Self.forgetHandover(in: defaults) }
            if case BarkingError.RootLocked = error {} else { transferFailed = true }
        }
        startingHandover = false
        await load()
    }

    /// Linked devices is open during a handover: syncs more often than the
    /// tabs do, for the ack of the root key.
    func followHandover(every interval: Duration = .seconds(5)) async {
        while case .handingOver = departure, !Task.isCancelled {
            try? await Task.sleep(for: interval)
            guard !Task.isCancelled else { return }
            await pollHandover()
        }
    }

    /// One step of the handover: a sync, then what came of it.
    func pollHandover() async {
        guard case .handingOver = departure else { return }
        _ = await core.sync(reason: .timer)
        await checkHandover()
    }

    /// Where the handover stands: the wipe once the request to be removed is
    /// queued. A transfer that expired leaves `leave_ready`
    /// false forever (known core limit): the handover failed, nothing erased.
    /// A read that fails (the extension holds the lock) decides nothing:
    /// the next sync asks again.
    private func checkHandover() async {
        guard case .handingOver(let name) = departure else { return }
        let ready: Bool, pending: String?, stillAdmin: Bool
        do {
            ready = try await core.leaveReady()
            pending = ready ? nil : try await core.adminTransferPending()
            stillAdmin = ready || pending != nil
                ? true : try await core.myDevices().contains { $0.thisDevice && $0.admin }
        } catch {
            return
        }
        // Another look, or an erase, may have ended it during the reads.
        guard departure == .handingOver(name: name), ready || pending == nil else { return }
        if let defaults { Self.forgetHandover(in: defaults) }
        if ready {
            departure = .sending
            await finishLeaving()
        } else if stillAdmin {
            // The transfer expired: the root never left this device.
            departure = .handoverFailed(name: name)
            await load()
        } else {
            // The root moved, but no request could be sealed at the ack: ask
            // to be removed as any linked device does.
            departure = .sending
            await leave()
        }
    }

    /// Sends the queued request to be removed, then wipes once every copy
    /// has left (`.left`: a node accepted it, or it was acked). A sync's
    /// outcome is not enough: one already in flight may have started before
    /// the request was queued. A request that expired before leaving is
    /// queued again. Until it has left nothing is erased; the user retries.
    func finishLeaving() async {
        guard !leaving, departure == .sending || departure == .notSent else { return }
        leaving = true
        defer { leaving = false }
        departure = .sending
        var state = await syncedLeaveState()
        if state == .waiting {
            // The sync answered may have been one already in flight: once more.
            state = await syncedLeaveState()
        }
        if state == .expired {
            switch await requestRemoval() {
            case .queued: state = await syncedLeaveState()
            case .alreadyRemoved: state = .left
            case .failed: state = .waiting
            }
        }
        // Erased from elsewhere meanwhile: the core is closed.
        guard departure == .sending else { return }
        guard state == .left else {
            departure = .notSent
            return
        }
        await finish()
    }

    private func syncedLeaveState() async -> LeaveState {
        _ = await core.sync(reason: .afterSend)
        return (try? await core.leaveState()) ?? .waiting
    }

    /// The wipe failed: the service is closed already, only the wipe is left.
    func retryWipe() async {
        guard departure == .wipeFailed else { return }
        await finish()
    }

    func dismissDeparture() {
        if case .handoverFailed = departure { departure = .idle }
        if departure == .failed { departure = .idle }
    }

    private func finish() async {
        departure = .erasing
        do {
            try await wipe(core)
            departure = .wiped
        } catch {
            departure = .wipeFailed
        }
    }
}
