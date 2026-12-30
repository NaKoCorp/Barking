import BarkingKit
import Foundation
import Observation

/// Text of a log entry, from the key and args the core gives: the app
/// translates, the core's English `describe()` is never shown.
enum LogText {
    /// Args that are Unix seconds, by key: shown as a date.
    private static let dateArgs: [String: Int] = ["log.packet_sealed": 2, "log.attachment_stored": 2,
                                                  "log.bulletin_accepted": 0, "log.bulletin_stale": 0]
    /// Args that are sizes in bytes, by key: shown as a file size.
    private static let byteArgs: [String: Set<Int>] = ["log.attachment_stored": [3, 4]]
    /// Args that are counts, by key: the text has plural forms (stringsdict).
    private static let countArgs: [String: Set<Int>] = ["log.history_imported": [0]]

    static func render(_ entry: LogEntry, locale: Locale = .current) -> String {
        format(NSLocalizedString(entry.key, tableName: "Log", comment: ""), entry, locale: locale)
    }

    /// The journal row's title (U-30): short, one line, from
    /// `log.title.<name>` (a sealed packet has one per mailbox kind).
    static func title(_ entry: LogEntry, locale: Locale = .current) -> String {
        let name = entry.key.hasPrefix("log.") ? String(entry.key.dropFirst(4)) : entry.key
        var key = "log.title.\(name)"
        if entry.key == "log.packet_sealed" {
            key += entry.args.count > 3 && entry.args[3] == "@intro_mailbox" ? ".intro_mailbox" : ".daily_mailbox"
        }
        let format = NSLocalizedString(key, tableName: "Log", comment: "")
        // An unknown key (a newer core): the full text still says it all.
        return format == key ? render(entry, locale: locale) : self.format(format, entry, locale: locale)
    }

    /// The text under the title. A sealed packet leaves out what the meta
    /// line already gives (size, tier, expiry), so raw bytes never show.
    static func body(_ entry: LogEntry, locale: Locale = .current) -> String {
        guard entry.key == "log.packet_sealed", entry.args.count > 3 else { return render(entry, locale: locale) }
        let mailbox = NSLocalizedString("log.arg.\(entry.args[3].dropFirst())", tableName: "Log", comment: "")
        return String(format: NSLocalizedString("log.body.packet_sealed", tableName: "Log", comment: ""),
                      locale: locale, mailbox)
    }

    /// The meta line after the time: "16 KB · large · expires 13 Nov 11:50"
    /// for a sealed packet, nothing for the others.
    static func meta(_ entry: LogEntry) -> [String] {
        guard entry.key == "log.packet_sealed", entry.args.count > 2 else { return [] }
        var parts: [String] = []
        if let size = UInt64(entry.args[0]) { parts.append(ByteSize.kilobytes(size)) }
        if entry.args[1].hasPrefix("@") {
            parts.append(NSLocalizedString("log.arg.\(entry.args[1].dropFirst())", tableName: "Log", comment: ""))
        }
        if let secs = TimeInterval(entry.args[2]) {
            // "13 Nov 11:50": the day and the clock, without the "at" a
            // combined format adds, so the meta line stays short.
            let d = Date(timeIntervalSince1970: secs)
            let date = "\(d.formatted(.dateTime.day().month())) \(d.formatted(.dateTime.hour().minute()))"
            parts.append(String(localized: "expires \(date)"))
        }
        return parts
    }

    private static func format(_ format: String, _ entry: LogEntry, locale: Locale) -> String {
        let args: [any CVarArg] = entry.args.enumerated().map { i, raw -> any CVarArg in
            if raw.hasPrefix("@") {
                // One token, or a list of them ("@a,@b"): each translated, joined.
                return raw.split(separator: ",")
                    .map { NSLocalizedString("log.arg.\($0.dropFirst())", tableName: "Log", comment: "") }
                    .joined(separator: ", ")
            }
            if countArgs[entry.key]?.contains(i) == true, let n = Int(raw) { return n }
            if byteArgs[entry.key]?.contains(i) == true, let n = Int64(raw) {
                return n.formatted(.byteCount(style: .file).locale(locale))
            }
            if dateArgs[entry.key] == i, let secs = TimeInterval(raw) {
                return Date(timeIntervalSince1970: secs).formatted(.dateTime.day().month().year().hour().minute())
            }
            return raw
        }
        return String(format: format, locale: locale, arguments: args)
            .trimmingCharacters(in: .whitespaces)
    }
}

/// The glyph that leads a journal row's meta line (U-30): which way the
/// event went, in place of an icon. Never colour alone.
enum LogGlyph: Equatable {
    case sent, received, verified, warning, devices, node, other

    static func of(key: String) -> LogGlyph {
        switch key {
        case "log.packet_sealed", "log.ack_emitted", "log.node_deposit", "log.rescue_sent",
             "log.backup_written", "log.backup_deleted", "log.auto_resent", "log.auto_reinvited",
             "log.attachment_stored", "log.attachment_erased": .sent
        case "log.packet_opened", "log.node_fetch", "log.duplicate_ignored", "log.rescue_received": .received
        case "log.ack_verified": .verified
        case "log.contact_key_changed", "log.decrypt_failed", "log.rescue_key_refused", "log.bulletin_stale": .warning
        case "log.node_avoided", "log.node_blocked", "log.node_unblocked": .node
        case "log.device_linked", "log.link_finished", "log.sync_applied", "log.sync_skipped",
             "log.contact_card_updated", "log.bundle_updated", "log.history_imported", "log.own_devices_updated", "log.seal_skipped",
             "log.card_skipped",
             "log.admin_transfer_started", "log.admin_transferred", "log.admin_received",
             "log.this_device_removed", "log.device_removed", "log.remove_requested": .devices
        // Session, rejected frame, and any key a newer core adds: a glyph
        // that claims nothing.
        default: .other
        }
    }

    var symbol: String {
        switch self {
        case .sent: "↑"
        case .received: "↓"
        case .verified: "✓"
        case .warning: "✗"
        case .devices: "⇄"
        case .node: "≋"
        case .other: "·"
        }
    }

    /// Asset name of the glyph.
    var token: String {
        switch self {
        case .verified: "ok"
        case .warning: "danger"
        case .sent, .received: "accent"
        default: "fgSoft"
        }
    }

    /// ✓ and ✗ come from the system font: Fira Code draws ✓ like a √.
    var usesSystemFont: Bool { self == .verified || self == .warning }
}

/// One line of the journal: a title, a meta line, then the explanation.
struct LogRow: Identifiable, Equatable {
    /// Id of the event in the core's log (unique, grows with time).
    let id: Int64
    let at: Date
    let family: String
    let title: String
    let glyph: LogGlyph
    /// What follows the time on the meta line ("16 KB", "large", …).
    let details: [String]
    /// The explanation, shown two lines until tapped.
    let text: String
    let security: Bool

    /// "11:58 · 16 KB · large · expires 13 Nov 11:50" (the glyph is drawn
    /// before it).
    var meta: String {
        ([at.formatted(.dateTime.hour().minute())] + details).joined(separator: " · ")
    }
}

/// The rows of one day, newest first.
struct LogDay: Identifiable, Equatable {
    var id: Date { date }
    /// Start of the day.
    let date: Date
    let rows: [LogRow]
    /// "Klipy contacted 14 times · …": the day's calls to each media
    /// provider, one line per provider, counted by the core per day only
    /// (spec §6.3, spec GIF §6.7).
    var media: [String] = []
    /// "Relay list: site contacted 2 times": the day's contacts with the
    /// site of the signed relay list; nil without any.
    var relayList: String?
}

/// A line of "Where my data is".
struct DataRow: Identifiable, Equatable {
    let id: String
    let icon: String
    let title: String
    let detail: String
}

/// A subscribed node of "Wake-ups": its short id and what it holds.
struct WakeRow: Identifiable, Equatable {
    let id: String
    let title: String
    let detail: String
}

/// Which events the journal lists. "Keys and devices" is the security class:
/// the events to watch first.
enum JournalFilter: Hashable { case everything, keysAndDevices }

/// Settings › Transparency (spec block 2b §5): the core's journal by day,
/// 100 entries a page, and where the data is.
@MainActor @Observable
final class TransparencyModel {
    static let pageSize: UInt32 = 100

    private let core: CoreService
    private let push: PushToken
    private let locale: Locale
    private let protection: () -> String
    private let calendar: Calendar
    private let now: () -> Date
    private(set) var days: [LogDay] = []
    private(set) var dataRows: [DataRow] = []
    /// Nil until read.
    private(set) var wakeState: NotificationsState?
    private(set) var wakeRows: [WakeRow] = []
    /// When the last wake was handled; nil: never.
    private(set) var lastWake: Date?
    /// The settings read failed: the state and the last wake are unknown.
    private(set) var prefsFailed = false
    /// The subscriptions read failed: the nodes are unknown.
    private(set) var nodesFailed = false
    /// Instant notifications are on but Apple has not given a token yet.
    var waitingForToken: Bool { !prefsFailed && wakeState == .on && push.token == nil }
    /// The state of the wake-ups and why, in words; not read, it is neither
    /// on nor off.
    var wakeText: String {
        guard let wakeState, !prefsFailed else { return String(localized: "Unavailable") }
        if waitingForToken { return String(localized: "Waiting for Apple's token") }
        return switch wakeState {
        case .on: String(localized: "On")
        case .off: String(localized: "Off: instant notifications are turned off")
        case .notAsked: String(localized: "Off: Barking has not asked to send notifications yet")
        case .denied: String(localized: "Off: notifications are not allowed on this iPhone")
        case .noRelay: String(localized: "Off: no wake-up relay in this build")
        }
    }
    private(set) var canLoadMore = false
    private(set) var loading = false
    private(set) var filter: JournalFilter = .everything
    private var rows: [LogRow] = []
    /// Id of the oldest row loaded: the next page starts before it.
    private var cursor: Int64?
    /// "Who sees what", nil until the settings are read.
    private(set) var map: DataMap?
    /// This phone's calls to the media providers, by local date (`GifDay`)
    /// and provider.
    private var mediaUsage: [MediaUsageDayInfo] = []
    /// This phone's contacts with the site of the signed relay list, by UTC day.
    private var listUsage: [RelayListUsage] = []
    /// Reads of the settings started: the last one is the one to publish.
    private var readings = 0
    /// The journal's first page is shown.
    private var journalRead = false
    /// The providers the app uses now, in the order of the kinds: their
    /// names and the order of their lines.
    private var providers: [MediaProviderInfo] = []

    init(core: CoreService, push: PushToken = .shared,
         protection: @escaping () -> String = { KeyStore.live.protection },
         calendar: Calendar = .current, locale: Locale = .current,
         now: @escaping () -> Date = { Date() }) {
        self.core = core
        self.push = push
        self.locale = locale
        self.protection = protection
        self.calendar = calendar
        self.now = now
    }

    /// Nothing to list: neither an event nor a day's count.
    var isEmpty: Bool { days.isEmpty }
    /// The oldest row loaded: showing it asks for the next page.
    var oldestID: Int64? { cursor }

    func load() async {
        dataRows = Self.dataRows(protection: protection())
        await readSettings()
        await reload()
    }

    /// What the map and "Wake-ups" say, without the journal: also when the
    /// app comes back, as a read may have failed or the permission changed in
    /// the iPhone's Settings. Read-only: nothing is written to the core. A
    /// failed read is remembered, never shown as a clean state.
    ///
    /// Two reads can overlap, and the first end last (it waited for the
    /// core's lock): only the latest one is published.
    func readSettings() async {
        readings += 1
        let reading = readings
        await push.refreshStatus()
        let prefs = try? await core.notificationPrefs()
        let nodes = try? await core.wakeStatus().nodes
        let providers = (try? await core.mediaProviders()) ?? []
        // The provider of GIFs and whether it is on: the consent the core
        // reports is that provider's.
        let gifProvider = try? await core.mediaProvider(for: .gif)
        let media = try? await core.mediaSettings()
        // The calls of the last 30 days with any provider, on now or not.
        let usage = (try? await core.mediaUsage(days: 30)) ?? []
        let lists = (try? await core.relayListUsage()) ?? []
        let backup = Self.backup(try? await core.backupStatus())
        guard reading == readings else { return }

        prefsFailed = prefs == nil
        wakeState = .resolve(info: push.info, status: push.status, instant: prefs?.instant ?? false)
        lastWake = prefs?.lastWake.map { Date(timeIntervalSince1970: TimeInterval($0)) }
        nodesFailed = nodes == nil
        wakeRows = (nodes ?? []).map { Self.wakeRow($0, calendar: calendar, locale: locale) }
        self.providers = providers
        mediaUsage = usage
        listUsage = lists
        map = .make(wake: prefsFailed ? nil : wakeState, subscribed: nodes.map { !$0.isEmpty },
                    media: gifProvider == nil ? nil : media?.enabled, provider: gifProvider?.name, backup: backup)
        // The journal shown counts the calls too.
        if journalRead { days = withUsage(Self.group(rows, calendar: calendar)) }
    }

    /// Whether nodes may hold a copy of the contacts: also after it was
    /// turned off, until the erase reached them all, which the device that
    /// manages it tells the others (an earlier version did not). Nil when the status was not read, or while a
    /// backup is still looked for.
    static func backup(_ status: BackupStatus?) -> DataMap.Backup? {
        guard let status, !status.restorePending else { return nil }
        if status.enabled { return .held }
        if status.erase != nil { return .erasing }
        return status.isAdmin ? .notHeld : .managedElsewhere
    }

    /// "Klipy contacted 14 times · 9 searches, 0 previews, 5 items shown":
    /// every call, so the total is the sum.
    static func usageLine(name: String, searches: UInt32, previews: UInt32, shown: UInt32,
                          bundle: Bundle = .main, locale: Locale = .current) -> String {
        let total = Int(searches) + Int(previews) + Int(shown)
        return String(localized: "\(name) contacted \(total) times · \(Int(searches)) searches, \(Int(previews)) previews, \(Int(shown)) items shown",
                      bundle: bundle, locale: locale)
    }

    /// "Relay list: site contacted 3 times".
    static func relayListLine(_ contacts: UInt32, bundle: Bundle = .main, locale: Locale = .current) -> String {
        String(localized: "Relay list: site contacted \(Int(contacts)) times", bundle: bundle, locale: locale)
    }

    /// The journal's days with each provider's line of each day it was
    /// called, and that of the relay list's site. A day with calls and no
    /// entry is added, but not beyond the entries loaded while older pages
    /// remain (it comes with its page). Not under "Keys and devices".
    private func withUsage(_ days: [LogDay]) -> [LogDay] {
        guard filter == .everything else { return days }
        var days = days
        // Known providers in their order, then any other (no longer in use).
        let rank = { (id: UInt8) in self.providers.firstIndex { $0.id == id } ?? Int(id) + self.providers.count }
        for u in mediaUsage.sorted(by: { rank($0.provider) < rank($1.provider) })
        where u.searches + u.previews + u.shown > 0 {
            // The core counted on the phone's own date: the same date here.
            guard let date = GifDay.date(of: u.day, in: calendar) else { continue }
            let name = providers.first { $0.id == u.provider }?.name ?? String(localized: "Another provider")
            let line = Self.usageLine(name: name, searches: u.searches, previews: u.previews,
                                      shown: u.shown, locale: locale)
            if let i = place(date, in: &days) { days[i].media.append(line) }
        }
        // That site is counted by UTC day, which can already be tomorrow here.
        let today = calendar.startOfDay(for: now())
        var contacts: [Date: UInt32] = [:]
        for u in listUsage where u.contacts > 0 {
            guard let date = GifDay.date(of: u.day, in: calendar) else { continue }
            contacts[min(date, today), default: 0] += u.contacts
        }
        for (date, n) in contacts {
            if let i = place(date, in: &days) { days[i].relayList = Self.relayListLine(n, locale: locale) }
        }
        return days
    }

    /// Where `date` is among `days`, added if need be; nil when its page is
    /// not loaded yet.
    private func place(_ date: Date, in days: inout [LogDay]) -> Int? {
        if let i = days.firstIndex(where: { $0.date == date }) { return i }
        guard !canLoadMore || date >= (days.last?.date ?? .distantPast) else { return nil }
        let at = days.firstIndex { $0.date < date } ?? days.endIndex
        days.insert(LogDay(date: date, rows: []), at: at)
        return at
    }

    /// "3 mailboxes · messages, receipts · until Nov 13, 2025": `expiresDay`
    /// counts days since the Unix epoch.
    static func wakeRow(_ node: WakeNode, calendar: Calendar, locale: Locale) -> WakeRow {
        let day = Date(timeIntervalSince1970: TimeInterval(node.expiresDay) * 86_400)
        var utc = Calendar(identifier: .gregorian)
        utc.timeZone = TimeZone(identifier: "UTC") ?? .gmt
        // The day's own date, whatever the phone's zone: the epoch day is UTC.
        let parts = utc.dateComponents([.year, .month, .day], from: day)
        let local = calendar.date(from: parts) ?? day
        let formatter = DateFormatter()
        formatter.locale = locale
        formatter.timeZone = calendar.timeZone
        formatter.dateStyle = .medium
        formatter.timeStyle = .none
        let date = formatter.string(from: local)
        let kinds = [node.messages ? String(localized: "messages") : nil,
                     node.acks ? String(localized: "receipts") : nil].compactMap { $0 }
        let count = String(format: NSLocalizedString("%lld mailboxes", comment: ""), locale: locale,
                           Int(node.mailboxes))
        let until = String(format: NSLocalizedString("until %@", comment: ""), locale: locale, date)
        return WakeRow(id: node.node, title: node.node,
                       detail: [count, kinds.joined(separator: ", "), until].joined(separator: " · "))
    }

    func setFilter(_ filter: JournalFilter) async {
        self.filter = filter
        await reload()
    }

    func loadMore() async {
        guard canLoadMore, !loading else { return }
        await fetch(before: cursor)
    }

    private func reload() async {
        rows = []
        days = []
        cursor = nil
        canLoadMore = false
        journalRead = false
        await fetch(before: nil)
    }

    private func fetch(before: Int64?) async {
        loading = true
        defer { loading = false }
        let filter = self.filter
        guard let page = try? await core.transparencyLog(limit: Self.pageSize, before: before, securityOnly: filter == .keysAndDevices),
              filter == self.filter, before == cursor else { return }
        rows += page.map { e in
            LogRow(id: e.id, at: Date(timeIntervalSince1970: TimeInterval(e.at)), family: e.family,
                   title: LogText.title(e), glyph: LogGlyph.of(key: e.key), details: LogText.meta(e),
                   text: LogText.body(e), security: e.security)
        }
        cursor = rows.last?.id
        canLoadMore = page.count == Int(Self.pageSize)
        journalRead = true
        days = withUsage(Self.group(rows, calendar: calendar))
    }

    /// Rows (newest first) by day. Rows are ordered by id, the day groups
    /// by first appearance; a day never shows twice, even when the phone's
    /// clock went back and forth.
    static func group(_ rows: [LogRow], calendar: Calendar) -> [LogDay] {
        var order: [Date] = []
        var byDay: [Date: [LogRow]] = [:]
        for row in rows {
            let day = calendar.startOfDay(for: row.at)
            if byDay[day] == nil { order.append(day) }
            byDay[day, default: []].append(row)
        }
        return order.map { LogDay(date: $0, rows: byDay[$0] ?? []) }
    }

    /// "Today", "Yesterday", otherwise the date in full.
    func title(of day: LogDay) -> String {
        if calendar.isDateInToday(day.date) { return String(localized: "Today") }
        if calendar.isDateInYesterday(day.date) { return String(localized: "Yesterday") }
        return day.date.formatted(.dateTime.weekday(.wide).day().month(.wide))
    }

    /// Where the data is: here, the key, the nodes, the log (spec §5).
    static func dataRows(protection: String, bundle: Bundle = .main, locale: Locale = .current) -> [DataRow] {
        let enclave = protection == "secure-enclave"
        return [
            DataRow(id: "database", icon: "device", title: String(localized: "Encrypted database on this iPhone"),
                    detail: String(localized: "Your contacts and messages are kept here, encrypted with SQLCipher.")),
            DataRow(id: "key", icon: "key",
                    title: enclave ? String(localized: "Database key protected by the Secure Enclave")
                        : String(localized: "Database key protected by the keychain only"),
                    detail: enclave ? String(localized: "Wrapped by a key that never leaves this iPhone's chip.")
                        : String(localized: "Kept in the keychain, without the Secure Enclave.")),
            DataRow(id: "nodes", icon: "network",
                    title: String(localized: "Nothing in clear on the nodes"),
                    detail: String(localized: "Packets stay there at most \(MessageSheetModel.lifetimeDays) days.",
                                   bundle: bundle, locale: locale)),
            DataRow(id: "log", icon: "clock", title: String(localized: "Journal and paths"),
                    detail: String(localized: "Kept 30 days on this iPhone, never sent.")),
        ]
    }
}
