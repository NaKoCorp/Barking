import XCTest
@testable import Barking
@testable import BarkingKit

/// The relays of the Network page (node transparency spec §7.1, §7.3): the
/// words and sentences of `NodeLabels`, the split between nodes in use and
/// the others, and "Restore the default nodes".
@MainActor
final class NodeListTests: XCTestCase {
    private let t0: UInt64 = 1_800_000_000
    private var now: Date { Date(timeIntervalSince1970: TimeInterval(t0)) }
    private let utc = TimeZone(identifier: "UTC")!
    private static let idA = String(repeating: "A", count: 50) + "XQ"
    private static let idB = String(repeating: "B", count: 50) + "YQ"

    // MARK: Fixtures

    private func node(_ id: String, inUse: Bool = true, reliability: Reliability = .good, latency: UInt32? = 38,
                      origin: OriginView? = nil, subs: UInt32 = 0, leaving: UInt32 = 0, lastSeen: UInt64 = 0,
                      kind: NodeOriginKind = .discovered) -> NodeInfo {
        NodeInfo(id: id, addr: "51.38.12.4:7700", reliability: reliability, score: 0.73, manual: kind == .manual,
                 fromCard: kind == .fromCard, lastSeen: lastSeen, latencyMs: latency, inUse: inUse, origin: origin,
                 mySubscriptions: subs, kind: kind, myLeaving: leaving)
    }

    private func ovh(_ verdict: OriginVerdictView = .matches) -> OriginView {
        OriginView(asn: 16276, asName: "OVH SAS", country: "FR", verdict: verdict)
    }

    private func lang(_ code: String) throws -> NodeLabels.Lang {
        let path = try XCTUnwrap(Bundle.main.path(forResource: code, ofType: "lproj"))
        return NodeLabels.Lang(bundle: try XCTUnwrap(Bundle(path: path)), locale: Locale(identifier: code),
                               timeZone: utc)
    }

    /// Spaces of every kind as plain ones, typographic apostrophes as straight ones.
    private func flat(_ s: String) -> String {
        s.replacingOccurrences(of: "\u{00A0}", with: " ").replacingOccurrences(of: "\u{202F}", with: " ")
            .replacingOccurrences(of: "\u{2019}", with: "'")
    }

    private func make(_ d: FakeDevice) -> NetworkModel {
        NetworkModel(core: CoreService(device: d, runner: DirectRunner()))
    }

    // MARK: The row

    /// No percentage anywhere on the row (§7.1), whatever the state, the
    /// origin or the language: neither on screen nor for VoiceOver.
    func testRowTextHasNoPercentage() throws {
        let states: [Reliability] = [.new, .good, .fair, .weak, .avoided(until: t0 + 3_600, reason: .messageLost),
                                     .avoided(until: t0 + 7 * 86_400, reason: .unreachable)]
        let origins: [OriginView?] = [nil, ovh(), ovh(.mismatch(declaredCountry: "FR", observedCountry: "NL",
                                                                 declaredAsn: 16276, observedAsn: 24940)),
                                      ovh(.notReported), ovh(.notInBase), ovh(.noRecord)]
        for code in ["en", "fr"] {
            let l = try lang(code)
            for r in states {
                for o in origins {
                    for latency in [nil, UInt32(38)] {
                        let row = NodeLabels.Row(node(Self.idA, reliability: r, latency: latency, origin: o, subs: 3),
                                                 now: now, lang: l)
                        let texts = [row.name, row.reliability, row.place, row.verdict?.text ?? "",
                                     row.extras ?? "", row.accessibilityLabel]
                        for t in texts {
                            XCTAssertFalse(t.contains("%"), "\(code) \(r) \(String(describing: o)): \(t)")
                            XCTAssertFalse(t.isEmpty && t == row.name, "\(code): empty name")
                        }
                    }
                }
            }
        }
    }

    /// Host and reliability, country in ISO code and latency, verdict ·
    /// wakes · subscriptions.
    func testRowFollowsTheSketch() throws {
        let fr = try lang("fr")
        let row = NodeLabels.Row(node(Self.idA, origin: ovh(), subs: 3), now: now, lang: fr)
        XCTAssertEqual(row.name, "OVH SAS")
        XCTAssertEqual(row.reliability, "bonne")
        XCTAssertEqual(flat(row.place), "FR · 38 ms · rapide")
        XCTAssertEqual(row.verdict?.state, .ok)
        // The network and the country are checked, not the name (free text).
        XCTAssertEqual(row.verdict?.text, "réseau et pays vérifiés")
        XCTAssertEqual(NodeLabels.verdictWord(.matches, lang: try lang("en")).text, "network and country verified")
        XCTAssertEqual(row.extras, "réveils · 3 abonnements")
        let label = flat(row.accessibilityLabel)
        for part in ["France", "OVH SAS", "fiabilité bonne", "38 ms", "réseau et pays vérifiés", "3 abonnements"] {
            XCTAssertTrue(label.contains(part), "\(part) in \(label)")
        }
    }

    /// "wakes" counts the subscriptions relied on, not those being withdrawn.
    func testRowLeavesOutWithdrawnSubscriptions() throws {
        let en = try lang("en")
        let mixed = node(Self.idA, subs: 3, leaving: 1)
        XCTAssertEqual(NodeLabels.Row(mixed, now: now, lang: en).extras, "wakes · 2 subscriptions")
        XCTAssertEqual(NodeLabels.Withdrawn(mixed), .some)
        let gone = node(Self.idA, subs: 3, leaving: 3)
        XCTAssertNil(NodeLabels.Row(gone, now: now, lang: en).extras)
        XCTAssertFalse(NodeLabels.Row(gone, now: now, lang: en).accessibilityLabel.contains("wakes"))
        XCTAssertEqual(NodeLabels.Withdrawn(gone), .all)
        XCTAssertEqual(NodeLabels.Withdrawn(node(Self.idA, subs: 3)), .none)
        XCTAssertEqual(NodeLabels.Withdrawn(node(Self.idA)), .none)
    }

    /// Without an origin: the short id as the name, `—` as the country,
    /// no verdict; no subscription, no "wakes".
    func testRowWithoutOrigin() throws {
        let en = try lang("en")
        let row = NodeLabels.Row(node(Self.idA, reliability: .new, latency: nil), now: now, lang: en)
        XCTAssertEqual(row.name, "AAAAAA…AXQ")
        XCTAssertEqual(row.reliability, "new")
        XCTAssertEqual(row.place, "\(NodeLabels.noCountry) · latency not measured yet")
        XCTAssertNil(row.verdict)
        XCTAssertNil(row.extras)
    }

    /// Ruling M: only a good relay is green; fair already reads as a warning.
    func testReliabilityStates() {
        XCTAssertEqual(NodeLabels.reliabilityState(.new), .checking)
        XCTAssertEqual(NodeLabels.reliabilityState(.good), .ok)
        XCTAssertEqual(NodeLabels.reliabilityState(.fair), .waiting)
        XCTAssertEqual(NodeLabels.reliabilityState(.weak), .waiting)
        XCTAssertEqual(NodeLabels.reliabilityState(.avoided(until: t0, reason: .unreachable)), .waiting)
    }

    /// A mismatch is amber (attention), never red.
    func testMismatchIsAWarningInTheList() throws {
        let fr = try lang("fr")
        let o = ovh(.mismatch(declaredCountry: "FR", observedCountry: "NL", declaredAsn: 16276, observedAsn: 24940))
        let row = NodeLabels.Row(node(Self.idA, origin: o), now: now, lang: fr)
        XCTAssertEqual(row.verdict?.state, .waiting)
        XCTAssertEqual(row.verdict?.text, "ne concorde pas")
    }

    // MARK: Words and sentences (§7.3)

    func testReliabilitySentencesMatchSpec() throws {
        let fr = try lang("fr")
        let expected: [(Reliability, String)] = [
            (.new, "Cet iPhone n'a pas encore assez échangé avec ce relais pour le juger."),
            (.good, "Ce relais répond bien à ton iPhone ces derniers temps."),
            (.fair, "Ce relais ne répond pas toujours. Tes messages restent en sécurité : ils sont aussi gardés ailleurs."),
            (.weak, "Ce relais a souvent échoué. Barking s'en sert moins et confie tes messages à d'autres."),
            (.avoided(until: t0 + 3_600, reason: .messageLost),
             "Un message confié à ce relais a disparu. Barking l'évite pour l'instant et réessaiera plus tard."),
            (.avoided(until: t0 + 3_600, reason: .unreachable),
             "Ce relais ne répondait plus. Barking l'évite pour l'instant et réessaiera plus tard."),
        ]
        for (r, sentence) in expected {
            XCTAssertEqual(flat(NodeLabels.reliabilitySentence(r, lang: fr)), sentence)
        }
        let en = try lang("en")
        for (r, _) in expected {
            let s = NodeLabels.reliabilitySentence(r, lang: en)
            XCTAssertTrue(s.hasSuffix("."), s)
            XCTAssertFalse(s.contains("score"), s)
        }
    }

    func testReliabilityWords() throws {
        let fr = try lang("fr")
        XCTAssertEqual(NodeLabels.reliabilityWord(.new, now: now, lang: fr), "nouveau")
        XCTAssertEqual(NodeLabels.reliabilityWord(.good, now: now, lang: fr), "bonne")
        XCTAssertEqual(NodeLabels.reliabilityWord(.fair, now: now, lang: fr), "moyenne")
        XCTAssertEqual(NodeLabels.reliabilityWord(.weak, now: now, lang: fr), "fragile")
        let en = try lang("en")
        XCTAssertEqual(NodeLabels.reliabilityWord(.fair, now: now, lang: en), "fair")
        XCTAssertEqual(NodeLabels.reliabilityWord(.weak, now: now, lang: en), "weak")
        // t0 is 08:00 UTC: 14:00 the same day reads as an hour.
        let today = t0 - 8 * 3_600 + 14 * 3_600
        XCTAssertEqual(flat(NodeLabels.reliabilityWord(.avoided(until: today, reason: .unreachable), now: now,
                                                       lang: fr)), "évité jusqu'à 14:00")
        // Avoided for 7 days: the date, not an hour that reads as today.
        let later = NodeLabels.reliabilityWord(.avoided(until: t0 + 7 * 86_400, reason: .messageLost), now: now,
                                               lang: fr)
        XCTAssertTrue(flat(later).hasPrefix("évité jusqu'au "), later)
        XCTAssertFalse(later.contains(":"), later)
    }

    func testLatencyWords() throws {
        let fr = try lang("fr")
        XCTAssertEqual(NodeLabels.latencyWord(ms: 99, lang: fr), "rapide")
        XCTAssertEqual(NodeLabels.latencyWord(ms: 100, lang: fr), "correct")
        XCTAssertEqual(NodeLabels.latencyWord(ms: 299, lang: fr), "correct")
        XCTAssertEqual(NodeLabels.latencyWord(ms: 300, lang: fr), "lent")
        let en = try lang("en")
        XCTAssertEqual(NodeLabels.latencyWord(ms: 38, lang: en), "fast")
        XCTAssertEqual(NodeLabels.latencyWord(ms: 300, lang: en), "slow")
        XCTAssertEqual(flat(NodeLabels.latency(ms: 38, lang: fr)), "38 ms · rapide")
    }

    func testFillWords() throws {
        let fr = try lang("fr")
        XCTAssertEqual([FillTierView.low, .medium, .high, .full].map { NodeLabels.fillWord($0, lang: fr) },
                       ["bas", "moyen", "élevé", "plein"])
        XCTAssertEqual(NodeLabels.fillSegments(.low), 1)
        XCTAssertEqual(NodeLabels.fillSegments(.full), 4)
    }

    /// The verdict line of the detail sheet (§7.2), with country names.
    func testVerdictLines() throws {
        let fr = try lang("fr")
        let match = NodeLabels.verdictLine(.matches, lang: fr)
        XCTAssertEqual(match.state, .ok)
        XCTAssertEqual(match.text, "Réseau et pays vérifiés")
        XCTAssertEqual(NodeLabels.verdictLine(.matches, lang: try lang("en")).text, "Network and country verified")
        let off = NodeLabels.verdictLine(.mismatch(declaredCountry: "FR", observedCountry: "NL", declaredAsn: 16276,
                                                   observedAsn: 24940), lang: fr)
        XCTAssertEqual(off.state, .waiting)
        XCTAssertEqual(flat(off.text), "Déclaré France · constaté Pays-Bas")
        let asOnly = NodeLabels.verdictLine(.mismatch(declaredCountry: "FR", observedCountry: "FR", declaredAsn: 16276,
                                                      observedAsn: 24940), lang: fr)
        XCTAssertEqual(flat(asOnly.text), "Déclaré AS16276 · constaté AS24940")
        let silent = NodeLabels.verdictLine(.notReported, lang: fr)
        XCTAssertEqual(silent.state, .checking)
        XCTAssertEqual(flat(silent.text), "Non vérifiable · ce nœud ne communique pas son origine")
        XCTAssertEqual(flat(NodeLabels.verdictLine(.notInBase, lang: fr).text),
                       "Non vérifiable · adresse absente de la base")
        XCTAssertEqual(NodeLabels.verdictLine(.noRecord, lang: fr).state, .checking)
    }

    func testPushLinkLines() throws {
        let fr = try lang("fr")
        XCTAssertEqual(NodeLabels.pushLinkLine(.ok, lang: fr).state, .ok)
        XCTAssertEqual(NodeLabels.pushLinkLine(.ok, lang: fr).text, "joint")
        XCTAssertEqual(NodeLabels.pushLinkLine(.failing, lang: fr).state, .down)
        XCTAssertEqual(NodeLabels.pushLinkLine(.failing, lang: fr).text, "injoignable")
        XCTAssertEqual(NodeLabels.pushLinkLine(.unknown, lang: fr).state, .checking)
        XCTAssertEqual(NodeLabels.pushLinkLine(.unknown, lang: fr).text, "non communiqué")
    }

    /// `last_seen` is rounded to the hour: never a minute (§7.2).
    func testLastSeen() throws {
        let fr = try lang("fr")
        XCTAssertEqual(flat(NodeLabels.lastSeen(t0 - 600, now: now, lang: fr)), "il y a moins d'une heure")
        XCTAssertEqual(flat(NodeLabels.lastSeen(t0 + 600, now: now, lang: fr)), "il y a moins d'une heure")
        XCTAssertEqual(flat(NodeLabels.lastSeen(t0 - 3 * 3_600, now: now, lang: fr)), "il y a 3 h")
        // 08:00 now: 20 h ago was yesterday.
        XCTAssertEqual(NodeLabels.lastSeen(t0 - 20 * 3_600, now: now, lang: fr), "hier")
        let older = NodeLabels.lastSeen(t0 - 5 * 86_400, now: now, lang: fr)
        XCTAssertFalse(older.contains("il y a"), older)
        XCTAssertFalse(older.contains(":"), older)
        XCTAssertEqual(NodeLabels.lastSeen(0, now: now, lang: fr), "jamais")
    }

    func testOriginKindWords() throws {
        let fr = try lang("fr")
        XCTAssertEqual(NodeLabels.originKind(.discovered, lang: fr), "découvert sur le réseau")
        XCTAssertEqual(NodeLabels.originKind(.manual, lang: fr), "ajouté à la main")
    }

    // MARK: The model

    func testSplitInUseAndOthers() async {
        let d = FakeDevice()
        let slowGood = node("G1", latency: 200), fastGood = node("G2", latency: 20)
        let noLatency = node("G3", latency: nil)
        let fair = node("F1", reliability: .fair, latency: 10)
        let avoided = node("V1", reliability: .avoided(until: t0, reason: .unreachable), latency: 5)
        let fresh = node("N1", reliability: .new, latency: nil)
        d.nodeList = [avoided, node("O1", inUse: false), slowGood, fair, fresh, node("O2", inUse: false, latency: 5),
                      noLatency, fastGood]
        let m = make(d)
        await m.load()
        XCTAssertEqual(m.inUse.map(\.id), ["G2", "G1", "G3", "F1", "N1", "V1"],
                       "by reliability, then latency (unknown last)")
        XCTAssertEqual(m.others.map(\.id), ["O2", "O1"])
    }

    /// A failed read keeps the relays shown and says so: never "No relay yet".
    func testFailedReadKeepsTheRelays() async {
        let d = FakeDevice()
        d.nodeList = [node("G1")]
        let m = make(d)
        XCTAssertFalse(m.loaded, "nothing read yet: no \"No relay yet\"")
        await m.load()
        XCTAssertTrue(m.loaded)
        XCTAssertFalse(m.loadFailed)
        d.nodesError = BarkingError.Locked
        await m.load()
        XCTAssertEqual(m.inUse.map(\.id), ["G1"], "the relays stay")
        XCTAssertTrue(m.loadFailed)
        d.nodesError = nil
        await m.load()
        XCTAssertFalse(m.loadFailed)
    }

    /// The first read failed: still not loaded, so the card waits instead of
    /// claiming there is no relay.
    func testFirstReadFailedIsNotAnEmptyList() async {
        let d = FakeDevice()
        d.nodesError = BarkingError.Locked
        let m = make(d)
        await m.load()
        XCTAssertFalse(m.loaded)
        XCTAssertTrue(m.loadFailed)
    }

    /// Never synced: opening the tab syncs, and says how it went.
    func testAppearSyncsWhenNeverSynced() async {
        let d = FakeDevice()
        d.nodeList = [node("G1")]
        let m = make(d)
        await m.appear()
        XCTAssertEqual(d.syncCalls, 1)
        XCTAssertEqual(m.inUse.map(\.id), ["G1"])
        XCTAssertNotNil(m.result, "the outcome is said")
        XCTAssertFalse(m.syncing)
    }

    /// A sync that just ran is not run again on opening.
    func testAppearSkipsAFreshSync() async {
        let d = FakeDevice()
        let core = CoreService(device: d, runner: DirectRunner())
        _ = await core.sync(reason: .launch)
        let m = NetworkModel(core: core)
        await m.appear()
        XCTAssertEqual(d.syncCalls, 1)
        await m.appear(now: Date().addingTimeInterval(NetworkModel.staleAfter + 1))
        XCTAssertEqual(d.syncCalls, 2, "an old sync runs again")
    }

    /// A failed sync on opening is said as such.
    func testAppearSaysAFailedSync() async {
        let d = FakeDevice()
        d.nodeList = [node("G1")]
        d.summary = SyncSummary(itemsReceived: 0, sent: 0, newMessages: [], networkUp: false, error: nil)
        let m = make(d)
        await m.appear()
        XCTAssertEqual(m.state, .silent)
        XCTAssertEqual(m.result, .unreachable(waiting: 0))
    }

    /// A sync started elsewhere shows as "Syncing…" until it ends.
    func testSyncStartedElsewhereShows() async {
        let d = FakeDevice()
        d.syncDelay = 0.5
        d.nodeList = [node("G1")]
        let core = CoreService(device: d, runner: DirectRunner())
        let m = NetworkModel(core: core)
        let changes = await core.changes
        let sync = Task.detached { _ = await core.sync(reason: .timer) }
        for await change in changes where change == .syncStarted { break }
        await m.syncStarted()
        XCTAssertEqual(m.state, .syncing)
        await sync.value
        await m.load()
        XCTAssertEqual(m.state, .answered)
    }

    func testResetLinkHiddenWithoutDismissed() async {
        let d = FakeDevice()
        d.dismissedCount = 0
        let m = make(d)
        await m.load()
        XCTAssertEqual(m.dismissedDefaults, 0)
        XCTAssertFalse(m.showsReset)
        d.dismissedCount = 2
        await m.load()
        XCTAssertEqual(m.dismissedDefaults, 2)
        XCTAssertTrue(m.showsReset)
    }

    func testBlockedCount() async {
        let d = FakeDevice()
        d.blockedNodeList = [BlockedNode(id: Self.idB, at: t0, origin: nil)]
        let m = make(d)
        await m.load()
        XCTAssertEqual(m.blockedCount, 1)
    }

    /// Ruling J: the bootstrap entries go to the core as they are, and a
    /// failure is said, not taken for "nothing to restore".
    func testResetDefaultsSendsTheBootstrapEntries() async {
        let d = FakeDevice()
        d.resetDefaultsResult = 2
        let m = make(d)
        let n = await m.resetDefaults(info: ["BarkingBootstrapNodes": "\(Self.idA)@1.2.3.4:7700, \(Self.idB)@5.6.7.8:7700"])
        XCTAssertEqual(n, 2)
        XCTAssertEqual(d.resetCalls, [["\(Self.idA)@1.2.3.4:7700", "\(Self.idB)@5.6.7.8:7700"]])
        XCTAssertNil(m.resetError)
    }

    func testResetDefaultsFailureIsShown() async {
        let d = FakeDevice()
        d.resetDefaultsError = NSError(domain: "test", code: 1)
        let m = make(d)
        let n = await m.resetDefaults(info: ["BarkingBootstrapNodes": "\(Self.idA)@1.2.3.4:7700"])
        XCTAssertEqual(n, 0)
        XCTAssertNotNil(m.resetError)
    }

    func testResetConfirmationCountsTheNodes() throws {
        let fr = try lang("fr")
        XCTAssertEqual(flat(NodeLabels.resetMessage(3, lang: fr)),
                       "Les 3 nœuds fournis avec Barking que tu as retirés reviennent dans la liste. Les nœuds bloqués restent bloqués.")
        XCTAssertEqual(flat(NodeLabels.resetMessage(1, lang: fr)),
                       "Le nœud fourni avec Barking que tu as retiré revient dans la liste. Les nœuds bloqués restent bloqués.")
    }

    // MARK: Moderation bulletin (anti-abuse spec §6.6)

    /// Its age in words, "out of date" past its expiry, and a line before
    /// the first one; in both languages.
    func testBulletinLine() throws {
        let en = try lang("en"), fr = try lang("fr")
        let fresh = ModerationStatus(issuedAt: t0 - 7200, expiresAt: t0 + 3600, exclusions: 3, stale: false,
                                     identityExcluded: false, identityExcludedSince: nil)
        let stale = ModerationStatus(issuedAt: t0 - 3 * 86400, expiresAt: t0 - 86400, exclusions: 3, stale: true,
                                     identityExcluded: false, identityExcludedSince: nil)
        let none = ModerationStatus(issuedAt: nil, expiresAt: nil, exclusions: 0, stale: false, identityExcluded: false, identityExcludedSince: nil)
        XCTAssertEqual(NetworkModel.bulletinLine(fresh, now: now, bundle: en.bundle, locale: en.locale),
                       "Moderation list updated 2 hours ago")
        XCTAssertEqual(NetworkModel.bulletinLine(stale, now: now, bundle: en.bundle, locale: en.locale),
                       "Moderation list out of date, updated 3 days ago")
        XCTAssertEqual(NetworkModel.bulletinLine(none, now: now, bundle: en.bundle, locale: en.locale),
                       "No moderation list yet")
        XCTAssertEqual(NetworkModel.bulletinLine(nil, now: now, bundle: en.bundle, locale: en.locale),
                       "No moderation list yet")
        XCTAssertEqual(NetworkModel.bulletinLine(fresh, now: now, bundle: fr.bundle, locale: fr.locale),
                       "Liste de modération mise à jour il y a 2 heures")
        XCTAssertEqual(NetworkModel.bulletinLine(stale, now: now, bundle: fr.bundle, locale: fr.locale),
                       "Liste de modération périmée, mise à jour il y a 3 jours")
        let future = ModerationStatus(issuedAt: t0 + 600, expiresAt: t0 + 7200, exclusions: 0, stale: false,
                                      identityExcluded: false, identityExcludedSince: nil)
        XCTAssertFalse(NetworkModel.bulletinLine(future, now: now, bundle: en.bundle, locale: en.locale).contains("in "),
                       "a clock behind the issuer never says 'in 10 minutes'")
    }

    /// The tab reads the bulletin with the rest.
    func testLoadReadsTheBulletin() async {
        let d = FakeDevice()
        d.moderation = ModerationStatus(issuedAt: t0, expiresAt: t0 + 1, exclusions: 2, stale: false, identityExcluded: false, identityExcludedSince: nil)
        let m = NetworkModel(core: CoreService(device: d, runner: DirectRunner()))
        await m.load()
        XCTAssertEqual(m.moderation?.issuedAt, t0)
    }
}

/// Whose fault it is when no relay answers, and what comes of a relay added
/// by hand (signed relay lists). The class is in `SettingsTests.swift`.
extension NetworkModelTests {
    private static let id = String(repeating: "A", count: 52)
    private static let addr = "203.0.113.7:4433"

    /// Holds each `sleep` until it is let go.
    @MainActor
    private final class Gate {
        private(set) var asked: [Duration] = []
        private var waiting: [CheckedContinuation<Void, Never>] = []
        var count: Int { waiting.count }
        func wait(_ d: Duration) async {
            asked.append(d)
            await withCheckedContinuation { waiting.append($0) }
        }
        func open() {
            waiting.forEach { $0.resume() }
            waiting = []
        }
    }

    private static func summary(up: Bool, error: String? = nil) -> SyncSummary {
        SyncSummary(itemsReceived: 0, sent: 0, newMessages: [], networkUp: up, error: error)
    }

    /// A device no relay answers, whose rescues observe `result`.
    private func silentDevice(_ result: RescueResult = .notTested) -> FakeDevice {
        let d = FakeDevice()
        d.nodeList = [Self.detail().node]
        d.summary = Self.summary(up: false)
        d.rescueResult = result
        return d
    }

    private func service(_ d: FakeDevice, network: FakeNetwork? = nil) -> CoreService {
        CoreService(device: d, runner: DirectRunner(), network: network, isForeground: { true })
    }

    private func eventually(_ condition: () async -> Bool) async -> Bool {
        for _ in 0..<300 {
            if await condition() { return true }
            try? await Task.sleep(for: .milliseconds(10))
        }
        return false
    }

    /// The tab after a sync that reached nobody.
    private func synced(_ d: FakeDevice, network: FakeNetwork? = nil) async -> NetworkModel {
        let core = service(d, network: network)
        _ = await core.sync(reason: .timer)
        let m = NetworkModel(core: core)
        await m.load()
        return m
    }

    // MARK: Trouble

    func testAnOfflineRescueReadsAsOffline() async {
        let m = await synced(silentDevice(.offline))
        XCTAssertEqual(m.trouble, .offline)
        XCTAssertEqual(m.state, .silent)
    }

    func testAnUnreachableSiteBlamesTheConnection() async {
        let m = await synced(silentDevice(.siteUnreachable))
        XCTAssertEqual(m.trouble, .connection)
    }

    func testAReachedSiteBlamesTheRelays() async {
        let m = await synced(silentDevice(.relaysSilent))
        XCTAssertEqual(m.trouble, .relaysSilent)
    }

    /// Nothing observed: the plain "No relay answers".
    func testNoTestIsPlainlySilent() async {
        let m = await synced(silentDevice(.notTested))
        XCTAssertNil(m.trouble)
        XCTAssertEqual(m.state, .silent)
    }

    /// The rescue found relays, and the sync after it failed all the same.
    func testAReachedRescueIsPlainlySilent() async {
        let d = silentDevice(.reached(relays: 2))
        let m = await synced(d)
        XCTAssertEqual(d.syncCalls, 2)
        XCTAssertNil(m.trouble)
        XCTAssertEqual(m.state, .silent)
    }

    /// The phone says it has no network: that wins over what a rescue saw.
    func testAnUnsatisfiedPathIsOfflineWhateverTheRescueSaw() async {
        for result in [RescueResult.relaysSilent, .siteUnreachable, .notTested] {
            let network = FakeNetwork(.wifi)
            network.isOffline = true
            let m = await synced(silentDevice(result), network: network)
            XCTAssertEqual(m.trouble, .offline, "\(result)")
        }
    }

    func testNoTroubleOnceARelayAnswers() async {
        let d = silentDevice(.relaysSilent)
        let network = FakeNetwork(.wifi)
        let core = service(d, network: network)
        let m = NetworkModel(core: core)
        await m.load()
        XCTAssertNil(m.trouble, "never synced")
        await m.syncNow()
        XCTAssertEqual(m.trouble, .relaysSilent)
        d.summary = Self.summary(up: true)
        network.isOffline = true
        await m.syncNow()
        XCTAssertNil(m.trouble)
        XCTAssertEqual(m.state, .answered)
    }

    /// The last sync failed on this iPhone (the database): it says nothing
    /// of the network.
    func testALocalFailureIsNoTrouble() async {
        let d = silentDevice(.relaysSilent)
        let m = NetworkModel(core: service(d))
        await m.syncNow()
        XCTAssertEqual(m.trouble, .relaysSilent)
        d.syncError = BarkingError.Locked
        await m.syncNow()
        XCTAssertNil(m.trouble)
        XCTAssertEqual(m.state, .failedHere)
    }

    func testScanIsOfferedOnlyWhenRelaysAreSilent() async {
        for (result, offered) in [(RescueResult.relaysSilent, true), (.siteUnreachable, false), (.offline, false),
                                  (.notTested, false), (.reached(relays: 1), false)] {
            let m = await synced(silentDevice(result))
            XCTAssertEqual(m.offersScan, offered, "\(result)")
        }
        let network = FakeNetwork(.wifi)
        network.isOffline = true
        let offline = await synced(silentDevice(.relaysSilent), network: network)
        XCTAssertFalse(offline.offersScan, "the phone has no network")
        let d = silentDevice(.relaysSilent)
        d.summary = Self.summary(up: true)
        let up = await synced(d)
        XCTAssertFalse(up.offersScan)
    }

    /// A result stands under 15 minutes, across rescues that tested nothing;
    /// then the tab says "No relay answers" as soon as it shows again, with no
    /// change published in between.
    func testAStaleTestFallsBackToNoRelayAnswers() async throws {
        let d = silentDevice(.relaysSilent)
        let core = service(d)
        _ = await core.sync(reason: .timer)
        d.rescueResult = .notTested
        _ = await core.sync(reason: .timer)
        let last = await core.lastRescue
        let at = try XCTUnwrap(last?.at)
        var now = at.addingTimeInterval(14 * 60 + 59)
        let m = NetworkModel(core: core, clock: { now })
        await m.load()
        XCTAssertEqual(m.trouble, .relaysSilent)
        now = at.addingTimeInterval(15 * 60)
        await m.appear(now: Date())
        XCTAssertEqual(d.syncCalls, 2, "no sync: only the tab showing again")
        XCTAssertNil(m.trouble)
        XCTAssertFalse(m.offersScan)
        XCTAssertEqual(m.state, .silent)
    }

    /// Another network: what the relays did on the last one says nothing of
    /// this one, until the next test. A relay may still be scanned.
    func testAnotherNetworkDropsTheClaimAndKeepsTheScan() async {
        let d = silentDevice(.relaysSilent)
        let network = FakeNetwork(.wifi)
        let core = service(d, network: network)
        _ = await core.sync(reason: .timer)
        let m = NetworkModel(core: core)
        await m.load()
        XCTAssertEqual(m.notice, .relaysSilent)
        XCTAssertTrue(m.offersScan)
        let seen = Seen(await core.changes)
        network.change()
        let told = await eventually { seen.all.contains(.network) }
        XCTAssertTrue(told, "the tab reads again")
        await m.syncStarted()
        XCTAssertNil(m.notice)
        XCTAssertEqual(m.state, .silent)
        XCTAssertTrue(m.offersScan)
        XCTAssertEqual(d.syncCalls, 1, "no sync without a return online")
        // A rescue that tests nothing proves nothing either.
        d.rescueResult = .notTested
        await m.syncNow()
        XCTAssertNil(m.notice)
        XCTAssertTrue(m.offersScan)
        d.rescueResult = .relaysSilent
        await m.syncNow()
        XCTAssertEqual(m.notice, .relaysSilent)
        d.summary = Self.summary(up: true)
        await m.syncNow()
        XCTAssertFalse(m.offersScan)
    }

    /// The network changed while the rescue ran: it tested the last one.
    func testARescueAcrossTwoNetworksClaimsNothing() async {
        let d = silentDevice(.relaysSilent)
        d.rescueDelay = 0.3
        let network = FakeNetwork(.wifi)
        let core = service(d, network: network)
        let sync = Task { await core.sync(reason: .timer) }
        _ = await eventually { d.rescues.count == 1 }
        network.change()
        _ = await sync.value
        let m = NetworkModel(core: core)
        await m.load()
        XCTAssertNil(m.notice)
        XCTAssertTrue(m.offersScan)
    }

    /// The network is back: "No internet connection" goes, and the tab says
    /// what the sync started at once found.
    func testBackOnlineTakesTheOfflineMessageAway() async {
        let d = silentDevice(.offline)
        let network = FakeNetwork(.wifi)
        network.isOffline = true
        let core = service(d, network: network)
        _ = await core.sync(reason: .timer)
        let m = NetworkModel(core: core)
        await m.load()
        XCTAssertEqual(m.trouble, .offline)
        // As the core when the last rescue is too recent.
        d.rescueResult = .notTested
        network.comeBack()
        let over = await eventually {
            let syncing = await core.isSyncing
            return d.rescues.count == 2 && !syncing
        }
        XCTAssertTrue(over)
        await m.load()
        XCTAssertNil(m.trouble)
        XCTAssertEqual(m.state, .silent)
    }

    /// The button says why no relay answered in the same announcement: a
    /// second one would cut the first.
    func testTheButtonSaysWhyNoRelayAnswers() async {
        let en = Locale(identifier: "en")
        let d = silentDevice(.siteUnreachable)
        let m = NetworkModel(core: service(d))
        var said: [String] = []
        m.announce = { said.append($0) }
        await m.syncAndSay(locale: en)
        XCTAssertEqual(said, ["Still unreachable · nothing waits. Check your connection"])
        d.rescueResult = .notTested
        d.summary = Self.summary(up: true)
        await m.syncAndSay(locale: en)
        XCTAssertEqual(said.last, "Up to date")
    }

    /// Without any relay, the search shows too, and what to do stays.
    func testTheSearchShowsWithoutARelay() async {
        let d = silentDevice(.relaysSilent)
        d.nodeList = []
        let core = service(d)
        let m = NetworkModel(core: core, sleep: { _ in })
        await m.load()
        XCTAssertEqual(m.state, .noRelay)
        d.holdRescue = true
        let sync = Task { await core.sync(reason: .timer) }
        _ = await eventually { await core.rescuing }
        await m.load()
        let said = await eventually { m.state == .rescuing }
        XCTAssertTrue(said)
        XCTAssertTrue(m.hasNoRelay)
        d.stopRescue()
        _ = await sync.value
        await m.load()
        XCTAssertEqual(m.state, .noRelay)
    }

    // MARK: Looking for other relays

    /// An automatic rescue is often over within milliseconds: nothing is
    /// said before half a second.
    func testTheSearchIsSaidOnlyOnceItLasts() async {
        let d = silentDevice(.relaysSilent)
        let core = service(d)
        let gate = Gate()
        let m = NetworkModel(core: core, sleep: { await gate.wait($0) })
        await m.syncNow()
        XCTAssertEqual(m.trouble, .relaysSilent)
        XCTAssertFalse(m.rescuing)
        d.holdRescue = true
        let sync = Task { await core.sync(reason: .timer) }
        let started = await eventually { await core.rescuing }
        XCTAssertTrue(started)
        await m.load()
        await m.load()
        let asked = await eventually { gate.count == 1 }
        XCTAssertTrue(asked)
        XCTAssertFalse(m.rescuing, "not at once")
        XCTAssertEqual(m.state, .syncing)
        XCTAssertEqual(m.notice, .relaysSilent, "what was known stays meanwhile")
        gate.open()
        let said = await eventually { m.rescuing }
        XCTAssertTrue(said)
        XCTAssertEqual(m.state, .rescuing)
        XCTAssertNil(m.notice, "no action during the search")
        XCTAssertFalse(m.offersScan)
        let last = gate.asked.last ?? .zero
        XCTAssertTrue(last > .milliseconds(200) && last <= .milliseconds(500), "\(last)")
        d.stopRescue()
        _ = await sync.value
        await m.load()
        XCTAssertFalse(m.rescuing)
        XCTAssertEqual(m.state, .silent)
        XCTAssertEqual(m.notice, .relaysSilent)
    }

    /// Over before the half second, or replaced by a later one: not said,
    /// even if the tab read nothing in between.
    func testAShortSearchIsNeverSaid() async {
        let d = silentDevice(.notTested)
        let core = service(d)
        let gate = Gate()
        let m = NetworkModel(core: core, sleep: { await gate.wait($0) })
        d.rescueDelay = 0.2
        let short = Task { await core.sync(reason: .timer) }
        _ = await eventually { await core.rescuing }
        await m.load()
        let asked = await eventually { gate.count == 1 }
        XCTAssertTrue(asked)
        _ = await short.value
        d.holdRescue = true
        let next = Task { await core.sync(reason: .timer) }
        let again = await eventually { await core.rescuing }
        XCTAssertTrue(again)
        gate.open()
        try? await Task.sleep(for: .milliseconds(50))
        XCTAssertFalse(m.rescuing, "another search, which did not last yet")
        d.stopRescue()
        _ = await next.value
    }

    // MARK: Adding a relay

    private static func detail() -> NodeDetail {
        let node = NodeInfo(id: id, addr: addr, reliability: .new, score: 0.5, manual: true, fromCard: false,
                            lastSeen: 0, latencyMs: 20, inUse: true, origin: nil, mySubscriptions: 0, kind: .manual)
        return NodeDetail(node: node, v4: addr, v6: nil, report: nil, fetchedAt: nil, peerVersion: 10)
    }

    func testARelayThatAnswers() async {
        let d = silentDevice(.relaysSilent)
        d.nodeDetailResult = Self.detail()
        let m = NetworkModel(core: service(d))
        var kept = 0
        let check = await m.addAndCheck(id: Self.id, addr: Self.addr) { kept = d.syncCalls + 1 }
        XCTAssertEqual(check, .answers, "whatever the sync says")
        XCTAssertEqual(m.addCheck, .answers)
        XCTAssertEqual(d.addedNodes, ["\(Self.id)@\(Self.addr)"])
        XCTAssertEqual(d.nodeCalls, ["check:\(Self.id)"], "the next sync starts with it")
        XCTAssertEqual(d.syncCalls, 1, "a sync follows")
        XCTAssertEqual(kept, 1, "said kept before the sync")
        XCTAssertEqual(d.rescues.map(\.manual), [true])
    }

    /// Another relay answered, this one did not.
    func testARelayThatIsSilent() async {
        let d = FakeDevice()
        d.refreshError = BarkingError.Network(detail: "timeout")
        d.refreshDelay = 0.3
        let m = NetworkModel(core: service(d))
        let adding = Task { await m.addAndCheck(id: Self.id, addr: Self.addr) }
        // Asked again after the sync: the tab says it is checking all along.
        for asked in 1...2 {
            let reached = await eventually { d.nodeCalls.count == asked }
            XCTAssertTrue(reached)
            XCTAssertTrue(m.checkingRelay, "\(asked)")
        }
        let check = await adding.value
        XCTAssertEqual(check, .silent)
        XCTAssertEqual(m.addCheck, .silent)
        XCTAssertFalse(m.checkingRelay)
    }

    /// Nobody answers: this relay is not accused.
    func testNobodyAnswersDoesNotAccuseTheRelay() async {
        for result in [RescueResult.offline, .siteUnreachable, .relaysSilent, .notTested] {
            let d = silentDevice(result)
            d.refreshError = BarkingError.Network(detail: "timeout")
            let m = NetworkModel(core: service(d))
            let check = await m.addAndCheck(id: Self.id, addr: Self.addr)
            XCTAssertEqual(check, .nobodyAnswers, "\(result)")
        }
    }

    /// The relay the sync reached is the one just added, or it could not be
    /// asked before (the database): asked again, it answers.
    func testTheOnlyRelayTheSyncReachedIsNotAccused() async {
        for error in [BarkingError.Network(detail: "timeout"), .Locked] {
            let d = FakeDevice()
            d.nodeDetailResult = Self.detail()
            d.refreshError = error
            d.onSync = { [unowned d] in d.refreshError = nil }
            let m = NetworkModel(core: service(d))
            let check = await m.addAndCheck(id: Self.id, addr: Self.addr)
            XCTAssertEqual(check, .answers, "\(error)")
        }
    }

    func testARefusedRelayIsNeitherAskedNorSynced() async {
        let d = FakeDevice()
        let m = NetworkModel(core: service(d))
        let typo = await m.addAndCheck(id: "SHORT", addr: Self.addr) { XCTFail("not kept") }
        XCTAssertEqual(typo, .refused)
        XCTAssertNotNil(m.addError)
        d.addNodeError = BarkingError.InvalidInput(detail: "node is blocked")
        let blocked = await m.addAndCheck(id: Self.id, addr: Self.addr) { XCTFail("not kept") }
        XCTAssertEqual(blocked, .refused)
        XCTAssertEqual(m.addError, "This relay could not be added.")
        XCTAssertNil(m.addCheck)
        XCTAssertFalse(m.checkingRelay)
        XCTAssertEqual(d.nodeCalls, [])
        XCTAssertEqual(d.syncCalls, 0)
    }

    func testASilentRelayIsKept() async {
        for up in [true, false] {
            let d = silentDevice(.siteUnreachable)
            d.summary = Self.summary(up: up)
            d.refreshError = BarkingError.Network(detail: "timeout")
            let m = NetworkModel(core: service(d))
            var kept = false
            let check = await m.addAndCheck(id: Self.id, addr: Self.addr) { kept = true }
            XCTAssertEqual(check, up ? .silent : .nobodyAnswers)
            XCTAssertTrue(kept)
            XCTAssertEqual(d.addedNodes, ["\(Self.id)@\(Self.addr)"])
            XCTAssertFalse(d.nodeCalls.contains { $0.hasPrefix("remove:") || $0.hasPrefix("block:") })
        }
    }

    /// The line goes with the next sync, as the one of "Sync now".
    func testTheLineOfAnAddedRelayRetires() async {
        let d = FakeDevice()
        d.nodeDetailResult = Self.detail()
        let m = NetworkModel(core: service(d))
        _ = await m.addAndCheck(id: Self.id, addr: Self.addr)
        XCTAssertEqual(m.addCheck, .answers)
        await m.syncNow()
        XCTAssertNil(m.addCheck)
    }

    // MARK: Backup relay list

    func testSwitchIsOnByDefaultAndPersists() async {
        let d = FakeDevice()
        let m = NetworkModel(core: service(d))
        XCTAssertNil(m.listWeb, "not read yet")
        await m.load()
        XCTAssertEqual(m.listWeb, true)
        await m.setListWeb(false).value
        XCTAssertEqual(m.listWeb, false)
        XCTAssertFalse(m.listWebNotSaved)
        XCTAssertFalse(d.listWeb, "the core holds it")
        let again = NetworkModel(core: service(d))
        await again.load()
        XCTAssertEqual(again.listWeb, false)
    }

    /// What shows is what the core holds: never "off" while the site may
    /// still be contacted.
    func testARejectedChangePutsTheSwitchBack() async {
        let d = FakeDevice()
        let m = NetworkModel(core: service(d))
        await m.load()
        d.listWebError = BarkingError.Storage(detail: "busy")
        await m.setListWeb(false).value
        XCTAssertEqual(m.listWeb, true)
        XCTAssertTrue(m.listWebNotSaved)
        d.listWebError = nil
        await m.setListWeb(false).value
        XCTAssertEqual(m.listWeb, false)
        XCTAssertFalse(m.listWebNotSaved)
    }

    /// Stores the first change of the switch after the second.
    private final class LateFirstRunner: CallRunner, @unchecked Sendable {
        private let lock = NSLock()
        private var changes = 0
        func run<T: Sendable>(_ name: String, _ body: @escaping @Sendable () throws -> T) async throws -> T {
            let first = lock.withLock { () -> Bool in
                if name == "list-web-set" { changes += 1; return changes == 1 }
                return false
            }
            if first { try? await Task.sleep(for: .milliseconds(200)) }
            return try body()
        }
    }

    /// Quick taps: the core ends with the last one, whatever each takes, and
    /// a read meanwhile does not put the switch back.
    func testQuickTapsKeepTheLastChoice() async {
        let d = FakeDevice()
        let m = NetworkModel(core: CoreService(device: d, runner: LateFirstRunner()))
        await m.load()
        let taps = [true, false].map { m.setListWeb($0) }
        XCTAssertEqual(m.listWeb, false, "shown at once")
        await m.load()
        XCTAssertEqual(m.listWeb, false)
        for tap in taps { await tap.value }
        XCTAssertFalse(d.listWeb)
        XCTAssertEqual(m.listWeb, false)
        XCTAssertFalse(m.listWebNotSaved)
    }

    func testBackupListTexts() {
        let en = Locale(identifier: "en"), fr = Locale(identifier: "fr")
        XCTAssertEqual(NetworkModel.listWebText(bundle: .strings(for: en), locale: en),
                       "When no relay answers, Barking downloads a signed list of relays from www.nakocorp.com. GitHub, which hosts the site, then sees your IP address and can tell you use Barking. Off, the list comes from relays only.")
        XCTAssertEqual(NetworkModel.listWebText(bundle: .strings(for: fr), locale: fr),
                       "Quand aucun relais ne répond, Barking télécharge une liste signée de relais sur www.nakocorp.com. GitHub, qui héberge le site, voit alors ton adresse IP et peut en déduire que tu utilises Barking. Désactivée, la liste ne vient que des relais.")
        XCTAssertEqual(Bundle.strings(for: fr).localizedString(forKey: "Backup relay list", value: nil, table: nil), "Liste de secours")
    }

    // MARK: Texts

    func testTroubleAndCheckTexts() {
        let en = Locale(identifier: "en"), fr = Locale(identifier: "fr")
        func said(_ t: NetworkModel.Trouble, _ l: Locale) -> String { t.text(bundle: .strings(for: l), locale: l) }
        func said(_ c: NetworkModel.AddCheck, _ l: Locale) -> String? { c.text(bundle: .strings(for: l), locale: l) }
        XCTAssertEqual(said(.offline, en), "No internet connection")
        XCTAssertEqual(said(.offline, fr), "Pas de connexion internet")
        XCTAssertEqual(said(.connection, en), "Check your connection")
        XCTAssertEqual(said(.connection, fr), "Vérifie ta connexion")
        XCTAssertEqual(said(.relaysSilent, en), "Internet works, but no relay answers. This network may block them, or they are down. Try another network first.")
        XCTAssertEqual(said(.relaysSilent, fr), "Internet fonctionne, mais aucun relais ne répond. Ce réseau les bloque peut-être, ou ils sont en panne. Essaie d’abord un autre réseau.")
        XCTAssertEqual(said(.answers, en), "This relay answers")
        XCTAssertEqual(said(.answers, fr), "Ce relais répond")
        XCTAssertEqual(said(.silent, en), "This relay does not answer")
        XCTAssertEqual(said(.silent, fr), "Ce relais ne répond pas")
        XCTAssertEqual(said(.nobodyAnswers, en), "Relay added. No relay answers for now, check your connection.")
        XCTAssertEqual(said(.nobodyAnswers, fr), "Relais ajouté. Aucun relais ne répond pour l’instant, vérifie ta connexion.")
        XCTAssertNil(said(.refused, en))
        let table = Bundle.strings(for: fr)
        XCTAssertEqual(table.localizedString(forKey: "Looking for other relays…", value: nil, table: nil), "Recherche d’autres relais…")
        XCTAssertEqual(table.localizedString(forKey: "Checking…", value: nil, table: nil), "Vérification…")
    }
}
