import BarkingKit
import Foundation
import Network
import Observation

/// What a tab of the media sheet shows (spec §9.2, §9.3; spec GIF §9.4).
enum MediaPickerState: Equatable {
    case loading
    /// Whole and in the provider's order, unavailable entries in their
    /// place (spec §10): no sort, no filter here.
    case results([MediaSlotInfo])
    /// "No stickers for “{query}”".
    case empty(query: String)
    case offline
    /// The provider could not be used now: unreachable, or a reply this
    /// version does not understand. Offers a retry.
    case unreachable
    /// This build has no usable key for the provider (none, or refused):
    /// no retry, it would get the same.
    case notConfigured
    /// The provider's quota.
    case rateLimited
    /// The tab's provider is not turned on: its warning, in place of the
    /// grid (spec §9.3). Nothing was asked of it.
    case consent(MediaProviderInfo)
}

extension MediaKind {
    /// The kind as the core takes it.
    var info: MediaKindInfo {
        switch self {
        case .gif: .gif
        case .sticker: .sticker
        case .clip: .clip
        case .meme: .meme
        }
    }
}

/// The media sheet: one tab per kind, opened on the last one used (kept
/// on this device, never synced). One search field for all tabs: trending
/// with an empty field, a search once typing has paused for 400 ms; a tab
/// opened with a search typed runs the same search in its kind. Each tab's
/// results stay in memory while the sheet is open (going back to a tab asks
/// nothing), never on disk; only the open tab asks the provider.
@MainActor @Observable
final class MediaPickerModel {
    /// Where the last tab is kept, in `UserDefaults`.
    static let tabKey = "media.lastTab"
    /// Most pages a tab loads (the first one included): beyond, the grid
    /// stops. Previews stay in memory while the sheet is open.
    static let maxPages = 5

    /// The open tab; each change is kept on the device. Changed by `select`.
    var tab: MediaKind {
        didSet { store.set(Int(tab.rawValue), forKey: Self.tabKey) }
    }
    /// The search field, shared by the tabs. A change waits `debounce`
    /// before searching in the open tab; a later change replaces the wait.
    var query = "" {
        didSet { if query != oldValue { scheduleSearch() } }
    }
    /// What each tab shows, for the sheet's life only.
    private(set) var states: [MediaKind: MediaPickerState] = [:]
    /// Each tab's provider, as the core names it (brand, warning).
    private(set) var providers: [MediaKind: MediaProviderInfo] = [:]
    /// The sheet should close: a media was handed to the conversation.
    private(set) var done = false
    /// "Use {provider}" was not stored: the warning stays and says so.
    private(set) var enableFailed = false

    /// The open tab's state.
    var state: MediaPickerState { states[tab] ?? .loading }
    /// The open tab's provider; nil until the core named it.
    var provider: MediaProviderInfo? { providers[tab] }

    var debounce: Duration = .milliseconds(400)
    /// How the debounce waits (tests end the wait by hand).
    var sleep: @Sendable (Duration) async throws -> Void = { try await Task.sleep(for: $0) }
    /// The phone has a network path: without one, the provider is not called.
    var isOnline: @MainActor () -> Bool = { GifNetworkPath.shared.isOnline }

    private let core: CoreService
    private let store: UserDefaults
    private let sendMedia: @MainActor (MediaInfo) async -> Bool
    private var pending: Task<Void, Never>?
    /// The text each tab's state answers (trimmed): a tab opened with
    /// another text asks again.
    private var ranFor: [MediaKind: String] = [:]
    /// The previews of the results shown in each tab, in memory only;
    /// emptied at each new request of that tab and when the sheet closes.
    private var previews: [PreviewKey: Data] = [:]
    /// The previews on the way, by tab and URL: a cell that scrolls out and
    /// back joins its request instead of starting a second one. Emptied
    /// with `previews`.
    private var inFlight: [PreviewKey: Task<Data?, Never>] = [:]
    /// The provider's next page of each tab's results, while it has one and
    /// the tab is under `maxPages`.
    private var next: [MediaKind: UInt32] = [:]
    /// The tabs whose next page is on the way: one at a time.
    private var loadingMore: Set<MediaKind> = []
    /// Each tab's latest request: an older reply arriving later is dropped
    /// (a device call cannot be cancelled). A reply for a tab left
    /// meanwhile still lands in that tab, never in the open one.
    private var generations: [MediaKind: Int] = [:]
    /// The sheet closed (`stop`): nothing more is asked of the provider,
    /// even by a task started before (a tab tapped, "Use {provider}").
    private var closed = false
    /// Preview requests at once: at most six, the others wait their turn
    /// (a fast scroll is not a burst at the provider).
    let previewSlots = PreviewSlots(limit: 6)

    private struct PreviewKey: Hashable {
        let kind: MediaKind
        let url: String
    }

    /// `send` queues the media in the conversation (true once queued).
    /// `store` keeps the last tab (the standard defaults; tests give their own).
    init(core: CoreService, store: UserDefaults = .standard,
         send: @escaping @MainActor (MediaInfo) async -> Bool) {
        self.core = core
        self.store = store
        self.sendMedia = send
        let saved = store.object(forKey: Self.tabKey) as? Int
        tab = saved.flatMap { UInt8(exactly: $0) }.flatMap(MediaKind.init(rawValue:)) ?? .gif
    }

    /// Opens `kind`'s tab: its results if it has them for the text typed,
    /// otherwise its request (the same search, or trending).
    func select(_ kind: MediaKind) async {
        guard !closed else { return }
        // The wait for the tab left is dropped: the new tab asks at once.
        pending?.cancel()
        pending = nil
        if tab != kind { tab = kind }
        await load()
    }

    /// The open tab: kept results for the current text, else a request.
    func load() async {
        let q = Self.trimmed(query)
        if ranFor[tab] == q, let s = states[tab], Self.kept(s) { return }
        await run(query)
    }

    /// "Retry": the current text again, at once.
    func retry() async {
        pending?.cancel()
        await run(query)
    }

    /// The end of the open tab's grid was reached: the provider's next page
    /// for the same text, after the results. Nothing is asked without one,
    /// past `maxPages`, offline, or while one is on the way; a newer request
    /// of the tab drops it. A failure keeps the results and the page, which
    /// the next scroll asks again; the provider turned off shows its warning.
    func loadMore() async {
        let kind = tab
        guard !closed, !done, case .results = states[kind], let number = next[kind],
              !loadingMore.contains(kind), isOnline() else { return }
        let mine = generation(kind)
        let q = ranFor[kind] ?? ""
        loadingMore.insert(kind)
        let result: Result<MediaPageInfo, Error>
        do {
            result = .success(q.isEmpty
                ? try await core.mediaTrending(kind: kind.info, page: number)
                : try await core.mediaSearch(kind: kind.info, q, page: number))
        } catch {
            result = .failure(error)
        }
        guard mine == generation(kind) else { return }
        loadingMore.remove(kind)
        switch result {
        case .success(let page):
            guard case .results(let slots) = states[kind] else { return }
            states[kind] = .results(slots + page.slots)
            next[kind] = Self.following(page.next, after: number)
        case .failure(let error):
            if case BarkingError.Media(kind: .notEnabled, _) = error { askConsent(kind) }
        }
    }

    /// The page to ask after page `number`: the provider's next one, if it
    /// moves forward and stays within `maxPages`.
    private static func following(_ next: UInt32?, after number: UInt32) -> UInt32? {
        guard let next, next > number, next <= UInt32(maxPages) else { return nil }
        return next
    }

    /// The entry at `index` of the open tab, if it can be chosen: an
    /// unavailable one keeps its place but cannot.
    func result(at index: Int) -> MediaResultInfo? {
        guard case .results(let slots) = state, slots.indices.contains(index),
              case .item(let result) = slots[index] else { return nil }
        return result
    }

    /// "Use {provider}" in the open tab's warning: the core records the
    /// warning version shown. Every tab this provider serves then shows its
    /// grid; the open one asks at once, unless it already did (another tab
    /// opened meanwhile asked for itself). The sheet closed meanwhile:
    /// nothing is asked.
    func enable() async {
        guard !closed, case .consent(let provider) = state else { return }
        do {
            try await core.enableMediaProvider(provider.id, warningVersion: provider.warningVersion)
        } catch {
            enableFailed = true
            return
        }
        enableFailed = false
        guard !closed else { return }
        for (kind, s) in states {
            if case .consent(let p) = s, p.id == provider.id {
                states[kind] = nil
                ranFor[kind] = nil
            }
        }
        await load()
    }

    /// Stops a search still waiting and forgets the previews (the sheet
    /// closes).
    func stop() {
        closed = true
        pending?.cancel()
        pending = nil
        for kind in MediaKind.allCases { generations[kind, default: 0] += 1 }
        previews = [:]
        inFlight = [:]
    }

    /// A result's preview, fetched by the core (spec GIF §6.2): consent is
    /// checked right before the request and the request is counted in
    /// Transparency. One request per URL and page: a call while the same
    /// URL is on the way waits for it. A cell gone before its request
    /// started sends nothing; one gone during it lets the request finish
    /// (a device call cannot be cancelled) and the preview is kept for the
    /// page. Nil if it failed, or if the cell or the results it belongs to
    /// went meanwhile. The provider turned off meanwhile: the tab shows its
    /// warning. At most six requests at once (`previewSlots`): a cell gone
    /// while waiting for its turn sends nothing and gives its turn up.
    func preview(_ url: String, kind: MediaKind) async -> Data? {
        let key = PreviewKey(kind: kind, url: url)
        if let d = previews[key] { return d }
        guard !closed, !done, !Task.isCancelled else { return nil }
        if inFlight[key] == nil {
            let mine = generation(kind)
            guard await previewSlots.acquire() else { return nil }
            // Things moved while it waited: give the turn back, then look
            // again (a new page, a preview kept or on the way, the sheet
            // closed, the cell gone).
            guard mine == generation(kind), !closed, !done, !Task.isCancelled, previews[key] == nil, inFlight[key] == nil else {
                previewSlots.release()
                return Task.isCancelled ? nil : await preview(url, kind: kind)
            }
            start(key)
        }
        guard let request = inFlight[key] else { return previews[key] }
        let d = await request.value
        return Task.isCancelled ? nil : d
    }

    private func generation(_ kind: MediaKind) -> Int { generations[kind, default: 0] }

    /// Starts the request of `key`, holding a turn of `previewSlots` that
    /// it gives back once the core answered.
    private func start(_ key: PreviewKey) {
        let mine = generation(key.kind)
        let core = core
        let slots = previewSlots
        inFlight[key] = Task<Data?, Never> { [weak self] in
            let result: Result<Data, Error>
            do {
                result = .success(try await core.mediaPreview(kind: key.kind.info, url: key.url))
            } catch {
                result = .failure(error)
            }
            slots.release()
            return self?.finish(key, result, generation: mine)
        }
    }

    /// Keeps a preview of the page still shown; a failure may be retried
    /// when the cell comes back.
    private func finish(_ key: PreviewKey, _ result: Result<Data, Error>, generation mine: Int) -> Data? {
        guard mine == generation(key.kind) else { return nil }
        inFlight[key] = nil
        switch result {
        case .success(let d):
            previews[key] = d
            return d
        case .failure(let error):
            if case BarkingError.Media(kind: .notEnabled, _) = error { askConsent(key.kind) }
            return nil
        }
    }

    /// The tab's provider was turned off meanwhile: its warning, and the
    /// tab's requests and previews are dropped.
    private func askConsent(_ kind: MediaKind) {
        newPage(kind)
        ranFor[kind] = nil
        states[kind] = providers[kind].map(MediaPickerState.consent) ?? .unreachable
    }

    /// Hands the media to the conversation, then closes; the conversation
    /// says if it was not sent.
    func send(_ result: MediaResultInfo) async {
        guard !done else { return }
        stop()
        _ = await sendMedia(result.media)
        done = true
    }

    private func scheduleSearch() {
        pending?.cancel()
        let wait = debounce
        let sleep = sleep
        pending = Task { [weak self] in
            do { try await sleep(wait) } catch { return }
            guard !Task.isCancelled, let self else { return }
            await self.run(self.query)
        }
    }

    /// A new request for `kind`: the replies and previews of the last one
    /// are dropped.
    private func newPage(_ kind: MediaKind) {
        generations[kind, default: 0] += 1
        next[kind] = nil
        loadingMore.remove(kind)
        previews = previews.filter { $0.key.kind != kind }
        inFlight = inFlight.filter { $0.key.kind != kind }
    }

    /// One request for `text` in the open tab (trending when blank); its
    /// reply lands in that tab, if no later request of it started. The
    /// tab's provider off: its warning, and nothing is asked.
    func run(_ text: String) async {
        guard !closed else { return }
        let kind = tab
        newPage(kind)
        let mine = generation(kind)
        let q = Self.trimmed(text)
        ranFor[kind] = q
        guard let provider = await provider(of: kind) else {
            guard mine == generation(kind) else { return }
            states[kind] = .unreachable
            return
        }
        if await isOff(provider) {
            guard mine == generation(kind) else { return }
            states[kind] = .consent(provider)
            return
        }
        guard mine == generation(kind) else { return }
        guard isOnline() else {
            states[kind] = .offline
            return
        }
        states[kind] = .loading
        do {
            let page = q.isEmpty
                ? try await core.mediaTrending(kind: kind.info, page: 1)
                : try await core.mediaSearch(kind: kind.info, q, page: 1)
            guard mine == generation(kind) else { return }
            states[kind] = page.slots.isEmpty ? .empty(query: q) : .results(page.slots)
            next[kind] = Self.following(page.next, after: 1)
        } catch {
            guard mine == generation(kind) else { return }
            if case BarkingError.Media(kind: .notEnabled, _) = error {
                askConsent(kind)
                return
            }
            states[kind] = Self.state(for: error)
        }
    }

    /// The provider of `kind`, asked once per sheet.
    private func provider(of kind: MediaKind) async -> MediaProviderInfo? {
        if let p = providers[kind] { return p }
        guard let p = try? await core.mediaProvider(for: kind.info) else { return nil }
        providers[kind] = p
        return p
    }

    /// Known to be off: the settings carry the consent of the provider of
    /// GIFs. For another provider, or settings not read, the request goes
    /// and the core, which checks every request, answers `notEnabled`.
    private func isOff(_ provider: MediaProviderInfo) async -> Bool {
        guard let gifs = await self.provider(of: .gif), gifs.id == provider.id,
              let settings = try? await core.mediaSettings() else { return false }
        return !settings.enabled
    }

    private static func trimmed(_ text: String) -> String { text.trimmingCharacters(in: .whitespacesAndNewlines) }

    /// A state worth keeping when the tab opens again: an answer, or one
    /// on the way; not a failure or a warning (those ask again).
    private static func kept(_ s: MediaPickerState) -> Bool {
        switch s {
        case .results, .empty, .loading: true
        default: false
        }
    }

    static func state(for error: Error) -> MediaPickerState {
        guard case BarkingError.Media(let kind, _) = error else { return .unreachable }
        switch kind {
        case .offline: return .offline
        case .rateLimited: return .rateLimited
        case .notConfigured: return .notConfigured
        case .notEnabled, .unreachable, .notFound, .tooLarge, .malformed, .unsupported: return .unreachable
        }
    }
}

/// At most `limit` holders at once; the others wait in line, first come
/// first served. A waiter whose task is cancelled leaves the line without
/// ever holding a turn, so no turn is lost.
@MainActor
final class PreviewSlots {
    let limit: Int
    /// Turns held now.
    private(set) var running = 0
    private var line: [(id: Int, go: CheckedContinuation<Bool, Never>)] = []
    private var lastID = 0

    /// Waiters in line.
    var waiting: Int { line.count }

    init(limit: Int) {
        self.limit = limit
    }

    /// True once a turn is held, to `release` after use; false if the task
    /// was cancelled first (nothing to release then).
    func acquire() async -> Bool {
        if Task.isCancelled { return false }
        if running < limit {
            running += 1
            return true
        }
        lastID += 1
        let id = lastID
        return await withTaskCancellationHandler {
            await withCheckedContinuation { go in line.append((id, go)) }
        } onCancel: {
            Task { @MainActor in self.leave(id) }
        }
    }

    /// Gives a turn back: to the first waiter, if any.
    func release() {
        if line.isEmpty {
            running = max(0, running - 1)
        } else {
            line.removeFirst().go.resume(returning: true)
        }
    }

    private func leave(_ id: Int) {
        guard let i = line.firstIndex(where: { $0.id == id }) else { return }
        line.remove(at: i).go.resume(returning: false)
    }
}

/// Whether the phone has a network path at all, and whether it is in Low
/// Data Mode, watched for the app's life (started at launch). Until the
/// first update: online (the picker tries, the core says if it fails), but
/// constrained, so no GIF loads on its own before the path is known.
final class GifNetworkPath: @unchecked Sendable {
    static let shared = GifNetworkPath()
    /// Posted on the main queue when the path changed.
    static let changed = Notification.Name("barking.gif.pathChanged")
    private let monitor = NWPathMonitor()
    private let lock = NSLock()
    private var satisfied = true
    private var known = false
    private var constrained = false

    private init() {
        monitor.pathUpdateHandler = { [weak self] path in
            guard let self else { return }
            self.lock.withLock {
                self.satisfied = path.status == .satisfied
                self.constrained = path.isConstrained
                self.known = true
            }
            DispatchQueue.main.async { NotificationCenter.default.post(name: Self.changed, object: nil) }
        }
        monitor.start(queue: DispatchQueue(label: "barking.gif.path"))
    }

    /// Starts watching, so the path is known by the time a GIF shows.
    static func start() { _ = shared }

    var isOnline: Bool { lock.withLock { satisfied } }
    /// Low Data Mode (`NWPath.isConstrained`): no GIF loads on its own.
    var isConstrained: Bool { lock.withLock { Self.isConstrained(known: known, constrained: constrained) } }

    /// A path not known yet counts as constrained: never fail open.
    static func isConstrained(known: Bool, constrained: Bool) -> Bool { !known || constrained }
}
