import BarkingKit
import Foundation

/// Every word and sentence a node is shown with (node transparency spec
/// §7.1 to §7.3), shared by the relays of the Network page and the node's
/// detail screen. A state is always a glyph and a word, never a colour
/// alone, and never a percentage.
enum NodeLabels {
    /// The language the texts are read in: the app's, or a forced one in tests.
    struct Lang {
        var bundle: Bundle
        var locale: Locale
        var timeZone: TimeZone = .current

        static var current: Lang { Lang(bundle: .main, locale: .current) }

        /// The table of `locale`'s language, so a screen follows the app's
        /// `\.locale` rather than the system's.
        static func of(_ locale: Locale) -> Lang { Lang(bundle: .strings(for: locale), locale: locale) }

        fileprivate func text(_ key: String.LocalizationValue) -> String {
            String(localized: key, bundle: bundle, locale: locale)
        }

        fileprivate var calendar: Calendar {
            var c = Calendar(identifier: .gregorian)
            c.timeZone = timeZone
            c.locale = locale
            return c
        }
    }

    /// A glyph state and its word.
    struct Line: Equatable {
        let state: StatusDot.State
        let text: String
    }

    // MARK: Names

    /// "A7KQ2M…X4Q": enough to tell two nodes apart, short enough for a row.
    static func shortId(_ id: String) -> String {
        id.count > 9 ? "\(id.prefix(6))…\(id.suffix(3))" : id
    }

    /// The host it declares, else its short identifier.
    static func name(_ node: NodeInfo) -> String {
        statedName(node) ?? shortId(node.id)
    }

    /// The host name the node declares itself, if any: free text from the
    /// node, never checked (only its network and country are).
    static func statedName(_ node: NodeInfo) -> String? {
        guard let host = node.origin?.asName.trimmingCharacters(in: .whitespaces), !host.isEmpty else { return nil }
        return host
    }

    /// Said under a name the node declares itself.
    static func statedNameNote(lang: Lang = .current) -> String {
        lang.text("name stated by the node")
    }

    /// Its declared country as an ISO code, else a dash (no flag, no emoji).
    /// An en dash: the app's copy keeps no em dash.
    static let noCountry = "–"

    static func country(_ node: NodeInfo) -> String {
        guard let code = node.origin?.country, code.count == 2 else { return noCountry }
        return code.uppercased()
    }

    /// How it came to this iPhone.
    static func originKind(_ kind: NodeOriginKind, lang: Lang = .current) -> String {
        switch kind {
        case .bootstrap: lang.text("provided with Barking")
        case .manual: lang.text("added by hand")
        case .fromCard: lang.text("from a contact's card")
        case .discovered: lang.text("found on the network")
        }
    }

    // MARK: Reliability (§7.3)

    static func reliabilityWord(_ r: Reliability, now: Date = .now, lang: Lang = .current) -> String {
        switch r {
        case .new: return lang.text("new")
        case .good: return lang.text("good")
        case .fair: return lang.text("fair (reliability)")
        case .weak: return lang.text("weak (reliability)")
        case .avoided(let until, _):
            let end = Date(timeIntervalSince1970: TimeInterval(until))
            // Avoided for days: an hour alone would read as today.
            if lang.calendar.isDate(end, inSameDayAs: now) {
                let time = end.formatted(Date.FormatStyle(date: .omitted, time: .shortened, locale: lang.locale,
                                                          timeZone: lang.timeZone))
                return lang.text("avoided until \(time)")
            }
            let day = end.formatted(Date.FormatStyle(locale: lang.locale, timeZone: lang.timeZone).day().month())
            return lang.text("avoided until \(day) (date)")
        }
    }

    /// The title of the relay's own page.
    static func reliabilityTitle(_ r: Reliability, now: Date = .now, lang: Lang = .current) -> String {
        switch r {
        case .new: lang.text("New relay")
        case .good: lang.text("Good reliability")
        case .fair: lang.text("Fair reliability")
        case .weak: lang.text("Weak reliability")
        case .avoided:
            // "Avoided until 14:00".
            reliabilityWord(r, now: now, lang: lang).prefix(1).uppercased(with: lang.locale)
                + reliabilityWord(r, now: now, lang: lang).dropFirst()
        }
    }

    /// The glyph of a reliability: amber once it falters, never red.
    static func reliabilityState(_ r: Reliability) -> StatusDot.State {
        switch r {
        case .new: .checking
        case .good: .ok
        case .fair, .weak, .avoided: .waiting
        }
    }

    /// The sentence always shown under the value, in plain words.
    static func reliabilitySentence(_ r: Reliability, lang: Lang = .current) -> String {
        switch r {
        case .new: lang.text("This iPhone hasn't exchanged enough with this relay to judge it yet.")
        case .good: lang.text("This relay has been answering your iPhone well lately.")
        case .fair:
            lang.text("This relay doesn't always answer. Your messages stay safe: they're also kept elsewhere.")
        case .weak:
            lang.text("This relay has often failed. Barking uses it less and hands your messages to others.")
        case .avoided(_, .messageLost):
            lang.text("A message left with this relay disappeared. Barking avoids it for now and will try again later.")
        case .avoided(_, .unreachable):
            lang.text("This relay stopped answering. Barking avoids it for now and will try again later.")
        }
    }

    // MARK: Latency, fill, push link

    /// rapide under 100 ms, correct under 300 ms, lent beyond.
    static func latencyWord(ms: UInt32, lang: Lang = .current) -> String {
        switch ms {
        case ..<100: lang.text("fast")
        case ..<300: lang.text("okay")
        default: lang.text("slow")
        }
    }

    static func milliseconds(_ ms: UInt32, lang: Lang = .current) -> String {
        lang.text("\(Int(ms)) ms")
    }

    /// "38 ms · rapide".
    static func latency(ms: UInt32, lang: Lang = .current) -> String {
        "\(milliseconds(ms, lang: lang)) · \(latencyWord(ms: ms, lang: lang))"
    }

    static func fillWord(_ tier: FillTierView, lang: Lang = .current) -> String {
        switch tier {
        case .low: lang.text("low")
        case .medium: lang.text("medium")
        case .high: lang.text("high")
        case .full: lang.text("full")
        }
    }

    /// Filled segments out of 4.
    static func fillSegments(_ tier: FillTierView) -> Int {
        switch tier {
        case .low: 1
        case .medium: 2
        case .high: 3
        case .full: 4
        }
    }

    /// Whether the node reaches the push relay that rings this iPhone.
    static func pushLinkLine(_ link: PushLinkView, lang: Lang = .current) -> Line {
        switch link {
        case .ok: Line(state: .ok, text: lang.text("reached"))
        case .failing: Line(state: .down, text: lang.text("unreachable"))
        case .unknown: Line(state: .checking, text: lang.text("not shared"))
        }
    }

    // MARK: Origin (§7.2)

    /// The list's short word for a declared origin.
    static func verdictWord(_ verdict: OriginVerdictView, lang: Lang = .current) -> Line {
        switch verdict {
        // The network (AS) and the country, not the name the node gives.
        case .matches: Line(state: .ok, text: lang.text("network and country verified"))
        case .mismatch: Line(state: .waiting, text: lang.text("doesn't match"))
        case .notReported, .notInBase, .noRecord: Line(state: .checking, text: lang.text("can't be checked"))
        }
    }

    /// The detail screen's line under the declared / observed table.
    static func verdictLine(_ verdict: OriginVerdictView, lang: Lang = .current) -> Line {
        switch verdict {
        case .matches:
            return Line(state: .ok, text: lang.text("Network and country verified"))
        case .mismatch(let declaredCountry, let observedCountry, let declaredAsn, let observedAsn):
            if declaredCountry != observedCountry {
                let declared = countryName(declaredCountry, lang: lang)
                let observed = countryName(observedCountry, lang: lang)
                return Line(state: .waiting, text: lang.text("Declared \(declared) · observed \(observed)"))
            }
            return Line(state: .waiting,
                        text: lang.text("Declared \("AS\(declaredAsn)") · observed \("AS\(observedAsn)")"))
        case .notReported:
            return Line(state: .checking, text: lang.text("Can't be checked · this node doesn't share its origin"))
        case .notInBase:
            return Line(state: .checking, text: lang.text("Can't be checked · address missing from the base"))
        case .noRecord:
            return Line(state: .checking, text: lang.text("Can't be checked · no address to compare"))
        }
    }

    /// Said under a mismatch.
    static func mismatchAdvice(lang: Lang = .current) -> String {
        lang.text("Address databases are sometimes behind. If the gap stays, you can block this node.")
    }

    /// "France", else the code itself.
    static func countryName(_ code: String, lang: Lang = .current) -> String {
        lang.locale.localizedString(forRegionCode: code) ?? code
    }

    // MARK: Times and counts

    /// `last_seen` is rounded to the hour on purpose: never a minute.
    static func lastSeen(_ seconds: UInt64, now: Date, lang: Lang = .current) -> String {
        guard seconds > 0 else { return lang.text("never") }
        let at = Date(timeIntervalSince1970: TimeInterval(seconds))
        let hours = Int(now.timeIntervalSince(at) / 3_600)
        if hours < 1 { return lang.text("less than an hour ago") }
        let calendar = lang.calendar
        if calendar.isDate(at, inSameDayAs: now) { return lang.text("\(hours) h ago") }
        if let yesterday = calendar.date(byAdding: .day, value: -1, to: now),
           calendar.isDate(at, inSameDayAs: yesterday) { return lang.text("yesterday") }
        return at.formatted(Date.FormatStyle(locale: lang.locale, timeZone: lang.timeZone).day().month().year())
    }

    static func subscriptions(_ n: Int, lang: Lang = .current) -> String {
        lang.text("\(n) subscriptions")
    }

    /// The question of "Restore the default nodes" (§7.1).
    static func resetMessage(_ n: Int, lang: Lang = .current) -> String {
        lang.text("The \(n) nodes that came with Barking and that you removed come back to the list. Blocked nodes stay blocked.")
    }

    // MARK: The detail screen (§7.2)

    /// "Ce qu'il fait" when the node gave no report.
    static func notShared(olderThan05: Bool, lang: Lang = .current) -> String {
        olderThan05 ? lang.text("not shared · node version older than 0.5") : lang.text("not shared")
    }

    /// "Ce qu'il fait" for a node this device never reached: not asked yet.
    static func notAsked(lang: Lang = .current) -> String {
        lang.text("not asked yet · pull down to ask the node")
    }

    /// "0.5.0 · protocole 5 · en ligne depuis 3 j": what the node says of itself.
    static func version(_ r: NodeReportView, lang: Lang = .current) -> String {
        let hours = r.uptimeSecs / 3_600
        let up = switch hours {
        case 0: lang.text("online for less than an hour")
        case ..<48: lang.text("online for \(Int(hours)) h")
        default: lang.text("online for \(Int(hours / 24)) d")
        }
        return [r.software.isEmpty ? nil : r.software, lang.text("protocol \(Int(r.protocol))"), up]
            .compactMap { $0 }.joined(separator: " · ")
    }

    /// The confirmation of "Block this node" (§7.4), with the guard-rail of
    /// §6.4 when fewer than 3 usable nodes would be left.
    /// `countUnknown`: the usable nodes left could not be counted; the
    /// warning stays, without a number (fail closed).
    static func blockMessage(usableLeft: Int?, countUnknown: Bool = false, lang: Lang = .current) -> String {
        let base = lang.text("Barking stops talking to it at once. What it keeps for you will only be picked up through the other copies. The wake-ups set on it stop.")
        if countUnknown {
            return "\(base)\n\n\(lang.text("Barking could not count the usable nodes that would be left: your messages may be kept in fewer places than usual."))"
        }
        guard let n = usableLeft else { return base }
        let warning = switch n {
        case ...0: lang.text("No usable node would be left: your messages could no longer leave this iPhone.")
        case 1: lang.text("Only 1 usable node would be left: your messages would be kept in fewer places than usual.")
        default: lang.text("Only \(n) usable nodes would be left: your messages would be kept in fewer places than usual.")
        }
        return "\(base)\n\n\(warning)"
    }

    /// The confirmation of "Remove".
    static func removeMessage(_ kind: NodeOriginKind, lang: Lang = .current) -> String {
        kind == .bootstrap
            ? lang.text("It no longer comes back at launch. “Restore the default nodes” brings it back.")
            : lang.text("Its address is forgotten. If the network finds it again, it comes back as an ordinary node.")
    }

    // MARK: Explanations (§7.3)

    static func explainTitle(_ topic: ExplainTopic, lang: Lang = .current) -> String {
        switch topic {
        case .reliability: lang.text("How Barking judges a relay")
        case .latency: lang.text("Latency")
        case .origin: lang.text("Where it runs")
        case .fill: lang.text("Fill")
        case .subscriptions: lang.text("Subscriptions")
        case .pushLink: lang.text("Push relay")
        case .mySubscriptions: lang.text("My subscriptions")
        }
    }

    /// How many of the subscriptions a relay holds this iPhone is
    /// withdrawing: counted until the relay confirms, but not relied on.
    enum Withdrawn: Equatable {
        case none, some, all

        init(_ node: NodeInfo) {
            self = node.myLeaving == 0 ? .none : node.myLeaving < node.mySubscriptions ? .some : .all
        }
    }

    /// The paragraphs of an ⓘ sheet, in plain words: what it means for the
    /// user's messages, never the mechanism.
    static func explainText(_ topic: ExplainTopic, mismatch: Bool = false, unknownPushLink: Bool = false,
                            withdrawn: Withdrawn = .none, lang: Lang = .current) -> [String] {
        switch topic {
        case .reliability:
            return [lang.text("Each time your iPhone leaves or picks up a message, it notes whether the relay answered and whether it kept what it was given. This judgement is made by your iPhone alone: it is sent to no one, and another phone may see the same relay differently."),
                    lang.text("A relay that fails loses your iPhone's trust, then slowly wins it back over time. Your messages are always left with several relays at once: one unreliable relay is not enough to lose one.")]
        case .latency:
            return [lang.text("The time this relay takes to answer your iPhone. The lower it is, the faster your messages leave.")]
        case .origin:
            let text = lang.text("The host and the country are announced by the relay itself. Your iPhone compares them with its own list of addresses, without asking anyone.")
            return mismatch ? [text, mismatchAdvice(lang: lang)] : [text]
        case .fill:
            return [lang.text("The room this relay still has to keep messages. When it is full, Barking uses others.")]
        case .subscriptions:
            return [lang.text("How many phones this relay can still alert when a message arrives.")]
        case .pushLink:
            let text = lang.text("The service that rings your iPhone when a message is waiting for you. “Reached” means this relay manages to alert it.")
            return unknownPushLink
                ? [text, lang.text("This relay checks that service by itself every few minutes and has not been able to tell yet.")]
                : [text]
        case .mySubscriptions:
            let alert = lang.text("This relay will alert you as soon as a message reaches you there.")
            switch withdrawn {
            case .none: return [alert]
            case .some:
                return [alert, lang.text("It has not confirmed yet that it dropped some older subscriptions. They stay counted here until it does, or until they expire.")]
            case .all:
                return [lang.text("Barking no longer relies on this relay to alert you. It has not confirmed yet that it dropped your subscriptions: Barking asks it again at each sync, and they expire by themselves within 9 days.")]
            }
        }
    }

    // MARK: The row (§7.1)

    /// The texts of one row of the list, and the one sentence VoiceOver
    /// reads for it.
    struct Row {
        let name: String
        /// How reliable it is, in a word.
        let reliability: String
        /// "FR · 38 ms · fast": its country and its latency, or a dash and
        /// "latency not measured yet".
        let place: String
        let verdict: Line?
        /// "wakes · 3 subscriptions" when it holds wake-ups of mine.
        let extras: String?
        let accessibilityLabel: String

        init(_ node: NodeInfo, now: Date = .now, lang: Lang = .current) {
            name = NodeLabels.name(node)
            let word = NodeLabels.reliabilityWord(node.reliability, now: now, lang: lang)
            reliability = word
            let ms = node.latencyMs.map { NodeLabels.milliseconds($0, lang: lang) }
            place = [NodeLabels.country(node), node.latencyMs.map { NodeLabels.latency(ms: $0, lang: lang) }
                ?? lang.text("latency not measured yet")].joined(separator: " · ")
            verdict = node.origin.map { NodeLabels.verdictWord($0.verdict, lang: lang) }
            // Those this iPhone relies on, not those being withdrawn.
            let current = Int(node.mySubscriptions) - Int(node.myLeaving)
            let subs = current > 0 ? NodeLabels.subscriptions(current, lang: lang) : nil
            extras = subs.map { "\(lang.text("wakes")) · \($0)" }
            let country = node.origin.map { NodeLabels.countryName($0.country, lang: lang) }
                ?? lang.text("origin unknown")
            accessibilityLabel = [country, name, lang.text("reliability \(word)"), ms, verdict?.text,
                                  subs.map { "\(lang.text("wakes")), \($0)" }]
                .compactMap { $0 }.joined(separator: ", ")
        }
    }
}
