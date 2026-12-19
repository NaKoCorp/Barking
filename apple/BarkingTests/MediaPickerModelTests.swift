import AVFoundation
import XCTest
@testable import Barking
@testable import BarkingKit

/// The media sheet (spec §9.2, §9.3; spec GIF §9.4): one tab per kind,
/// the last one remembered on the device, one search field shared by the
/// tabs, results kept while the sheet is open, only the open tab asking.
@MainActor
final class MediaPickerModelTests: XCTestCase {
    /// A store of its own per test: the remembered tab starts unset.
    private func freshStore() -> UserDefaults {
        let name = "MediaPickerModelTests.\(UUID().uuidString)"
        let store = UserDefaults(suiteName: name)!
        store.removePersistentDomain(forName: name)
        return store
    }

    /// GIFs on unless `enabled` is false.
    private func model(_ d: FakeDevice, online: Bool = true, enabled: Bool = true, store: UserDefaults? = nil,
                       send: @escaping @MainActor (MediaInfo) async -> Bool = { _ in true }) -> MediaPickerModel {
        d.gifSettingsInfo.enabled = enabled
        let m = MediaPickerModel(core: CoreService(device: d, runner: DirectRunner()), store: store ?? freshStore(),
                                 send: send)
        m.isOnline = { online }
        return m
    }

    private func result(_ id: String, kind: UInt8 = 1) -> MediaResultInfo {
        MediaResultInfo(media: MediaInfo(kind: kind, provider: 1, id: id, width: 480, height: 270), title: id, tags: [],
                      format: .mp4, previewUrl: "https://static.klipy.com/\(id).mp4", previewFormat: .mp4)
    }

    private func page(_ ids: String...) -> MediaPageInfo {
        MediaPageInfo(slots: ids.map { MediaSlotInfo.item(result($0)) }, next: nil)
    }

    /// Polls until `condition` holds (calls run on a detached task).
    private func eventually(_ condition: @MainActor () -> Bool, timeout: TimeInterval = 2) async {
        let end = Date().addingTimeInterval(timeout)
        while !condition(), Date() < end { try? await Task.sleep(for: .milliseconds(10)) }
    }

    // MARK: Tabs

    func testFirstOpenIsGifs() {
        let m = model(FakeDevice())
        XCTAssertEqual(m.tab, .gif)
    }

    /// The last tab opened, kept on the device (not synced).
    func testLastTabIsRemembered() async {
        let store = freshStore()
        let d = FakeDevice()
        let first = model(d, store: store)
        await first.select(.sticker)
        XCTAssertEqual(store.integer(forKey: "media.lastTab"), Int(MediaKind.sticker.rawValue))
        let again = model(d, store: store)
        XCTAssertEqual(again.tab, .sticker)
    }

    /// A search typed, then another tab: the same search in that kind,
    /// at once, and the wait for the first tab is dropped.
    func testSwitchingTabRunsTheSameQuery() async {
        let d = FakeDevice()
        let m = model(d)
        let gate = SleepGate()
        m.sleep = { try await gate.sleep($0) }
        await m.load()
        m.query = "chat"
        await gate.waitForSleepers(1)
        await m.select(.sticker)
        await gate.release()
        try? await Task.sleep(for: .milliseconds(50))
        let searches = d.mediaCalls.filter { $0.query != nil }
        XCTAssertEqual(searches, [FakeDevice.MediaCall(kind: .sticker, query: "chat", page: 1)])
    }

    /// Results are kept while the sheet is open: back on a tab, no request.
    func testReturningToATabDoesNotRefetch() async {
        let d = FakeDevice()
        d.mediaPages = [.gif: page("g-1"), .sticker: page("s-1")]
        let m = model(d)
        await m.load()
        await m.select(.sticker)
        await m.select(.gif)
        XCTAssertEqual(d.mediaCalls.map(\.kind), [.gif, .sticker])
        XCTAssertEqual(m.state, .results(page("g-1").slots))
        XCTAssertEqual(m.states[.sticker], .results(page("s-1").slots))
    }

    /// A reply for a tab left meanwhile lands in that tab, never in the
    /// one open now.
    func testLateResultOfLeftTabIsIgnored() async {
        let d = FakeDevice()
        d.mediaPages = [.gif: page("g-1"), .meme: page("m-1")]
        d.mediaDelays = [.gif: 0.3]
        let m = model(d)
        let gifs = Task { await m.load() }
        await eventually { d.mediaCalls.count == 1 }
        await m.select(.meme)
        XCTAssertEqual(m.states[.meme], .results(page("m-1").slots))
        await gifs.value
        XCTAssertEqual(m.tab, .meme)
        XCTAssertEqual(m.state, .results(page("m-1").slots))
        XCTAssertEqual(m.states[.gif], .results(page("g-1").slots))
    }

    /// On opening, one trending request, for the open tab only.
    func testOnlyTheOpenTabFetches() async {
        let d = FakeDevice()
        let m = model(d)
        await m.load()
        XCTAssertEqual(d.mediaCalls, [FakeDevice.MediaCall(kind: .gif, query: nil, page: 1)])
    }

    /// An entry the provider gave but that cannot be shown keeps its
    /// place (spec §10) and cannot be chosen.
    func testUnavailableSlotIsNotSelectable() async {
        let d = FakeDevice()
        let slots: [MediaSlotInfo] = [.unavailable(width: 0, height: 0), .item(result("ok-1"))]
        d.gifPage = MediaPageInfo(slots: slots, next: nil)
        let m = model(d)
        await m.load()
        XCTAssertEqual(m.state, .results(slots))
        XCTAssertNil(m.result(at: 0))
        XCTAssertEqual(m.result(at: 1), result("ok-1"))
        XCTAssertNil(m.result(at: 2))
    }

    /// The tab's provider is off: its warning in the tab, nothing asked.
    func testProviderNotEnabledShowsWarningInTab() async {
        let d = FakeDevice()
        let m = model(d, enabled: false)
        await m.load()
        XCTAssertEqual(m.state, .consent(d.gifProviderInfo))
        XCTAssertEqual(d.mediaCalls, [])
        XCTAssertFalse(m.done)
    }

    /// "Use Klipy" turns the provider on: the tab shows its grid, and so
    /// does every other tab it serves.
    func testUseProviderShowsTheGridInEveryTab() async {
        let d = FakeDevice()
        d.mediaPages = [.gif: page("g-1"), .clip: page("c-1")]
        let m = model(d, enabled: false)
        await m.load()
        await m.select(.clip)
        XCTAssertEqual(m.state, .consent(d.gifProviderInfo))
        await m.enable()
        XCTAssertEqual(d.gifEnabled.map(\.provider), [1])
        XCTAssertEqual(m.state, .results(page("c-1").slots))
        await m.select(.gif)
        XCTAssertEqual(m.state, .results(page("g-1").slots))
    }

    /// Not stored: the warning stays, and says so.
    func testUseProviderNotStoredKeepsTheWarning() async {
        let d = FakeDevice()
        d.gifError = BarkingError.Storage(detail: "disk")
        let m = model(d, enabled: false)
        await m.load()
        await m.enable()
        XCTAssertEqual(m.state, .consent(d.gifProviderInfo))
        XCTAssertTrue(m.enableFailed)
        XCTAssertEqual(d.mediaCalls, [])
    }

    /// The sheet closed: a tab chosen afterwards (the segmented control's
    /// task, late) asks nothing (spec §9.2: only the open tab asks).
    func testClosedSheetAsksNothing() async {
        let d = FakeDevice()
        let m = model(d)
        m.stop()
        await m.select(.sticker)
        await m.load()
        await m.retry()
        XCTAssertEqual(d.mediaCalls, [])
    }

    /// "Use Klipy" still on the way when another tab opens: that tab asks
    /// once, and the tab left asks nothing.
    func testEnableThenTabSwitchAsksOnce() async {
        let d = FakeDevice()
        d.enableDelay = 0.3
        d.mediaPages = [.sticker: page("s-1")]
        let m = model(d, enabled: false)
        await m.load()
        let enabling = Task { await m.enable() }
        await eventually { d.gifEnabled.count == 1 }
        await m.select(.sticker)
        await enabling.value
        XCTAssertEqual(d.mediaCalls, [FakeDevice.MediaCall(kind: .sticker, query: nil, page: 1)])
        XCTAssertEqual(m.state, .results(page("s-1").slots))
    }

    /// "Use Klipy" answered after the sheet closed: nothing is asked.
    func testEnableAfterCloseAsksNothing() async {
        let d = FakeDevice()
        d.enableDelay = 0.3
        let m = model(d, enabled: false)
        await m.load()
        let enabling = Task { await m.enable() }
        await eventually { d.gifEnabled.count == 1 }
        m.stop()
        await enabling.value
        XCTAssertEqual(d.mediaCalls, [])
    }

    // MARK: Search

    /// Three keystrokes within the wait give one search, for the last text.
    func testDebounce400ms() async {
        let d = FakeDevice()
        d.gifPage = MediaPageInfo(slots: [result("cat-1")].map(MediaSlotInfo.item), next: nil)
        let m = model(d)
        let gate = SleepGate()
        m.sleep = { try await gate.sleep($0) }
        m.query = "c"
        await gate.waitForSleepers(1)
        m.query = "ca"
        await gate.waitForSleepers(2)
        m.query = "cat"
        await gate.waitForSleepers(3)
        await gate.release()
        await eventually { m.state == .results([.item(self.result("cat-1"))]) }
        XCTAssertEqual(d.gifSearches, ["cat"])
        let waits = await gate.durations
        XCTAssertEqual(waits, [.milliseconds(400), .milliseconds(400), .milliseconds(400)])
    }

    func testErrorStates() async {
        let d = FakeDevice()
        let m = model(d)
        d.gifSearchError = BarkingError.Media(kind: .offline, retryAfterSecs: 0)
        await m.run("cat")
        XCTAssertEqual(m.state, .offline)
        d.gifSearchError = BarkingError.Media(kind: .rateLimited, retryAfterSecs: 60)
        await m.run("cat")
        XCTAssertEqual(m.state, .rateLimited)
        d.gifSearchError = BarkingError.Media(kind: .unreachable, retryAfterSecs: 0)
        await m.run("cat")
        XCTAssertEqual(m.state, .unreachable)
        // A reply not understood: Klipy can't be used now, a retry may help.
        d.gifSearchError = BarkingError.Media(kind: .malformed, retryAfterSecs: 0)
        await m.run("cat")
        XCTAssertEqual(m.state, .unreachable)
        // No key in this build, or the key refused: no retry, it would get
        // the same.
        d.gifSearchError = BarkingError.Media(kind: .notConfigured, retryAfterSecs: 0)
        await m.run("cat")
        XCTAssertEqual(m.state, .notConfigured)
        d.gifSearchError = nil
        d.gifPage = MediaPageInfo(slots: [], next: nil)
        await m.run("cat")
        XCTAssertEqual(m.state, .empty(query: "cat"))
        XCTAssertFalse(m.done)
    }

    /// Offline per the phone: nothing is asked of the core.
    func testOfflineMakesNoCall() async {
        let d = FakeDevice()
        let m = model(d, online: false)
        await m.load()
        XCTAssertEqual(m.state, .offline)
        XCTAssertEqual(d.gifTrendingCalls, 0)
        XCTAssertEqual(d.gifSearches, [])
    }

    /// Turned off meanwhile (another device, Settings): the core refuses,
    /// and the tab shows the warning; the sheet stays.
    func testNotEnabledReplyShowsWarningInTab() async {
        let d = FakeDevice()
        d.gifSearchError = BarkingError.Media(kind: .notEnabled, retryAfterSecs: 0)
        let m = model(d)
        await m.load()
        XCTAssertEqual(m.state, .consent(d.gifProviderInfo))
        XCTAssertFalse(m.done)
    }

    /// Kept whole and in the order the provider gave: no sort, no filter.
    func testResultsKeepProviderOrder() async {
        let d = FakeDevice()
        let order = [result("zebra-3"), result("apple-1"), result("mango-2"), result("apple-1b")]
        d.gifPage = MediaPageInfo(slots: order.map(MediaSlotInfo.item), next: 2)
        let m = model(d)
        await m.run("fruit")
        XCTAssertEqual(m.state, .results(order.map(MediaSlotInfo.item)))
    }

    // MARK: Pages

    private func page(_ ids: [String], next: UInt32?) -> MediaPageInfo {
        MediaPageInfo(slots: ids.map { MediaSlotInfo.item(result($0)) }, next: next)
    }

    /// The end of the grid reached: the provider's next page, for the same
    /// text, after the results; none once the provider has no more.
    func testEndOfGridLoadsTheNextPage() async {
        let d = FakeDevice()
        d.mediaPagesByNumber = [1: page(["a-1", "a-2"], next: 2), 2: page(["a-3"], next: nil)]
        let m = model(d)
        await m.run("cat")
        await m.loadMore()
        XCTAssertEqual(m.state, .results(page(["a-1", "a-2", "a-3"], next: nil).slots))
        await m.loadMore()
        XCTAssertEqual(d.mediaCalls, [
            FakeDevice.MediaCall(kind: .gif, query: "cat", page: 1),
            FakeDevice.MediaCall(kind: .gif, query: "cat", page: 2),
        ])
    }

    /// Trending goes on as trending.
    func testTrendingLoadsItsNextPage() async {
        let d = FakeDevice()
        d.mediaPagesByNumber = [1: page(["t-1"], next: 2), 2: page(["t-2"], next: 3)]
        let m = model(d)
        await m.load()
        await m.loadMore()
        XCTAssertEqual(d.mediaCalls.last, FakeDevice.MediaCall(kind: .gif, query: nil, page: 2))
        XCTAssertEqual(m.state, .results(page(["t-1", "t-2"], next: nil).slots))
    }

    /// One next page at a time: a second call while one is on the way asks
    /// nothing.
    func testOneNextPageAtATime() async {
        let d = FakeDevice()
        d.mediaPagesByNumber = [1: page(["a-1"], next: 2), 2: page(["a-2"], next: 3)]
        d.mediaPageDelays = [2: 0.2]
        let m = model(d)
        await m.run("cat")
        let first = Task { await m.loadMore() }
        await eventually { d.mediaCalls.count == 2 }
        await m.loadMore()
        await first.value
        XCTAssertEqual(d.mediaCalls.map(\.page), [1, 2])
        XCTAssertEqual(m.state, .results(page(["a-1", "a-2"], next: nil).slots))
    }

    /// A next page that fails keeps the results; the next scroll asks again.
    func testFailedNextPageKeepsTheResults() async {
        let d = FakeDevice()
        d.mediaPagesByNumber = [1: page(["a-1"], next: 2), 2: page(["a-2"], next: nil)]
        d.mediaPageErrors = [2: BarkingError.Media(kind: .unreachable, retryAfterSecs: 0)]
        let m = model(d)
        await m.run("cat")
        await m.loadMore()
        XCTAssertEqual(m.state, .results(page(["a-1"], next: nil).slots))
        d.mediaPageErrors = [:]
        await m.loadMore()
        XCTAssertEqual(m.state, .results(page(["a-1", "a-2"], next: nil).slots))
    }

    /// A next page arriving after a new search is dropped.
    func testLateNextPageOfAnOldSearchIsDropped() async {
        let d = FakeDevice()
        d.mediaPagesByNumber = [1: page(["a-1"], next: 2), 2: page(["old-2"], next: nil)]
        d.mediaPageDelays = [2: 0.3]
        let m = model(d)
        await m.run("cat")
        let late = Task { await m.loadMore() }
        await eventually { d.mediaCalls.count == 2 }
        d.mediaPagesByNumber[1] = page(["b-1"], next: nil)
        await m.run("dog")
        await late.value
        XCTAssertEqual(m.state, .results(page(["b-1"], next: nil).slots))
    }

    /// Offline, or the provider turned off meanwhile: nothing is asked,
    /// or its warning shows.
    func testNextPageOfflineOrTurnedOff() async {
        let d = FakeDevice()
        d.mediaPagesByNumber = [1: page(["a-1"], next: 2)]
        var online = true
        let m = model(d)
        m.isOnline = { online }
        await m.run("cat")
        online = false
        await m.loadMore()
        XCTAssertEqual(d.mediaCalls.count, 1)
        online = true
        d.mediaPageErrors = [2: BarkingError.Media(kind: .notEnabled, retryAfterSecs: 0)]
        await m.loadMore()
        guard case .consent = m.state else { return XCTFail("\(m.state)") }
    }

    /// At most `maxPages` pages: the grid stops there.
    func testNextPagesStopAtTheCap() async {
        let d = FakeDevice()
        for n in UInt32(1)...10 { d.mediaPagesByNumber[n] = page(["p-\(n)"], next: n + 1) }
        let m = model(d)
        await m.run("cat")
        for _ in 0..<10 { await m.loadMore() }
        XCTAssertEqual(d.mediaCalls.count, MediaPickerModel.maxPages)
        XCTAssertEqual(d.mediaCalls.last?.page, UInt32(MediaPickerModel.maxPages))
    }

    /// A provider that names a page already loaded as the next one is not
    /// followed.
    func testNextPageMustMoveForward() async {
        let d = FakeDevice()
        d.mediaPagesByNumber = [1: page(["a-1"], next: 2), 2: page(["a-2"], next: 2)]
        let m = model(d)
        await m.run("cat")
        await m.loadMore()
        await m.loadMore()
        XCTAssertEqual(d.mediaCalls.map(\.page), [1, 2])
    }

    /// Trending first, with an empty field; a blank query is trending again.
    func testTrendingFirstAndForBlankQuery() async {
        let d = FakeDevice()
        d.gifPage = MediaPageInfo(slots: [result("hi-1")].map(MediaSlotInfo.item), next: nil)
        let m = model(d)
        await m.load()
        XCTAssertEqual(d.gifTrendingCalls, 1)
        await m.run("  ")
        XCTAssertEqual(d.gifTrendingCalls, 2)
        XCTAssertEqual(d.gifSearches, [])
    }

    /// Retry runs the current text again.
    func testRetryRunsTheQueryAgain() async {
        let d = FakeDevice()
        d.gifSearchError = BarkingError.Media(kind: .unreachable, retryAfterSecs: 0)
        let m = model(d)
        let gate = SleepGate()
        m.sleep = { try await gate.sleep($0) }
        m.query = "owl"
        await gate.waitForSleepers(1)
        await gate.release()
        await eventually { m.state == .unreachable }
        d.gifSearchError = nil
        d.gifPage = MediaPageInfo(slots: [result("owl-1")].map(MediaSlotInfo.item), next: nil)
        await m.retry()
        XCTAssertEqual(m.state, .results([.item(result("owl-1"))]))
        XCTAssertEqual(d.gifSearches, ["owl", "owl"])
    }

    /// Sending hands the media to the conversation, then the sheet closes.
    func testSendHandsTheGifOnAndCloses() async {
        let d = FakeDevice()
        var sent: [MediaInfo] = []
        let m = model(d) { sent.append($0); return true }
        await m.send(result("wave-9"))
        XCTAssertEqual(sent, [result("wave-9").media])
        XCTAssertTrue(m.done)
    }

    // MARK: Previews

    /// A preview comes from the core (consent, hosts and count are its
    /// job), once per URL while the page is shown.
    func testPreviewThroughTheCoreOncePerPage() async {
        let d = FakeDevice()
        let m = model(d)
        let url = "https://static.klipy.com/a.mp4"
        let first = await m.preview(url, kind: .gif)
        let again = await m.preview(url, kind: .gif)
        XCTAssertEqual(first, Data("MP4".utf8))
        XCTAssertEqual(again, first)
        XCTAssertEqual(d.gifPreviews, [url])
        // A new request: the previews of the old page are not kept.
        await m.run("cat")
        _ = await m.preview(url, kind: .gif)
        XCTAssertEqual(d.gifPreviews, [url, url])
    }

    /// Turned off while the sheet is open: the core refuses the preview
    /// and the tab shows the warning; no further preview is asked.
    func testPreviewRefusedShowsWarningInTab() async {
        let d = FakeDevice()
        let m = model(d)
        await m.load()
        d.gifPreviewError = BarkingError.Media(kind: .notEnabled, retryAfterSecs: 0)
        let got = await m.preview("https://static.klipy.com/a.mp4", kind: .gif)
        XCTAssertNil(got)
        XCTAssertEqual(m.state, .consent(d.gifProviderInfo))
        XCTAssertFalse(m.done)
    }

    /// A cell gone before its preview started sends nothing.
    func testCancelledBeforeStartSendsNothing() async {
        let d = FakeDevice()
        let m = model(d)
        let url = "https://static.klipy.com/a.mp4"
        let t = Task { await m.preview(url, kind: .gif) }
        t.cancel()
        let got = await t.value
        XCTAssertNil(got)
        XCTAssertEqual(d.gifPreviews, [])
    }

    /// A cell that scrolls out and back while its preview is on the way
    /// joins that request: one call to the provider, not two.
    func testPreviewInFlightIsShared() async {
        let d = FakeDevice()
        d.gifPreviewDelay = 0.3
        let m = model(d)
        let url = "https://static.klipy.com/a.mp4"
        let first = Task { await m.preview(url, kind: .gif) }
        await eventually { d.gifPreviews.count == 1 }
        // The first cell leaves; its request keeps going in the core.
        first.cancel()
        let again = await m.preview(url, kind: .gif)
        XCTAssertEqual(again, Data("MP4".utf8))
        XCTAssertEqual(d.gifPreviews, [url])
        // Done and kept for this page: scrolling back again sends nothing.
        _ = await m.preview(url, kind: .gif)
        XCTAssertEqual(d.gifPreviews, [url])
    }

    /// Six turns at most; a cancelled waiter leaves the line without taking
    /// a turn, and every turn comes back.
    func testPreviewSlotsHoldSixAndSkipCancelledWaiters() async {
        let slots = PreviewSlots(limit: 6)
        for _ in 0..<6 {
            let held = await slots.acquire()
            XCTAssertTrue(held)
        }
        XCTAssertEqual(slots.running, 6)
        let queued = Task { await slots.acquire() }
        await eventually { slots.waiting == 1 }
        let gone = Task { await slots.acquire() }
        await eventually { slots.waiting == 2 }
        gone.cancel()
        let goneHeld = await gone.value
        XCTAssertFalse(goneHeld)
        XCTAssertEqual(slots.waiting, 1)
        slots.release()
        let queuedHeld = await queued.value
        XCTAssertTrue(queuedHeld)
        XCTAssertEqual(slots.running, 6)
        for _ in 0..<6 { slots.release() }
        XCTAssertEqual(slots.running, 0)
        // Already cancelled: no turn taken.
        let late = Task { await slots.acquire() }
        late.cancel()
        let lateHeld = await late.value
        XCTAssertFalse(lateHeld)
        XCTAssertEqual(slots.running, 0)
    }

    /// A fast scroll: at most six previews on the way at once, the rest in
    /// line; cells gone while in line send nothing, and no turn is lost.
    func testAtMostSixPreviewsAtOnce() async {
        let d = FakeDevice()
        d.gifPreviewDelay = 0.3
        let m = model(d)
        let urls = (0..<9).map { "https://static.klipy.com/p\($0).mp4" }
        var cells: [Task<Data?, Never>] = []
        for (i, url) in urls.enumerated() {
            cells.append(Task { await m.preview(url, kind: .gif) })
            await eventually { m.previewSlots.running + m.previewSlots.waiting == i + 1 }
        }
        XCTAssertEqual(m.previewSlots.running, 6)
        XCTAssertEqual(m.previewSlots.waiting, 3)
        cells[7].cancel()
        cells[8].cancel()
        var got: [Data?] = []
        for cell in cells { got.append(await cell.value) }
        XCTAssertEqual(got.prefix(7).filter { $0 == Data("MP4".utf8) }.count, 7)
        XCTAssertNil(got[7])
        XCTAssertNil(got[8])
        XCTAssertEqual(Set(d.gifPreviews), Set(urls.prefix(7)))
        XCTAssertLessThanOrEqual(d.maxPreviewsAtOnce, 6)
        XCTAssertEqual(m.previewSlots.running, 0)
        XCTAssertEqual(m.previewSlots.waiting, 0)
        // Every call carried the phone's UTC offset.
        XCTAssertEqual(Set(d.gifOffsets), [GifDay.utcOffset()])
    }

    /// A new page forgets requests on the way too: the old reply is dropped
    /// and the URL is fetched again for the new page.
    func testNewPageForgetsPreviewsInFlight() async {
        let d = FakeDevice()
        d.gifPreviewDelay = 0.2
        let m = model(d)
        let url = "https://static.klipy.com/a.mp4"
        let old = Task { await m.preview(url, kind: .gif) }
        await eventually { d.gifPreviews.count == 1 }
        await m.run("cat")
        let stale = await old.value
        XCTAssertNil(stale)
        _ = await m.preview(url, kind: .gif)
        XCTAssertEqual(d.gifPreviews, [url, url])
    }

    // MARK: Player

    /// An MP4 held in memory plays without a file: its video track loads.
    func testPlayerAssetFromMemoryLoadsTracks() async throws {
        let data = try await TinyMP4.make()
        let source = MediaMemoryAsset(data: data)
        let tracks = try await source.asset.loadTracks(withMediaType: .video)
        XCTAssertEqual(tracks.count, 1)
        let duration = try await source.asset.load(.duration)
        XCTAssertGreaterThan(duration.seconds, 0)
    }

    /// In a window: the layer gets a frame; playing, time runs; still, it
    /// holds at the start (Reduce Motion, autoplay off).
    func testPlayerShowsAFramePlayingOrStill() async throws {
        let data = try await TinyMP4.make()
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 128, height: 128))
        window.isHidden = false
        for playing in [true, false] {
            let view = PlayerUIView(frame: window.bounds)
            window.addSubview(view)
            view.show(data, playing: playing)
            let layer = try XCTUnwrap(view.layer as? AVPlayerLayer)
            let end = Date().addingTimeInterval(5)
            while !layer.isReadyForDisplay, Date() < end { try await Task.sleep(for: .milliseconds(20)) }
            XCTAssertTrue(layer.isReadyForDisplay, "no frame (playing: \(playing))")
            let player = try XCTUnwrap(layer.player)
            if playing {
                XCTAssertGreaterThan(player.rate, 0)
            } else {
                try await Task.sleep(for: .milliseconds(300))
                XCTAssertEqual(player.rate, 0)
                XCTAssertEqual(player.currentTime().seconds, 0, accuracy: 0.05)
            }
            XCTAssertTrue(player.isMuted)
            XCTAssertFalse(player.allowsExternalPlayback)
            view.stop()
            view.removeFromSuperview()
        }
    }

    // MARK: Sending from the conversation

    /// Bob's conversation with one received message (id 7).
    private func conversation() async -> (FakeDevice, ConversationModel) {
        let d = FakeDevice()
        d.contactList = [Contact(fingerprint: "b", alias: "bob", displayName: "Bob", verified: false, inviteLine: .none)]
        d.messageList = ["b": [Message(id: 7, outgoing: false, body: "hi", at: 1)]]
        let m = ConversationModel(contact: "b", core: CoreService(device: d, runner: DirectRunner()))
        await m.onAppear()
        return (d, m)
    }

    /// A GIF goes as a text does: to the reply target, with the delay set,
    /// both cleared once sent; the draft is left alone.
    func testConversationSendsGifWithReplyAndDelay() async throws {
        let (d, m) = await conversation()
        m.draft = "half typed"
        m.startReply(7)
        m.ttl = 300
        let gif = MediaInfo(kind: 1, provider: 1, id: "wave-9", width: 480, height: 270)
        let ok = await m.sendGif(gif)
        XCTAssertTrue(ok)
        let sent = try XCTUnwrap(d.gifSent.first)
        XCTAssertEqual(sent.gif, gif)
        XCTAssertEqual(sent.replyTo, 7)
        XCTAssertEqual(sent.ttlSecs, 300)
        XCTAssertNil(m.replyingTo)
        XCTAssertNil(m.ttl)
        XCTAssertEqual(m.draft, "half typed")
    }

    /// A GIF tapped while another send runs is not sent, and says so.
    func testConversationGifRefusedWhileSendingSaysSo() async {
        let (d, m) = await conversation()
        d.syncDelay = 0.3
        m.draft = "text first"
        async let text: Void = m.send()
        try? await Task.sleep(for: .milliseconds(50))
        let ok = await m.sendGif(MediaInfo(kind: 1, provider: 1, id: "wave-9", width: 480, height: 270))
        await text
        XCTAssertFalse(ok)
        XCTAssertTrue(d.gifSent.isEmpty)
        XCTAssertEqual(m.sendError, "Not sent. Try again in a moment.")
    }

    /// This device was removed from the account: the GIF is refused with
    /// the app's removed-device wording, never "Try again".
    func testConversationGifOnRemovedDeviceSaysRemoved() async {
        let d = FakeDevice()
        d.contactList = [Contact(fingerprint: "b", alias: "bob", displayName: "Bob", verified: false, inviteLine: .none)]
        d.removedInfo = RemovedInfo(version: 3, at: 1)
        let m = ConversationModel(contact: "b", core: CoreService(device: d, runner: DirectRunner()))
        await m.onAppear()
        let ok = await m.sendGif(MediaInfo(kind: 1, provider: 1, id: "wave-9", width: 480, height: 270))
        XCTAssertFalse(ok)
        XCTAssertTrue(d.gifSent.isEmpty)
        XCTAssertEqual(m.sendError, "This device was removed from your account")
    }

    /// Removed while the conversation was open: the core refuses it the
    /// same way.
    func testConversationGifRefusedAsRemovedByTheCore() async {
        let (d, m) = await conversation()
        d.sendError = BarkingError.DeviceRemoved
        let ok = await m.sendGif(MediaInfo(kind: 1, provider: 1, id: "wave-9", width: 480, height: 270))
        XCTAssertFalse(ok)
        XCTAssertEqual(m.sendError, "This device was removed from your account")
    }

    /// The contact was removed meanwhile: the conversation's own banner
    /// says so, and no "Try again".
    func testConversationGifToRemovedContactSaysSo() async {
        let (d, m) = await conversation()
        d.sendError = BarkingError.NotFound
        let ok = await m.sendGif(MediaInfo(kind: 1, provider: 1, id: "wave-9", width: 480, height: 270))
        XCTAssertFalse(ok)
        XCTAssertNil(m.sendError)
        XCTAssertEqual(m.notice, .contactRemoved)
    }

    /// A refused send keeps the reply target and the delay, and says so.
    func testConversationGifSendFailureKeepsReply() async {
        let (d, m) = await conversation()
        m.startReply(7)
        m.ttl = 300
        d.sendError = BarkingError.Storage(detail: "disk")
        let ok = await m.sendGif(MediaInfo(kind: 1, provider: 1, id: "wave-9", width: 480, height: 270))
        XCTAssertFalse(ok)
        XCTAssertEqual(m.replyingTo?.id, 7)
        XCTAssertEqual(m.ttl, 300)
        XCTAssertNotNil(m.sendError)
    }
}

/// A sleep the test ends by hand; a cancelled sleeper throws.
private actor SleepGate {
    private(set) var durations: [Duration] = []
    private var waiters: [CheckedContinuation<Void, Never>] = []
    private var released = false

    func sleep(_ d: Duration) async throws {
        durations.append(d)
        if !released { await withCheckedContinuation { waiters.append($0) } }
        try Task.checkCancellation()
    }

    /// Waits until `n` sleeps started; gives up after 2 s (the test then fails).
    func waitForSleepers(_ n: Int) async {
        let end = Date().addingTimeInterval(2)
        while durations.count < n, Date() < end { try? await Task.sleep(for: .milliseconds(5)) }
    }

    func release() {
        released = true
        waiters.forEach { $0.resume() }
        waiters = []
    }
}

/// A short silent MP4 written by AVAssetWriter, read back into memory.
enum TinyMP4 {
    static func make() async throws -> Data {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("tiny-\(UUID().uuidString).mp4")
        defer { try? FileManager.default.removeItem(at: url) }
        let writer = try AVAssetWriter(outputURL: url, fileType: .mp4)
        let input = AVAssetWriterInput(mediaType: .video, outputSettings: [
            AVVideoCodecKey: AVVideoCodecType.h264, AVVideoWidthKey: 64, AVVideoHeightKey: 64,
        ])
        let adaptor = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input, sourcePixelBufferAttributes: [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
            kCVPixelBufferWidthKey as String: 64, kCVPixelBufferHeightKey as String: 64,
        ])
        writer.add(input)
        writer.startWriting()
        writer.startSession(atSourceTime: .zero)
        for i in 0..<10 {
            while !input.isReadyForMoreMediaData { try await Task.sleep(for: .milliseconds(5)) }
            var buffer: CVPixelBuffer?
            CVPixelBufferCreate(nil, 64, 64, kCVPixelFormatType_32BGRA, nil, &buffer)
            guard let buffer else { throw CocoaError(.fileWriteUnknown) }
            adaptor.append(buffer, withPresentationTime: CMTime(value: CMTimeValue(i), timescale: 10))
        }
        input.markAsFinished()
        await writer.finishWriting()
        guard writer.status == .completed else { throw writer.error ?? CocoaError(.fileWriteUnknown) }
        return try Data(contentsOf: url)
    }
}
