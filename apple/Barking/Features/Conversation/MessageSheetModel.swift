import BarkingKit
import Foundation
import Observation
import SwiftUI

/// The message sheet (spec Lot M §6.4): a sent message's delivery timeline,
/// the contact's devices, my copies, Retry and Delete; a received message's
/// path; a message sent from another of my devices says it is tracked there.
/// It follows its message while open and closes when it is deleted elsewhere.
@MainActor @Observable
final class MessageSheetModel {
    /// One step of the timeline, in words (tests read them in both languages).
    struct Line: Equatable {
        let id: String
        /// nil: a neutral dot (sealed).
        let glyph: DeliveryState?
        let title: String
        /// nil: "not recorded" on a done step, "not yet" ahead.
        let at: Date?
        var detail: String?
        let phase: DeliveryTimeline.Phase
        /// The detail says what a relay could see (the purple rule).
        var privacy = false
        /// Part of the title VoiceOver spells out (a relay id).
        var spelled: String?
    }

    /// One of the contact's devices.
    struct DeviceRow: Equatable, Identifiable {
        let id: String
        let name: String
        /// "received 14:05", "on the network 14:03", "pending", "not delivered".
        let status: String
        let state: DeliveryState
    }

    enum Content: Equatable {
        case loading
        /// Sent from this iPhone: the delivery is known.
        case sent
        /// My album not sent yet (`AlbumPhase.awaitsUpload`): no delivery
        /// until the core seals it.
        case sending
        /// Sent from another of my devices: its delivery is tracked there.
        case sentElsewhere
        case received
        /// The read failed (§6.4 "Erreur de lecture").
        case unavailable
    }

    /// Why the sheet closes on its own.
    enum Exit: Equatable {
        /// Deleted from here; the banner the conversation shows, if any (§6.7).
        case deleted(DeleteBanner.Message?)
        /// Deleted elsewhere in the app (§9).
        case removedElsewhere
    }

    typealias Notice = ConversationModel.Notice

    /// Messages expire this long after sealing: the core's lifetime
    /// (`DEFAULT_TTL_SECS`), never a number written here.
    static let lifetime = TimeInterval(messageLifetimeSecs())
    /// The lifetime in whole days, for the texts.
    static var lifetimeDays: Int { Int(lifetime / 86_400) }

    private let core: CoreService
    let messageId: Int64
    let contact: String
    let contactName: String
    private(set) var content: Content = .loading
    private(set) var exit: Exit?
    /// A warning in the sheet (deletion or retry failed).
    private(set) var notice: Notice?
    private(set) var quote = ""
    /// The message is a media of this kind number: its quote is the kind's
    /// name, not the core's English text.
    private(set) var quoteMediaKind: UInt8?

    /// What the quote card shows, in the language of `bundle`: the text, or
    /// a media's kind.
    func quoteText(bundle: Bundle = .main, locale: Locale = .current) -> String {
        quoteMediaKind.map { MediaKind.previewName($0, bundle: bundle, locale: locale) } ?? quote
    }
    private(set) var outgoing = true
    /// The message's attachments, in album order (empty for a plain message).
    private(set) var attachments: [AttachmentInfo] = []
    /// The `.transfers` ticks read the message once at a time.
    @ObservationIgnored private let transferTicks = CoalescedRefresh()

    /// One line of the transfer section: its text, and the same in words for
    /// VoiceOver.
    struct TransferRow: Equatable {
        let text: String
        let spoken: String
    }

    /// The details' section for the message's attachments: the signature,
    /// then (mine) what was removed and the compression, or "Sent as is"
    /// for files alone. nil without any.
    struct TransferSection: Equatable {
        let title: String
        let lines: [TransferRow]
    }

    func transferSection(now: Date = .now, bundle: Bundle = .main, locale: Locale = .current,
                         timeZone: TimeZone = .current) -> TransferSection? {
        guard !attachments.isEmpty else { return nil }
        var lines = [TransferRow(
            text: TransferLine.signature(attachments, outgoing: outgoing, now: now, bundle: bundle, locale: locale, timeZone: timeZone),
            spoken: TransferLine.spokenSignature(attachments, outgoing: outgoing, now: now, bundle: bundle, locale: locale, timeZone: timeZone))]
        if outgoing, attachments.allSatisfy({ $0.kind == .file }) {
            // A file goes as is: nothing removed, nothing compressed (partie F).
            let asIs = String(localized: "Sent as is", bundle: bundle, locale: locale)
            lines.append(TransferRow(text: asIs, spoken: asIs))
        } else if outgoing {
            // The union of what each file lost.
            if let removed = TransferLine.metadata(attachments.reduce(0) { $0 | $1.stripped }, bundle: bundle, locale: locale) {
                lines.append(TransferRow(text: removed, spoken: removed))
            }
            let originals = attachments.compactMap(\.originalBytes)
            if originals.count == attachments.count {
                let (before, sent) = (originals.reduce(0, +), attachments.reduce(0) { $0 + $1.size })
                lines.append(TransferRow(text: TransferLine.sizes(original: before, sent: sent, bundle: bundle, locale: locale),
                                         spoken: TransferLine.spokenSizes(original: before, sent: sent, bundle: bundle, locale: locale)))
            }
        }
        return TransferSection(title: TransferLine.title(attachments, bundle: bundle, locale: locale), lines: lines)
    }
    /// An ephemeral's delay (seconds), first sighting and planned erasure
    /// (Unix seconds); nil for a plain message.
    private(set) var ttl: UInt32?
    private(set) var seenAt: UInt64?
    private(set) var expireAt: UInt64?
    private(set) var sheet: MessageDelivery?
    /// My reactions on this message and the send of that set toward the
    /// contact; nil when none is tracked. It covers the contact send only:
    /// `ownCopies.total` can be 0 after a retry, which is not "no copies".
    private(set) var reaction: ReactionDelivery?
    private(set) var lines: [Line] = []
    private(set) var devices: [DeviceRow] = []
    /// "Received on 1 of 2 devices." above the device rows.
    private(set) var devicesSentence: String?
    /// "Copy for your other devices: left at 14:02." or "…: pending.", nil
    /// without a linked device.
    private(set) var ownCopies: String?
    /// My other linked devices: the deletion goes to all of them, and the
    /// confirmation's title says so.
    private(set) var otherDevices = 0
    /// The received message's path (`PathStops` rows).
    private(set) var path: PathModel?
    private var retrying = false
    private var retryingReaction = false
    private var deleting = false

    init(core: CoreService, messageId: Int64, contact: String, contactName: String) {
        self.core = core
        self.messageId = messageId
        self.contact = contact
        self.contactName = contactName
    }

    var delivery: Delivery? { sheet?.delivery }

    /// The timeline, for `DeliveryTimeline`.
    var steps: [DeliveryTimeline.Step] { lines.map(Self.step) }

    /// The contact has more than one device: the sheet lists them.
    var showsDevices: Bool { devices.count > 1 }

    /// The §7.4 case, from the delivery shown.
    var confirmation: DeleteConfirmation {
        DeleteConfirmation(outgoing: outgoing, delivery: content == .sentElsewhere ? nil : delivery,
                           awaitsUpload: content == .sending)
    }

    func confirmationTitle(bundle: Bundle = .main, locale: Locale = .current) -> String {
        confirmation.title(otherDevices: otherDevices, bundle: bundle, locale: locale)
    }

    func confirmationMessage(bundle: Bundle = .main, locale: Locale = .current) -> String {
        confirmation.message(name: contactName, bundle: bundle, locale: locale)
    }

    /// "Expired at 11:50. Checking with the relays at the next sync." (or
    /// "… Couldn’t be confirmed with the relays." once no sync checks it) at
    /// `date` (the view asks again each minute, §6.4).
    func verdict(at date: Date) -> String? {
        delivery.flatMap { Self.verdictPending($0, now: date) }
    }

    /// The sky has begun its story, which is told once: it does not play
    /// again when it comes back after a read that failed.
    var pathTold = false

    /// What the sky above the delivery may say at `now` (the view asks again
    /// each minute). nil while there is nothing recorded to draw.
    func pathSky(now: Date) -> PathSky? {
        switch content {
        case .sent: sheet.flatMap { PathSky.sent($0, now: now, lifetime: Self.lifetime) }
        case .received: path.flatMap { PathSky.received($0.steps) }
        case .loading, .sending, .sentElsewhere, .unavailable: nil
        }
    }

    /// The contact has not accepted my invitation and the message is on
    /// the network: the legend reads "Awaiting acceptance" there (spec
    /// §10). Not delivered keeps its word and its Retry.
    var awaitingAcceptance: Bool { sheet?.awaitingAcceptance == true && delivery?.state == .onNetwork }

    /// The current state's word, as the legend says it.
    func stateWord(bundle: Bundle = .main, locale: Locale = .current) -> String? {
        delivery?.state.wordString(awaitingAcceptance: awaitingAcceptance, bundle: bundle, locale: locale)
    }

    /// "No device of Alice confirmed receipt. A rescue copy prepared on
    /// Nov 27 at 14:02 has left: …", under the timeline of a rescued message.
    /// The view asks each minute, with `now` at the end of that minute.
    func rescueVerdict(at now: Date, bundle: Bundle = .main, locale: Locale = .current, timeZone: TimeZone = .current) -> String? {
        sheet.flatMap {
            Self.rescueVerdict($0, contactName: contactName, now: now, bundle: bundle, locale: locale, timeZone: timeZone)
        }
    }

    var canRetry: Bool { content == .sent && delivery?.state == .notDelivered }

    /// "Your reaction · ❤️ 👍", or "Your reaction · removed" for an empty set.
    func reactionTitle(bundle: Bundle = .main, locale: Locale = .current) -> String? {
        guard let reaction else { return nil }
        if reaction.emojis.isEmpty {
            return String(localized: "Your reaction · removed", bundle: bundle, locale: locale)
        }
        let emojis = reaction.emojis.joined(separator: " ")
        return String(localized: "Your reaction · \(emojis)", bundle: bundle, locale: locale)
    }

    /// The send of my reaction as the message's own step rows (sealed,
    /// deposited, received on n of m devices, or the not-delivered stop).
    var reactionSteps: [DeliveryTimeline.Step] {
        guard let reaction else { return [] }
        let md = MessageDelivery(messageId: reaction.messageId, delivery: reaction.delivery,
                                 devices: reaction.devices, relays: reaction.relays, ownCopies: reaction.ownCopies)
        return Self.lines(for: md, sealedSize: reaction.relays.map(\.size).filter { $0 > 0 }.max(),
                          contactName: contactName).map(Self.step)
    }

    /// An ephemeral's Details (spec deletion/ephemeral §5.5): its delay, and
    /// when it is erased; "After reading" while it is not seen (`expireAt`
    /// is then only the 7-day ceiling). nil for a plain message.
    func ephemeralDetails(now: Date = .now, bundle: Bundle = .main, locale: Locale = .current,
                          timeZone: TimeZone = .current) -> EphemeralDetails? {
        guard let ttl else { return nil }
        let delay = EphemeralDetails.Row(
            title: String(localized: "Disappears after", bundle: bundle, locale: locale),
            value: EphemeralDelay(seconds: ttl).shortLabel(bundle: bundle, locale: locale))
        let at: String
        if seenAt != nil, let expireAt {
            let date = Date(timeIntervalSince1970: TimeInterval(expireAt))
            var calendar = Calendar(identifier: .gregorian)
            calendar.timeZone = timeZone
            at = calendar.isDate(date, inSameDayAs: now)
                ? Self.clock(date, locale: locale, timeZone: timeZone)
                : Self.dayAndTime(date, bundle: bundle, locale: locale, timeZone: timeZone)
        } else {
            at = String(localized: "After reading", bundle: bundle, locale: locale)
        }
        return EphemeralDetails(delay: delay,
                                erase: .init(title: String(localized: "Disappears at", bundle: bundle, locale: locale),
                                             value: at))
    }

    /// The reaction's last send did not leave: offer to send it again.
    var canRetryReaction: Bool { reaction?.delivery.state == .notDelivered }

    // MARK: Loading

    func load() async {
        do {
            guard let message = try await core.messages(with: contact).first(where: { $0.id == messageId }) else {
                close(.removedElsewhere)
                return
            }
            quote = message.body
            quoteMediaKind = message.media?.kind ?? message.mediaUnavailable?.kind
            outgoing = message.outgoing
            attachments = message.attachments
            ttl = message.ttlSecs
            seenAt = message.seenAt
            expireAt = message.expireAt
            await loadReaction()
            otherDevices = ((try? await core.myDevices()) ?? []).filter { !$0.thisDevice }.count
            if !message.outgoing {
                let path = self.path ?? PathModel(core: core, messageId: messageId, contact: contact,
                                                  contactName: contactName)
                await path.load()
                self.path = path
                content = .received
                return
            }
            guard let sheet = try await core.messageDelivery(messageId) else {
                show(nil, route: [])
                content = AlbumPhase.awaitsUpload(message.attachments) ? .sending : .sentElsewhere
                return
            }
            let route = (try? await core.messageRoute(messageId)) ?? []
            show(sheet, route: route)
            content = .sent
        } catch {
            content = .unavailable
        }
    }

    /// `.messages` of this contact reloads (it may have absorbed a state
    /// change); a `.delivery` naming this message refreshes it.
    func handle(_ change: CoreChange) async {
        guard exit == nil else { return }
        switch change {
        // A sent message with its summary refreshes its own row (which also
        // tells a deletion); anything else reads the message again.
        case .messages(let c) where c == contact:
            if content == .sent { await refresh() } else { await load() }
        case .delivery(let c, let ids) where c == contact && ids.contains(messageId): await refresh()
        // Its time was up: it left this iPhone like a deletion elsewhere.
        case .expired(let ids) where ids.contains(messageId): close(.removedElsewhere)
        // My album uploading: its progress, then its delivery once sealed;
        // one read at a time however fast the ticks come (final review M4).
        case .transfers where content == .sending: await transferTicks.run { await load() }
        default: break
        }
    }

    /// Fresh delivery of this message; gone means deleted elsewhere.
    func refresh() async {
        guard let update = try? await core.deliveriesOf([messageId]).first else { return }
        if update.removed {
            close(.removedElsewhere)
            return
        }
        await loadReaction()
        guard outgoing, let sheet = try? await core.messageDelivery(messageId) else { return }
        let route = (try? await core.messageRoute(messageId)) ?? []
        show(sheet, route: route)
        content = .sent
    }

    /// A failed read keeps the previous value (the Resend button must not
    /// vanish on a transient error); a successful nil clears it.
    private func loadReaction() async {
        do { reaction = try await core.reactionDelivery(messageId) } catch {}
    }

    private func show(_ sheet: MessageDelivery?, route: [RouteStepInfo]) {
        self.sheet = sheet
        guard let sheet else {
            lines = []
            devices = []
            devicesSentence = nil
            ownCopies = nil
            return
        }
        let size = route.filter { $0.step == "sealed" && !$0.own }.compactMap(\.size).max()
            ?? sheet.relays.map(\.size).filter { $0 > 0 }.max()
        lines = Self.lines(for: sheet, sealedSize: size, contactName: contactName)
        devices = Self.deviceRows(sheet.devices)
        devicesSentence = Self.devicesSentence(sheet.delivery)
        let copyLeft = route.first { $0.own && $0.step == "deposited" }.map { Date(timeIntervalSince1970: TimeInterval($0.at)) }
        ownCopies = Self.ownCopiesLine(sheet.ownCopies, leftAt: copyLeft)
    }

    #if DEBUG
    /// Previews and renders: a sent message shown as if loaded.
    func preload(quote: String, sheet: MessageDelivery?, route: [RouteStepInfo] = []) {
        self.quote = quote
        outgoing = true
        show(sheet, route: route)
        content = sheet == nil ? .sentElsewhere : .sent
    }
    #endif

    private func close(_ why: Exit) {
        if exit == nil { exit = why }
    }

    // MARK: Actions

    /// Sends the not delivered message again; the sheet follows at once.
    func retry() async {
        guard canRetry, !retrying else { return }
        retrying = true
        defer { retrying = false }
        notice = nil
        do {
            try await core.retryMessage(messageId, contact: contact)
        } catch BarkingError.NoSession {
            notice = .noReachableDevice(name: contactName)
        } catch BarkingError.StaleCard {
            notice = .staleCard
        } catch {
            // NothingToRetry: it moved meanwhile; the refresh shows where.
        }
        await refresh()
    }

    /// Sends my reactions on this message to the contact again; the sheet
    /// follows at once. Whatever the error, the banner says the resend failed
    /// (the reaction itself stays saved).
    func retryReaction() async {
        guard !retryingReaction else { return }
        retryingReaction = true
        defer { retryingReaction = false }
        notice = nil
        do {
            try await core.retryReactions(messageId, contact: contact)
        } catch BarkingError.StaleCard {
            notice = .staleCard
        } catch {
            notice = .reactionResendFailed
        }
        await refresh()
    }

    /// Deletes the message; `shown` is the delivery the confirmation showed
    /// (its text wins over a change meanwhile, §9). The sheet then closes,
    /// and the conversation says what really happened (§6.7).
    func delete(shown: Delivery?) async {
        guard !deleting, exit == nil else { return }
        deleting = true
        defer { deleting = false }
        notice = nil
        do {
            let outcome = try await core.deleteMessage(messageId)
            var banner: DeleteBanner.Message?
            if outgoing, content == .sent, let shown {
                // The device counts come from the deletion's own transaction.
                banner = DeleteBanner.message(shown: shown.state, outcome: outcome, contactName: contactName,
                                              devices: (left: Int(outcome.devicesLeft), total: Int(outcome.devicesTotal)))
            }
            close(.deleted(banner))
        } catch {
            notice = .deleteFailed
        }
    }

    // MARK: Texts (§7.2)

    /// The timeline of a sent message, top to bottom (§6.4 point 3).
    static func lines(for md: MessageDelivery, sealedSize: UInt32?, contactName: String,
                      bundle: Bundle = .main, locale: Locale = .current, timeZone: TimeZone = .current,
                      now: Date = .now) -> [Line] {
        let d = md.delivery
        let date = { (s: UInt64) in Date(timeIntervalSince1970: TimeInterval(s)) }
        var out: [Line] = []

        let devices = Int(d.devices)
        let sealedDetail: String = if let sealedSize, sealedSize > 0 {
            String(localized: "\(devices) devices · \(ByteSize.kilobytes(UInt64(sealedSize), bundle: bundle, locale: locale))",
                   bundle: bundle, locale: locale)
        } else {
            String(localized: "\(devices) devices", bundle: bundle, locale: locale)
        }
        out.append(Line(id: "sealed", glyph: nil,
                        title: String(localized: "Sealed and saved on this iPhone", bundle: bundle, locale: locale),
                        at: date(d.sealedAt), detail: sealedDetail, phase: .done))

        // One line per distinct relay, in the order of the first deposit.
        var seen: Set<String> = []
        for relay in md.relays where seen.insert(relay.node).inserted {
            let saw: String = if relay.size > 0 {
                String(localized: "Could see: a sealed packet of \(ByteSize.kilobytes(UInt64(relay.size), bundle: bundle, locale: locale)) for a mailbox that changes every day. Not the sender, not the text. The IP address of whoever deposited it.",
                       bundle: bundle, locale: locale)
            } else {
                String(localized: "Could see: a sealed packet for a mailbox that changes every day. Not the sender, not the text. The IP address of whoever deposited it.",
                       bundle: bundle, locale: locale)
            }
            out.append(Line(id: "relay-\(relay.node)", glyph: .onNetwork,
                            title: String(localized: "Deposited on relay \(relay.node)", bundle: bundle, locale: locale),
                            at: date(relay.at), detail: saw, phase: .done, privacy: true, spelled: relay.node))
        }
        let deposited = d.depositedAt != nil || d.devicesLeft > 0
        let anyRelay = seen.isEmpty == false
        let deposit = String(localized: "Deposited on a relay", bundle: bundle, locale: locale)
        if !anyRelay && deposited {
            // A receipt came before the deposit was traced, or a migrated
            // message: the deposit happened, its time is unknown.
            out.append(Line(id: "deposit", glyph: .onNetwork, title: deposit, at: nil, detail: nil, phase: .done))
        }
        if let rescue = rescueLine(md, bundle: bundle, locale: locale) { out.append(rescue) }
        if let again = autoResendLine(md, bundle: bundle, locale: locale) { out.append(again) }

        if d.state == .notDelivered {
            let expiry = d.expiredAt.map(date)
            let on = expiry.map { dayAndTime($0, bundle: bundle, locale: locale, timeZone: timeZone) }
            // The same test as the deposit step above: a message that left
            // never reads "It never left this iPhone" (§14.1).
            let reason: String = switch (deposited || anyRelay, on) {
            case (false, let on?):
                String(localized: "Expired on \(on) before a relay accepted it. It never left this iPhone.",
                       bundle: bundle, locale: locale)
            case (false, nil):
                String(localized: "Expired before a relay accepted it. It never left this iPhone.",
                       bundle: bundle, locale: locale)
            case (true, let on?):
                String(localized: "None of \(contactName)’s devices picked it up within \(lifetimeDays) days. The relay erased it on \(on).",
                       bundle: bundle, locale: locale)
            case (true, nil):
                String(localized: "None of \(contactName)’s devices picked it up within \(lifetimeDays) days. The relay erased it.",
                       bundle: bundle, locale: locale)
            }
            out.append(Line(id: "stop", glyph: .notDelivered, title: d.state.wordString(bundle: bundle, locale: locale),
                            at: nil, detail: reason, phase: .stopped))
            return out
        }

        if !deposited {
            out.append(Line(id: "deposit", glyph: .onNetwork, title: deposit, at: nil, detail: nil, phase: .ahead))
        }
        let all = String(localized: "Received on all their devices", bundle: bundle, locale: locale)
        let received = Int(d.devicesReceived)
        // Devices that may still receive it: the receipt can still come.
        let open = md.devices.isEmpty
            ? devices - received
            : md.devices.filter { $0.state == .pending || $0.state == .onNetwork }.count
        if devices <= 1 {
            let title = d.state.wordString(bundle: bundle, locale: locale)
            if received > 0 {
                out.append(Line(id: "received", glyph: .received, title: title,
                                at: d.receivedAt.map(date), detail: nil, phase: .done))
            } else {
                out.append(Line(id: "received", glyph: .received,
                                title: String(localized: "Received", bundle: bundle, locale: locale),
                                at: nil, detail: nil, phase: .ahead))
            }
        } else if received >= devices {
            let last = md.devices.compactMap(\.receivedAt).max() ?? d.receivedAt
            out.append(Line(id: "all", glyph: .received, title: all, at: last.map(date), detail: nil, phase: .done))
        } else {
            if received > 0 {
                out.append(Line(id: "received", glyph: .received,
                                title: String(localized: "Received on \(received) of \(devices) devices",
                                              bundle: bundle, locale: locale),
                                at: d.receivedAt.map(date), detail: nil, phase: .done))
            }
            if open > 0 {
                out.append(Line(id: "all", glyph: .received, title: all, at: nil, detail: nil, phase: .ahead))
            }
        }
        // On the network: the receipt can come until the packet is erased
        // (past that, the verdict line speaks instead).
        let expiry = Date(timeIntervalSince1970: TimeInterval(d.sealedAt) + lifetime)
        if d.state == .onNetwork, now <= expiry, let last = out.indices.last, out[last].phase == .ahead {
            let until = dayAndTime(expiry,
                                   bundle: bundle, locale: locale, timeZone: timeZone)
            out[last].detail = String(localized: "It waits on the relays until \(until).", bundle: bundle, locale: locale)
        }
        return out
    }

    /// Past its expiry, still on the network: the verdict waits for the
    /// next sync (§6.4, §15.5) while a sync still checks it
    /// (`awaitingVerdict`). Once none does (let go past the relays' ack
    /// grace, or a migrated message without a queue row), it says the relays
    /// could not confirm it, and promises no check. The state stays "On the
    /// network" either way (spec decision I).
    static func verdictPending(_ d: Delivery, now: Date, bundle: Bundle = .main, locale: Locale = .current,
                               timeZone: TimeZone = .current) -> String? {
        guard d.state == .onNetwork else { return nil }
        let expiry = Date(timeIntervalSince1970: TimeInterval(d.sealedAt) + lifetime)
        guard now >= expiry else { return nil }
        let at = clock(expiry, locale: locale, timeZone: timeZone)
        if d.awaitingVerdict {
            return String(localized: "Expired at \(at). Checking with the relays at the next sync.",
                          bundle: bundle, locale: locale)
        }
        return String(localized: "Expired at \(at). Couldn’t be confirmed with the relays.",
                      bundle: bundle, locale: locale)
    }

    /// The rescue copy's step (spec invitations/rescue §10), nil when no
    /// rescue copy ever carried the message. It is not one of the contact's
    /// devices. While it waits on this iPhone, it is ahead: no node saw it.
    /// Its time is that of its sealing, not of its deposit. Only On the
    /// network proves that it left: one that failed may have expired first,
    /// and the receipt of the message marks its copy Received wherever it
    /// was. Of these it is said that they were prepared, no more.
    private static func rescueLine(_ md: MessageDelivery, bundle: Bundle, locale: Locale) -> Line? {
        guard let sent = md.rescueSentAt else { return nil }
        let title = String(localized: "Rescue copy dropped off", bundle: bundle, locale: locale)
        guard md.rescueState != .pending else {
            return Line(id: "rescue", glyph: .rescued, title: title, at: nil, detail: nil, phase: .ahead)
        }
        guard md.rescueState == .onNetwork else {
            let prepared = String(localized: "Rescue copy prepared", bundle: bundle, locale: locale)
            return Line(id: "rescue", glyph: .rescued, title: prepared, at: Date(timeIntervalSince1970: TimeInterval(sent)),
                        detail: nil, phase: .done)
        }
        let saw = String(localized: "Could see: a sealed packet, like an invitation, for a mailbox that changes every day. Not the sender, not the text. The IP address of whoever dropped it off.",
                         bundle: bundle, locale: locale)
        return Line(id: "rescue", glyph: .rescued, title: title, at: nil, detail: saw, phase: .done, privacy: true)
    }

    /// The automatic resend's step (spec renvoi automatique), nil when the
    /// message was never resent on its own: "Sent again automatically
    /// (2/3)", dated by `at` (the latest resend; the row renders the time).
    /// The core writes the count and the time together, so no time means no line.
    private static func autoResendLine(_ md: MessageDelivery, bundle: Bundle, locale: Locale) -> Line? {
        guard md.autoResends > 0, let sent = md.autoResentAt else { return nil }
        let at = Date(timeIntervalSince1970: TimeInterval(sent))
        let count = Int(md.autoResends)
        let title = String(localized: "Sent again automatically (\(count)/3)", bundle: bundle, locale: locale)
        return Line(id: "auto-resend", glyph: nil, title: title, at: at, detail: nil, phase: .done)
    }

    /// The verdict of a rescued message: no device of the contact
    /// confirmed, and a rescue copy prepared on that day has left. nil unless
    /// the state is Rescued and that copy is on the network, and once it has
    /// expired: unanswered, it stays on the network for good, but no relay
    /// holds it any more. Nor if the clock went back behind its sealing: its
    /// age is then unknown.
    static func rescueVerdict(_ md: MessageDelivery, contactName: String, now: Date, bundle: Bundle = .main,
                              locale: Locale = .current, timeZone: TimeZone = .current) -> String? {
        guard md.delivery.state == .rescued, let sent = md.rescueSentAt, md.rescueState == .onNetwork else { return nil }
        guard now.timeIntervalSince1970 >= TimeInterval(sent),
              now < PathSky.expiry(sealedAt: sent, lifetime: lifetime) else { return nil }
        let on = dayAndTime(Date(timeIntervalSince1970: TimeInterval(sent)), bundle: bundle, locale: locale, timeZone: timeZone)
        // The name appears twice: a positional key, not an interpolation.
        let format = bundle.localizedString(
            forKey: "No device of %1$@ confirmed receipt. A rescue copy prepared on %2$@ has left: %1$@ can read it even on a new phone.",
            value: nil, table: nil)
        return String(format: format, locale: locale, contactName, on)
    }

    /// "Nov 13 at 11:50", "13 nov. à 11:50".
    nonisolated static func dayAndTime(_ at: Date, bundle: Bundle = .main, locale: Locale = .current,
                           timeZone: TimeZone = .current) -> String {
        var style = Date.FormatStyle(locale: locale, timeZone: timeZone).day().month(.abbreviated)
        style.timeZone = timeZone
        let day = at.formatted(style)
        let time = clock(at, locale: locale, timeZone: timeZone)
        return String(localized: "\(day) at \(time)", bundle: bundle, locale: locale)
    }

    private nonisolated static func clock(_ at: Date, locale: Locale, timeZone: TimeZone) -> String {
        // The app's clock (path, bubbles): "14:02", or "2:02 PM" where the
        // region says so.
        var style = Date.FormatStyle(locale: locale, timeZone: timeZone).hour().minute()
        style.timeZone = timeZone
        return at.formatted(style)
    }

    /// One row per device of the contact (§6.4 point 4). Names come from
    /// the card, shown as typed; two alike get the first 4 characters of
    /// their id; a device off the card is "Removed device".
    static func deviceRows(_ devices: [DeviceDelivery], bundle: Bundle = .main, locale: Locale = .current,
                           timeZone: TimeZone = .current) -> [DeviceRow] {
        let removed = String(localized: "Removed device", bundle: bundle, locale: locale)
        let names = devices.map { $0.name.isEmpty ? removed : $0.name }
        let date = { (s: UInt64) in Date(timeIntervalSince1970: TimeInterval(s)) }
        return zip(devices, names).map { d, name in
            let twin = names.filter { $0 == name }.count > 1
            let shown = twin ? "\(name) · \(d.device.prefix(4))" : name
            let status: String = switch d.state {
            case .received:
                d.receivedAt.map { String(localized: "received \(clock(date($0), locale: locale, timeZone: timeZone))",
                                          bundle: bundle, locale: locale) }
                    ?? String(localized: "received", bundle: bundle, locale: locale)
            case .onNetwork, .rescued:
                d.depositedAt.map { String(localized: "on the network \(clock(date($0), locale: locale, timeZone: timeZone))",
                                           bundle: bundle, locale: locale) }
                    ?? String(localized: "on the network", bundle: bundle, locale: locale)
            case .pending: String(localized: "pending", bundle: bundle, locale: locale)
            case .notDelivered: String(localized: "not delivered", bundle: bundle, locale: locale)
            }
            return DeviceRow(id: d.device, name: shown, status: status, state: d.state)
        }
    }

    /// "Received on 1 of 2 devices." once at least one has it.
    static func devicesSentence(_ d: Delivery, bundle: Bundle = .main, locale: Locale = .current) -> String? {
        guard d.devices > 1, d.devicesReceived > 0 else { return nil }
        return String(localized: "Received on \(Int(d.devicesReceived)) of \(Int(d.devices)) devices.",
                      bundle: bundle, locale: locale)
    }

    /// My copies for my other devices; nil without a linked device. Copies
    /// that expired here are not mentioned: nothing true to add.
    static func ownCopiesLine(_ c: OwnCopies, leftAt: Date?, bundle: Bundle = .main, locale: Locale = .current,
                              timeZone: TimeZone = .current) -> String? {
        guard c.total > 0 else { return nil }
        if c.left > 0 {
            guard let leftAt else {
                return String(localized: "Copy for your other devices: left.", bundle: bundle, locale: locale)
            }
            return String(localized: "Copy for your other devices: left at \(clock(leftAt, locale: locale, timeZone: timeZone)).",
                          bundle: bundle, locale: locale)
        }
        if c.waiting > 0 {
            return String(localized: "Copy for your other devices: pending.", bundle: bundle, locale: locale)
        }
        return nil
    }

    /// A line as a `DeliveryTimeline` step; a relay id is spelled out.
    private static func step(_ line: Line) -> DeliveryTimeline.Step {
        var title = AttributedString(line.title)
        if let spelled = line.spelled, let range = title.range(of: spelled) {
            title[range].accessibilitySpeechSpellsOutCharacters = true
        }
        return DeliveryTimeline.Step(id: line.id, glyph: line.glyph, title: Text(title), at: line.at,
                                     detail: line.detail.map { Text(verbatim: $0) }, phase: line.phase,
                                     privacy: line.privacy)
    }
}

/// The two lines of an ephemeral's Details: its delay and when it goes.
struct EphemeralDetails: Equatable {
    struct Row: Equatable {
        let title: String
        let value: String
    }
    let delay: Row
    let erase: Row
}
