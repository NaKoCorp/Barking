import BarkingKit
import Foundation

/// The moderation key the app pins (anti-abuse spec §5.2): NakoCorp's
/// 1216-byte hybrid public key, in hex in `BarkingModerationPublic`, as the
/// relay's is in `BarkingRelaySealPublic`. Without it (until the key is
/// made, plan K.2) a report is the plain e-mail of `ContactReport`.
enum ModerationKey {
    static let length = 1216

    static func current(info: [String: Any] = Bundle.main.infoDictionary ?? [:],
                        arguments: [String] = ProcessInfo.processInfo.arguments) -> Data? {
        #if BARKING_DEV
        // UI tests: a stand-in key; `UITestDeliveries` builds the file.
        if arguments.contains("-BarkingUITestModerationKey") { return Data(repeating: 0x5E, count: length) }
        // Any other UI test run takes the plain e-mail, whatever key the
        // build carries (Configs/Moderation.xcconfig, Local.xcconfig): the
        // key must not change what tests see.
        if arguments.contains(where: { $0.hasPrefix("-BarkingUITest") }) { return nil }
        #endif
        guard let hex = info["BarkingModerationPublic"] as? String, let key = bytes(hex: hex),
              key.count == length else { return nil }
        return key
    }

    private static func bytes(hex: String) -> Data? {
        let chars = Array(hex.utf8)
        guard chars.count.isMultiple(of: 2) else { return nil }
        var out = Data(capacity: chars.count / 2)
        var i = 0
        while i < chars.count {
            guard let hi = nibble(chars[i]), let lo = nibble(chars[i + 1]) else { return nil }
            out.append(hi << 4 | lo)
            i += 2
        }
        return out
    }

    private static func nibble(_ c: UInt8) -> UInt8? {
        switch c {
        case UInt8(ascii: "0")...UInt8(ascii: "9"): c - UInt8(ascii: "0")
        case UInt8(ascii: "a")...UInt8(ascii: "f"): c - UInt8(ascii: "a") + 10
        case UInt8(ascii: "A")...UInt8(ascii: "F"): c - UInt8(ascii: "A") + 10
        default: nil
        }
    }
}

/// What is reported: a contact (its received messages may go with it) or a
/// contact request (its card and the proof of its invitation, spec §5.1).
enum ReportTarget: Equatable {
    case contact(fingerprint: String)
    case request(fingerprint: String)

    var fingerprint: String {
        switch self {
        case .contact(let fp), .request(let fp): fp
        }
    }
}

/// The report sheet (anti-abuse spec §5.1): the reason, the messages to
/// attach (none chosen at first), then the exact list of what leaves and
/// the consent that NakoCorp reads them. Nothing leaves before the person
/// sends the e-mail: the file is built in memory, at the last step.
@MainActor @Observable
final class ReportModel {
    enum Step: Int, Comparable {
        case reason, messages, recap
        static func < (a: Step, b: Step) -> Bool { a.rawValue < b.rawValue }
    }

    let target: ReportTarget
    private let core: CoreService
    private let key: Data
    var step = Step.reason
    var category: ReportCategory?
    private(set) var messages: [ReportableMessage] = []
    private(set) var selection: Set<Int64> = []
    /// "I agree that NakoCorp reads these messages": the last step's gate.
    var consent = false
    /// "Report and block": the block follows the e-mail.
    var alsoBlock: Bool
    /// The reported contact's device names (its card carries them).
    private(set) var devices: [String] = []
    private(set) var myFingerprint = ""
    private(set) var loaded = false
    private(set) var building = false
    private(set) var buildFailed = false

    init(target: ReportTarget, core: CoreService, key: Data, alsoBlock: Bool = false) {
        self.target = target
        self.core = core
        self.key = key
        self.alsoBlock = alsoBlock
    }

    /// The steps this report goes through: a request has no message to attach.
    var steps: [Step] {
        if case .request = target { return [.reason, .recap] }
        return [.reason, .messages, .recap]
    }

    /// "Step 2 of 3".
    var position: (index: Int, count: Int) { ((steps.firstIndex(of: step) ?? 0) + 1, steps.count) }

    func load() async {
        myFingerprint = (try? await core.fingerprint()) ?? ""
        if case .contact(let fp) = target {
            messages = (try? await core.reportableMessages(fp)) ?? []
            devices = ((try? await core.contactDevices(fp)) ?? []).map(\.name).filter { !$0.isEmpty }
        }
        loaded = true
    }

    func toggle(_ id: Int64) {
        guard messages.contains(where: { $0.id == id }) else { return }
        if !selection.insert(id).inserted { selection.remove(id) }
    }

    /// The messages chosen, in the order they came.
    var chosen: [ReportableMessage] { messages.filter { selection.contains($0.id) } }

    var canContinue: Bool {
        switch step {
        case .reason: category != nil
        case .messages: true
        case .recap: consent && !building && category != nil
        }
    }

    func next() {
        guard canContinue, let i = steps.firstIndex(of: step), i + 1 < steps.count else { return }
        step = steps[i + 1]
    }

    /// False on the first step: the sheet closes instead.
    @discardableResult
    func back() -> Bool {
        guard let i = steps.firstIndex(of: step), i > 0 else { return false }
        step = steps[i - 1]
        return true
    }

    /// The sealed file, built now, in memory; nil when it could not be.
    func build() async -> ReportFile? {
        guard step == .recap, canContinue, let category else { return nil }
        building = true
        buildFailed = false
        defer { building = false }
        let ids = chosen.map(\.id)
        let file: ReportFile?
        switch target {
        case .contact(let fp): file = try? await core.buildReport(fp, messages: ids, category: category, moderationPublic: key)
        case .request(let fp): file = try? await core.buildRequestReport(fp, category: category, moderationPublic: key)
        }
        if file == nil { buildFailed = true }
        return file
    }

    // MARK: Words

    static let categories: [ReportCategory] = [.illegal, .harassment, .intimateImages, .spam, .other]

    static func title(_ category: ReportCategory, bundle: Bundle = .main, locale: Locale = .current) -> String {
        switch category {
        case .illegal: String(localized: "Illegal content", bundle: bundle, locale: locale)
        case .harassment: String(localized: "Harassment or threats", bundle: bundle, locale: locale)
        case .intimateImages: String(localized: "Intimate images shared without consent", bundle: bundle, locale: locale)
        case .spam: String(localized: "Spam", bundle: bundle, locale: locale)
        case .other: String(localized: "Something else", bundle: bundle, locale: locale)
        }
    }

    /// "Photo · 2.3 MB · not attached": what an attachment is, never its content.
    static func attachmentLine(_ a: ReportAttachment, bundle: Bundle = .main, locale: Locale = .current) -> String {
        let kind: String = switch a.kind {
        case 1: String(localized: "GIF", bundle: bundle, locale: locale)
        case 2: String(localized: "Sticker", bundle: bundle, locale: locale)
        case 5: String(localized: "Photo", bundle: bundle, locale: locale)
        case 6: String(localized: "Video", bundle: bundle, locale: locale)
        case 7: String(localized: "Voice message", bundle: bundle, locale: locale)
        case 8: a.fileName ?? String(localized: "File", bundle: bundle, locale: locale)
        default: String(localized: "Attachment", bundle: bundle, locale: locale)
        }
        let notAttached = String(localized: "not attached", bundle: bundle, locale: locale)
        guard a.size > 0 else { return [kind, notAttached].joined(separator: " · ") }
        return [kind, ByteText.size(a.size, bundle: bundle, locale: locale), notAttached].joined(separator: " · ")
    }

    /// A message as the lists show it: its text, then its attachments and
    /// reactions, each on a line.
    static func lines(_ m: ReportableMessage, bundle: Bundle = .main, locale: Locale = .current) -> [String] {
        var out: [String] = []
        if let text = m.text, !text.isEmpty { out.append(text) }
        if !m.emojis.isEmpty { out.append(m.emojis.joined(separator: " ")) }
        out += m.attachments.map { attachmentLine($0, bundle: bundle, locale: locale) }
        return out
    }

    /// When the sender sealed it: the date the report proves.
    static func date(_ m: ReportableMessage, locale: Locale = .current) -> String {
        Date(timeIntervalSince1970: TimeInterval(m.sentAt))
            .formatted(Date.FormatStyle(date: .abbreviated, time: .shortened, locale: locale))
    }

    /// One line of the recap, with the symbol that says what it is.
    struct RecapLine: Hashable {
        let symbol: String
        let text: String
    }

    /// The recap's list (spec §5.1 step 3): exactly what the file carries.
    func recap(bundle: Bundle = .main, locale: Locale = .current) -> [String] {
        recapLines(bundle: bundle, locale: locale).map(\.text)
    }

    func recapLines(bundle: Bundle = .main, locale: Locale = .current) -> [RecapLine] {
        var out = [RecapLine(symbol: "person.text.rectangle",
                             text: String(localized: "Their code: \(ContactReport.code(target.fingerprint))", bundle: bundle, locale: locale))]
        switch target {
        case .contact:
            if !devices.isEmpty {
                out.append(RecapLine(symbol: "iphone",
                                     text: String(localized: "The names of their devices: \(devices.joined(separator: ", "))",
                                                  bundle: bundle, locale: locale)))
            }
        case .request:
            out.append(RecapLine(symbol: "person.crop.rectangle",
                                 text: String(localized: "Their card, with the name they declare, and the proof of their invitation",
                                              bundle: bundle, locale: locale)))
        }
        if !myFingerprint.isEmpty {
            out.append(RecapLine(symbol: "person.crop.circle",
                                 text: String(localized: "Your code: \(ContactReport.code(myFingerprint))", bundle: bundle, locale: locale)))
        }
        if case .contact = target {
            out.append(RecapLine(symbol: "text.bubble",
                                 text: chosen.isEmpty
                                     ? String(localized: "No message", bundle: bundle, locale: locale)
                                     : String(localized: "\(chosen.count) messages in clear, with their dates", bundle: bundle, locale: locale)))
        }
        return out
    }

    /// The e-mail's body, in clear (spec §5.1): the code, the reason, and
    /// room for what happened. The file goes as an attachment.
    func mailBody(bundle: Bundle = .main, locale: Locale = .current) -> String {
        [String(localized: "Contact’s code: \(ContactReport.code(target.fingerprint))", bundle: bundle, locale: locale),
         String(localized: "Reason: \(category.map { Self.title($0, bundle: bundle, locale: locale) } ?? "")",
                bundle: bundle, locale: locale),
         "",
         String(localized: "Describe the problem here:", bundle: bundle, locale: locale),
         ""].joined(separator: "\n")
    }
}
