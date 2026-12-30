import BarkingKit
import SwiftUI

/// The message sheet (spec Lot M §6.4): quote, legend, the path as a sky,
/// delivery timeline, the contact's devices, my copies, the privacy block and
/// the danger zone.
/// A received message shows its path instead of a state; one sent from
/// another of my devices says it is tracked there. Large detent, one
/// "Close". It closes on its own once the message is deleted, here or
/// elsewhere; a deletion made here hands its banner to `onDeleted`.
struct MessageSheet: View {
    let core: CoreService
    /// A media message's details, as its bubble has them; nil for a text.
    var gif: MessageMedia?
    let onDeleted: (DeleteBanner.Message?) -> Void
    @State private var model: MessageSheetModel
    @Environment(\.dismiss) private var dismiss

    /// The confirmation as it was when it opened: its text stays (§9).
    private struct Asking: Identifiable {
        let id = UUID()
        let confirmation: DeleteConfirmation
        let title: String
        let message: String
        let shown: Delivery?
    }
    @State private var asking: Asking?

    init(core: CoreService, messageId: Int64, contact: String, contactName: String, gif: MessageMedia? = nil,
         onDeleted: @escaping (DeleteBanner.Message?) -> Void = { _ in }) {
        self.core = core
        self.gif = gif
        self.onDeleted = onDeleted
        _model = State(initialValue: MessageSheetModel(core: core, messageId: messageId, contact: contact,
                                                       contactName: contactName))
    }

    var body: some View {
        NavigationStack {
            MessageSheetContent(model: model, gif: gif, ask: ask, retry: retry, retryReaction: retryReaction)
                .navigationTitle(Text("Message"))
                .navigationBarTitleDisplayMode(.inline)
                .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close") { dismiss() } } }
        }
        .presentationDetents([.large])
        .presentationBackground(Color.surface)
        .confirmationDialog(Text(verbatim: asking?.title ?? ""), isPresented: askingShown,
                            titleVisibility: .visible, presenting: asking) { a in
            Button(a.confirmation.button, role: .destructive) {
                Task { await model.delete(shown: a.shown) }
            }
            Button("Keep", role: .cancel) {}
        } message: { a in
            Text(verbatim: a.message)
        }
        .onChange(of: model.exit) { _, exit in
            guard let exit else { return }
            asking = nil
            if case .deleted(let banner) = exit { onDeleted(banner) }
            dismiss()
        }
        .task {
            // Subscribe before reading: a change during the load is not lost.
            let changes = await core.changes
            await model.load()
            for await change in changes {
                // A tick is not waited for: the model reads once for the
                // ticks that come meanwhile (final review M4).
                if change == .transfers {
                    Task { await model.handle(change) }
                } else {
                    await model.handle(change)
                }
            }
        }
    }

    private var askingShown: Binding<Bool> {
        Binding(get: { asking != nil }, set: { if !$0 { asking = nil } })
    }

    private func ask() {
        asking = Asking(confirmation: model.confirmation, title: model.confirmationTitle(),
                        message: model.confirmationMessage(), shown: model.delivery)
    }

    private func retryReaction() {
        Haptic.send.play()
        Task { await model.retryReaction() }
    }

    private func retry() {
        // The send haptic: a retry sends (§8); no new haptic.
        Haptic.send.play()
        Task { await model.retry() }
    }
}

/// What the message sheet shows of a media message.
enum MessageMedia: Equatable {
    /// Its bubble loaded it: the media (a clip plays here) and what the
    /// provider says about it.
    case loaded(MediaKind, MediaDataInfo, ratio: CGFloat)
    /// Not loaded (media off, tap to load, failed): nothing to show yet.
    case notLoaded(MediaKind)

    var kind: MediaKind {
        switch self {
        case .loaded(let kind, _, _), .notLoaded(let kind): kind
        }
    }

    /// What the provider says about it, once loaded.
    var details: MediaDetails? {
        guard case .loaded(_, let d, _) = self else { return nil }
        return MediaDetails(title: d.title, author: d.author, tags: d.tags)
    }
}

/// The sheet's scrolling content, apart from its navigation and dialog.
struct MessageSheetContent: View {
    let model: MessageSheetModel
    var gif: MessageMedia?
    let ask: () -> Void
    let retry: () -> Void
    var retryReaction: () -> Void = {}

    var body: some View {
        ScrollView {
            MessageSheetBody(model: model, gif: gif, ask: ask, retry: retry, retryReaction: retryReaction)
        }
        .background(Color.surface)
    }
}

/// What scrolls in the sheet (renders draw it without the scroll view).
struct MessageSheetBody: View {
    let model: MessageSheetModel
    var gif: MessageMedia?
    let ask: () -> Void
    let retry: () -> Void
    var retryReaction: () -> Void = {}
    @Environment(\.locale) private var locale

    var body: some View {
            VStack(alignment: .leading, spacing: 0) {
                if let notice = model.notice {
                    Banner(kind: .warning, verbatim: notice.text())
                        .padding(.bottom, Space.s4)
                }
                switch model.content {
                case .loading:
                    ProgressView().frame(maxWidth: .infinity).padding(.top, Space.section)
                case .unavailable:
                    Banner(kind: .warning, title: "Details unavailable. The message itself is unchanged.")
                    if !quoteText.isEmpty { QuoteCard(text: quoteText).padding(.top, Space.s4) }
                case .sent:
                    sent
                case .sending:
                    // My album still on this iPhone alone: pending until sealed.
                    QuoteCard(text: quoteText)
                    transfer
                    ephemeral
                    gifSection
                    DeliveryLegend(current: .pending, awaitingAcceptance: false).padding(.top, Space.s4)
                    reaction
                    danger
                case .sentElsewhere:
                    QuoteCard(text: quoteText)
                    transfer
                    ephemeral
                    gifSection
                    Text("Sent from another of your devices. Its delivery is tracked there.")
                        .font(.bBodySmall).foregroundStyle(Color.fgMuted)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.top, Space.s4)
                    reaction
                    danger
                case .received:
                    QuoteCard(text: quoteText)
                    transfer
                    ephemeral
                    gifSection
                    MessagePathSky(model: model)
                    section("Delivery")
                    if let path = model.path {
                        PathStops(rows: path.rows, notRecorded: path.notRecorded)
                    }
                    reaction
                    PrivacyBlock(contactName: model.contactName).padding(.top, Space.section)
                    danger
                }
            }
            .padding(.horizontal, Space.gutter)
            .padding(.vertical, Space.s4)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color.surface)
    }

    /// The quote card's text in the app's language (a media reads as its kind).
    private var quoteText: String { model.quoteText(bundle: .strings(for: locale), locale: locale) }

    @ViewBuilder private var sent: some View {
        QuoteCard(text: quoteText)
        transfer
        ephemeral
        gifSection
        if let state = model.delivery?.state {
            DeliveryLegend(current: state, awaitingAcceptance: model.awaitingAcceptance).padding(.top, Space.s4)
        }
        MessagePathSky(model: model)
        section("Delivery")
        DeliveryTimeline(steps: model.steps)
            .accessibilityIdentifier("sheet.timeline")
        // Asked again each minute: a sheet left open past an expiry says no more than is true.
        TimelineView(.periodic(from: .now, by: 60)) { context in
            // Rescued: why, and when the copy that left was prepared; a plain line, not a banner.
            // It must hold until the next time it is asked.
            if let rescue = model.rescueVerdict(at: context.date + 60, bundle: .strings(for: locale), locale: locale) {
                Text(verbatim: rescue).font(.bBodySmall).foregroundStyle(Color.fgSoft)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, Space.s2)
                    .accessibilityIdentifier("sheet.rescueVerdict")
            }
            if let verdict = model.verdict(at: context.date) {
                Text(verbatim: verdict).font(.bBodySmall).foregroundStyle(Color.fgSoft)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, Space.s2)
            }
        }
        if model.canRetry {
            PrimaryButton("Retry", identifier: "sheet.retry", action: retry).padding(.top, Space.s4)
        }
        reaction
        if model.showsDevices {
            section("\(model.contactName)’s devices")
            if let sentence = model.devicesSentence {
                Text(verbatim: sentence).font(.bBodySmall).foregroundStyle(Color.fg)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.bottom, Space.s2)
            }
            FormCard {
                ForEach(model.devices) { DeviceLine(row: $0) }
            }
        }
        if let copies = model.ownCopies {
            Text(verbatim: copies).font(.bBodySmall).foregroundStyle(Color.fgMuted)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.top, Space.s3)
        }
        PrivacyBlock(contactName: model.contactName).padding(.top, Space.section)
        danger
    }

    /// The transfer signature of a photo or album, under the quote: Fira
    /// Code, one line each, one VoiceOver element per line, in words.
    @ViewBuilder private var transfer: some View {
        // Asked again each minute: the expiry may pass while the sheet is open.
        TimelineView(.everyMinute) { context in
            if let section = model.transferSection(now: context.date, bundle: .strings(for: locale), locale: locale) {
                VStack(alignment: .leading, spacing: 0) {
                    SectionLabel(verbatim: section.title).padding(.top, Space.section).padding(.bottom, Space.s2)
                    VStack(alignment: .leading, spacing: Space.s1) {
                        ForEach(Array(section.lines.enumerated()), id: \.offset) { _, row in
                            Text(verbatim: row.text).font(.bMeta).foregroundStyle(Color.fgMuted)
                                .textSelection(.disabled)
                                .fixedSize(horizontal: false, vertical: true)
                                .accessibilityLabel(Text(verbatim: row.spoken))
                        }
                    }
                    .accessibilityIdentifier("sheet.transfer")
                }
            }
        }
    }

    /// A media's title, author and tags, under the quote: what its bubble
    /// loaded, never asked again here. Rows the provider left empty are not
    /// drawn; nothing at all when it gave nothing. A loaded clip plays here
    /// too, muted until its speaker button (spec §7.1).
    @ViewBuilder private var gifSection: some View {
        switch gif {
        case .loaded(let kind, let data, let ratio)?:
            let details = gif?.details ?? MediaDetails(title: "")
            if kind == .clip || !details.isEmpty { section(kind.label) }
            if kind == .clip {
                SheetClip(bytes: data.bytes, title: data.title, ratio: ratio)
                    .padding(.bottom, details.isEmpty ? 0 : Space.s3)
            }
            if !details.isEmpty { MediaDetailsCard(details: details) }
        case .notLoaded(let kind)?:
            section(kind.label)
            Text(Self.notLoadedText(kind)).font(.bBodySmall).foregroundStyle(Color.fgMuted)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("sheet.gifNotLoaded")
        case nil:
            EmptyView()
        }
    }

    static func notLoadedText(_ kind: MediaKind) -> LocalizedStringKey {
        switch kind {
        case .gif: "Load the GIF to see its title and tags."
        case .sticker: "Load the sticker to see its title and tags."
        case .clip: "Load the clip to see its title and tags."
        case .meme: "Load the meme to see its title and tags."
        }
    }

    /// An ephemeral's delay and planned erasure, under the quote (§5.5).
    @ViewBuilder private var ephemeral: some View {
        TimelineView(.everyMinute) { context in
            if let details = model.ephemeralDetails(now: context.date, bundle: .strings(for: locale), locale: locale) {
                FormCard {
                    detailRow(details.delay, identifier: "sheet.ephemeralDelay")
                    detailRow(details.erase, identifier: "sheet.ephemeralErase")
                }
                .padding(.top, Space.s4)
            }
        }
    }

    private func detailRow(_ row: EphemeralDetails.Row, identifier: String) -> some View {
        FormRow(title: Text(verbatim: row.title)) {
            Text(verbatim: row.value).font(BarkingFont.mono(.caption, size: 13)).foregroundStyle(Color.fgMuted)
        }
        .frame(minHeight: FormRowMetrics.minHeight(hasSubtitle: false))
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier(identifier)
    }

    /// My reaction's send, under the message's delivery: hidden without one.
    @ViewBuilder private var reaction: some View {
        if let title = model.reactionTitle(bundle: .strings(for: locale), locale: locale) {
            SectionLabel(verbatim: title).padding(.top, Space.section).padding(.bottom, Space.s2)
            DeliveryTimeline(steps: model.reactionSteps)
                .accessibilityIdentifier("sheet.reactionTimeline")
            if model.canRetryReaction {
                PrimaryButton("Resend reaction", identifier: "sheet.resendReaction", action: retryReaction)
                    .padding(.top, Space.s4)
            }
        }
    }

    /// 24 pt above a section title, 8 below (§6.4).
    private func section(_ title: LocalizedStringKey) -> some View {
        SectionLabel(title).padding(.top, Space.section).padding(.bottom, Space.s2)
    }

    /// No card, 32 pt above (§6.4 point 6).
    private var danger: some View {
        DangerButton("Delete message", identifier: "sheet.delete", action: ask)
            .padding(.top, Space.danger)
    }
}

/// The quoted message, 4 lines then "Show all", which unfolds in place.
private struct QuoteCard: View {
    let text: String
    @State private var expanded = false
    @State private var full: CGFloat = 0
    @State private var shown: CGFloat = 0

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s2) {
            quote.lineLimit(expanded ? nil : 4)
                .onGeometryChange(for: CGFloat.self, of: { $0.size.height }) { shown = $0 }
                .background(alignment: .topLeading) {
                    // The whole text, unseen, measures whether 4 lines cut it.
                    quote.fixedSize(horizontal: false, vertical: true).hidden()
                        .onGeometryChange(for: CGFloat.self, of: { $0.size.height }) { full = $0 }
                        .accessibilityHidden(true)
                }
            if !expanded && full > shown + 1 {
                TextLink("Show all") { expanded = true }
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.surfaceCard, in: RoundedRectangle(cornerRadius: Radius.card))
        .overlay(RoundedRectangle(cornerRadius: Radius.card).stroke(Color.border, lineWidth: 1))
    }

    private var quote: Text {
        Text("“\(text)”").font(BarkingFont.sans(.body, size: 15)).foregroundStyle(Color.fg)
    }
}

/// One device of the contact: the card's name, its state and time in Fira
/// 12, the glyph at the trailing edge. One VoiceOver element.
private struct DeviceLine: View {
    let row: MessageSheetModel.DeviceRow

    var body: some View {
        HStack(spacing: Space.s3) {
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: row.name).font(.bBody.weight(.semibold)).foregroundStyle(Color.fg)
                Text(verbatim: row.status).font(BarkingFont.mono(.caption, size: 12)).foregroundStyle(Color.fgMuted)
            }
            .multilineTextAlignment(.leading)
            .frame(maxWidth: .infinity, alignment: .leading)
            DeliveryGlyph(row.state, column: 28)
        }
        .padding(.horizontal, FormRowMetrics.inset)
        .padding(.vertical, 12)
        .frame(minHeight: FormRowMetrics.minHeight(hasSubtitle: true))
        .accessibilityElement(children: .combine)
    }
}

#if DEBUG
enum MessageSheetSamples {
    static let t0: UInt64 = 1_794_060_127

    static func delivery(_ state: DeliveryState, deposited: UInt64? = nil, received: UInt64? = nil,
                         expired: UInt64? = nil, devices: UInt32 = 1, devicesReceived: UInt32 = 0,
                         left: UInt32 = 0, pending: UInt32 = 0) -> Delivery {
        Delivery(state: state, sealedAt: t0, depositedAt: deposited, receivedAt: received, expiredAt: expired,
                 devices: devices, devicesReceived: devicesReceived, devicesLeft: left, devicesPending: pending)
    }

    static let relay = RelayHop(node: "K7QX2M4A", at: t0 + 34, size: 1100)
    static let copies = OwnCopies(total: 1, left: 1, waiting: 0)

    /// The cases the previews show: the five states and a mixed 1 of 2.
    static var cases: [(name: String, sheet: MessageDelivery)] {
        [
            ("pending", MessageDelivery(messageId: 1, delivery: delivery(.pending, pending: 1), devices: [], relays: [],
                                        ownCopies: OwnCopies(total: 1, left: 0, waiting: 1))),
            ("onnetwork", MessageDelivery(messageId: 1, delivery: delivery(.onNetwork, deposited: t0 + 34, left: 1),
                                          devices: [], relays: [relay], ownCopies: copies)),
            ("received", MessageDelivery(
                messageId: 1,
                delivery: delivery(.received, deposited: t0 + 34, received: t0 + 185, devices: 2, devicesReceived: 1, left: 2),
                devices: [DeviceDelivery(device: "a1b2c3", name: "Alice’s iPhone", state: .received, sealedAt: t0,
                                         depositedAt: t0 + 34, node: "K7QX2M4A", receivedAt: t0 + 185, expiredAt: nil),
                          DeviceDelivery(device: "d4e5f6", name: "iPad", state: .onNetwork, sealedAt: t0,
                                         depositedAt: t0 + 36, node: "K7QX2M4A", receivedAt: nil, expiredAt: nil)],
                relays: [relay], ownCopies: copies)),
            ("rescued", MessageDelivery(messageId: 1, delivery: delivery(.rescued, deposited: t0 + 34, left: 1),
                                        devices: [], relays: [relay], ownCopies: copies,
                                        rescueSentAt: UInt64(t0 + 48 * 3_600), rescueState: .onNetwork)),
            ("notdelivered", MessageDelivery(messageId: 1, delivery: delivery(.notDelivered, expired: t0 + messageLifetimeSecs()),
                                             devices: [], relays: [], ownCopies: OwnCopies(total: 0, left: 0, waiting: 0))),
            ("mixed", MessageDelivery(
                messageId: 1,
                delivery: delivery(.onNetwork, deposited: t0 + 34, devices: 2, left: 1, pending: 1),
                devices: [DeviceDelivery(device: "a1b2c3", name: "Alice’s iPhone", state: .onNetwork, sealedAt: t0,
                                         depositedAt: t0 + 34, node: "K7QX2M4A", receivedAt: nil, expiredAt: nil),
                          DeviceDelivery(device: "d4e5f6", name: "iPad", state: .pending, sealedAt: t0,
                                         depositedAt: nil, node: nil, receivedAt: nil, expiredAt: nil)],
                relays: [relay], ownCopies: OwnCopies(total: 1, left: 0, waiting: 1))),
        ]
    }

    /// A model shown as if loaded (previews and renders cannot wait for a load).
    @MainActor static func model(_ sheet: MessageDelivery?, contactName: String = "Alice") -> MessageSheetModel {
        let core = CoreService(device: PreviewSheetDevice(), runner: PreviewSheetRunner())
        let model = MessageSheetModel(core: core, messageId: 1, contact: "alice", contactName: contactName)
        model.preload(quote: "On se voit au marché à 18 h, devant la fontaine.", sheet: sheet)
        return model
    }
}

#Preview("Message sheet") {
    PreviewMatrix {
        ForEach(MessageSheetSamples.cases, id: \.name) { c in
            MessageSheetBody(model: MessageSheetSamples.model(c.sheet), ask: {}, retry: {})
        }
    }
}

/// Answers nothing: the previews never reach the device.
struct PreviewSheetRunner: CallRunner {
    func run<T: Sendable>(_ name: String, _ body: @escaping @Sendable () throws -> T) async throws -> T {
        throw CancellationError()
    }
}

/// Never called (the runner refuses every call); only satisfies `CoreService`.
final class PreviewSheetDevice: DeviceHandle, @unchecked Sendable {
    private struct Never: Error {}
    func fingerprint() throws -> String { throw Never() }
    func displayName() throws -> String { throw Never() }
    func setDisplayName(name: String) throws { throw Never() }
    func contacts() throws -> [Contact] { throw Never() }
    func messagesWith(contact: String) throws -> [Message] { throw Never() }
    func messageRoute(messageId: Int64) throws -> [RouteStepInfo] { throw Never() }
    func sendText(contact: String, text: String, replyTo: Int64?, ttlSecs: UInt32?) throws { throw Never() }
    func setReactions(message: Int64, emojis: [String]) throws { throw Never() }
    func addContactBytes(card: Data, alias: String?) throws -> String { throw Never() }
    func addContact(card: String, alias: String?) throws -> String { throw Never() }
    func contactCardBytes() throws -> Data { throw Never() }
    func contactCard(displayName: String) throws -> String { throw Never() }
    func setAlias(contact: String, alias: String) throws { throw Never() }
    func setContactAvatar(contact: String, avatar: ContactAvatar?) throws { throw Never() }
    func contactAvatars() throws -> [ContactAvatarEntry] { [] }
    func removeContact(contact: String) throws { throw Never() }
    func setDraft(contact: String, text: String) throws { throw Never() }
    func draft(contact: String) throws -> String? { throw Never() }
    func markVerified(contact: String) throws { throw Never() }
    func unmarkVerified(contact: String) throws { throw Never() }
    func blockContact(contact: String) throws { throw Never() }
    func unblockContact(contact: String) throws { throw Never() }
    func blockedContacts() throws -> [Contact] { [] }
    func blockedFingerprints() throws -> [String] { [] }
    func safetyNumber(contact: String) throws -> [String] { throw Never() }
    func unreadCounts() throws -> [UnreadCount] { throw Never() }
    func chatSummaries() throws -> [ChatSummary] { throw Never() }
    func markRead(contact: String, upTo: Int64) throws { throw Never() }
    func keyChanges(since: UInt64) throws -> [KeyChange] { throw Never() }
    func transparencyLog(limit: UInt32, before: Int64?, securityOnly: Bool) throws -> [LogEntry] { throw Never() }
    func contactDevices(contact: String) throws -> [MyDeviceInfo] { throw Never() }
    func sync(deadlineMs: UInt64) throws -> SyncSummary { throw Never() }
    func maintainPrekeys() throws { throw Never() }
    func computeStamp(budgetMs: UInt32) throws -> StampProgress { throw Never() }
    func quickSync(deadlineMs: UInt64) throws -> SyncSummary { throw Never() }
    func restoreContacts(deadlineMs: UInt64) throws -> RestoreSummary { throw Never() }
    func abandonRestore() throws { throw Never() }
    func rescueEntry(manual: Bool, deadlineMs: UInt64) throws -> RescueResult { throw Never() }
    func stopRescue() {}
    func cancelRescue() {}
    func relayListWeb() throws -> Bool { throw Never() }
    func setRelayListWeb(on: Bool) throws { throw Never() }
    func relayListUsage() throws -> [RelayListUsage] { throw Never() }
    func backupStatus() throws -> BackupStatus { throw Never() }
    func enableBackup(deadlineMs: UInt64) throws -> BackupStatus { throw Never() }
    func eraseBackup(deadlineMs: UInt64) throws -> EraseSummary? { throw Never() }
    func nodes() throws -> [NodeInfo] { throw Never() }
    func addNode(id: String, addr: String) throws { throw Never() }
    func nodeDetail(id: String) throws -> NodeDetail { throw Never() }
    func refreshNodeInfo(id: String) throws -> NodeDetail { throw Never() }
    func checkAddedNode(id: String) throws -> NodeDetail { throw Never() }
    func removeNode(id: String) throws { throw Never() }
    func blockNode(id: String) throws { throw Never() }
    func unblockNode(id: String) throws { throw Never() }
    func blockedNodes() throws -> [BlockedNode] { throw Never() }
    func addDefaultNodes(entries: [DefaultNode]) throws { throw Never() }
    func resetDefaultNodes(entries: [DefaultNode]) throws -> UInt32 { throw Never() }
    func dismissedDefaultsCount() throws -> UInt32 { throw Never() }
    func usableNodesIfBlocked(id: String) throws -> UInt32 { throw Never() }
    func setPush(settings: PushSettings?) throws {}
    func pendingCount() throws -> UInt32 { throw Never() }
    func myDevices() throws -> [MyDeviceInfo] { throw Never() }
    func linkOffer() throws -> Data { throw Never() }
    func linkDevice(request: Data, withHistory: Bool) throws -> Data { throw Never() }
    func isPendingLink() throws -> Bool { throw Never() }
    func finishLink(package: Data) throws { throw Never() }
    func transferAdmin(deviceId: String) throws { throw Never() }
    func adminTransferPending() throws -> String? { throw Never() }
    func removed() throws -> RemovedInfo? { throw Never() }
    func removeDevice(deviceId: String) throws { throw Never() }
    func leave() throws { throw Never() }
    func transferAndLeave(deviceId: String) throws { throw Never() }
    func leaveReady() throws -> Bool { throw Never() }
    func leaveState() throws -> LeaveState { throw Never() }
    func deliveriesOf(ids: [Int64]) throws -> [DeliveryUpdate] { throw Never() }
    func messageDelivery(messageId: Int64) throws -> MessageDelivery? { throw Never() }
    func reactionDelivery(message: Int64) throws -> ReactionDelivery? { throw Never() }
    func retryReactions(message: Int64) throws { throw Never() }
    func deliveryCounts(contact: String) throws -> DeliveryCounts { throw Never() }
    func deliveryPage(contact: String, state: DeliveryState, limit: UInt32, offset: UInt32) throws -> [DeliveryRowInfo] { throw Never() }
    func deleteMessage(messageId: Int64) throws -> DeleteOutcome { throw Never() }
    func deleteMessages(ids: [Int64]) throws -> DeleteOutcome { throw Never() }
    func cancelAllPending() throws -> DeleteOutcome { throw Never() }
    func retryMessage(messageId: Int64) throws { throw Never() }
    func retryAll(contact: String) throws -> UInt32 { throw Never() }
    func pendingPackets() throws -> PendingPackets { throw Never() }
    func notificationPrefs() throws -> NotificationPrefs { throw Never() }
    func setInstant(on: Bool) throws { throw Never() }
    func setPreview(preview: PushPreview) throws { throw Never() }
    func noteWake(atSecs: UInt64) throws { throw Never() }
    func wakeStatus() throws -> WakeStatus { throw Never() }
    func markSeen(ids: [Int64]) throws { throw Never() }
    func nextExpiry() throws -> UInt64? { throw Never() }
    func expireEphemeral() throws -> [Int64] { throw Never() }
    func requests() throws -> [ContactRequestInfo] { throw Never() }
    func requestSafetyNumber(fingerprint: String) throws -> [String] { throw Never() }
    func acceptRequest(fingerprint: String, alias: String?) throws -> String { throw Never() }
    func refuseRequest(fingerprint: String) throws { throw Never() }
    func blockRequest(fingerprint: String) throws { throw Never() }
    func setRequestHidden(fingerprint: String, hidden: Bool) throws { throw Never() }
    func markRequestsSeen() throws { throw Never() }
    func takeRequestOverflow() throws -> RequestOverflow { throw Never() }
    func markRequestOpened(fingerprint: String) throws { throw Never() }
    func reportableMessages(contact: String) throws -> [ReportableMessage] { throw Never() }
    func buildReport(contact: String, messageIds: [Int64], category: ReportCategory,
                     moderationPublic: Data) throws -> ReportFile { throw Never() }
    func buildRequestReport(fingerprint: String, category: ReportCategory,
                            moderationPublic: Data) throws -> ReportFile { throw Never() }
    func moderationStatus() throws -> ModerationStatus { throw Never() }
    func contactExcludedSince(contact: String) throws -> String? { throw Never() }
    func appeal() throws -> String { throw Never() }
    func renewCard() throws { throw Never() }
    func invite(contact: String) throws { throw Never() }
    func inviteStatus(contact: String) throws -> InviteStatus { throw Never() }
    func setInviteNotifications(on: Bool) throws { throw Never() }
    func deviceChanges(since: UInt64) throws -> [DeviceChange] { throw Never() }
    func protectRoot(key: Data) throws -> RootState { throw Never() }
    func unlockRoot(key: Data) throws { throw Never() }
    func lockRoot() {}
    func rootState() throws -> RootState { RootState.none }
    func rootProtected() throws -> Bool { false }
    func resealRoot(phrase: String, key: Data) throws -> RootState { throw Never() }
    func configureMedia(klipyKey: String?) {}
    func mediaProviderFor(kind: MediaKindInfo) -> MediaProviderInfo {
        MediaProviderInfo(id: 1, name: "Klipy", warningVersion: 1, privacyUrl: "https://klipy.com/support/privacy-policy", kinds: [.gif, .sticker, .clip, .meme])
    }
    func mediaSettings() throws -> MediaSettingsInfo { throw Never() }
    func enableMediaProvider(provider: UInt8, warningVersion: UInt16) throws { throw Never() }
    func disableMediaProvider(provider: UInt8) throws { throw Never() }
    func setMediaAutoLoad(on: Bool) throws { throw Never() }
    func setMediaClipSound(on: Bool) throws { throw Never() }
    func mediaProviders() -> [MediaProviderInfo] { [mediaProviderFor(kind: .gif)] }
    func mediaSearch(kind: MediaKindInfo, query: String, page: UInt32, utcOffsetSecs: Int32) throws -> MediaPageInfo { throw Never() }
    func mediaTrending(kind: MediaKindInfo, page: UInt32, utcOffsetSecs: Int32) throws -> MediaPageInfo { throw Never() }
    func mediaData(kind: UInt8, provider: UInt8, id: String, utcOffsetSecs: Int32) throws -> MediaDataInfo { throw Never() }
    func mediaPreview(kind: MediaKindInfo, url: String, utcOffsetSecs: Int32) throws -> Data { throw Never() }
    func sendMedia(contact: String, media gif: MediaInfo, utcOffsetSecs: Int32, replyTo: Int64?, ttlSecs: UInt32?) throws { throw Never() }
    func mediaUsage(days: UInt8) throws -> [MediaUsageDayInfo] { throw Never() }
    func setNetwork(kind: NetworkKind) {}
    func runAttachmentTransfers(deadlineMs: UInt64) throws -> TransferSummary { throw Never() }
    func stopAttachmentTransfers() {}
    func sendAttachments(contacts: [String], items: [AttachmentInput], caption: String,
                         replyTo: Int64?, ttlSecs: UInt32?) throws -> [Int64] { throw Never() }
    func attachments(messageId: Int64) throws -> [AttachmentInfo] { [] }
    func queueAttachments(contacts: [String], items: [QueuedInput], caption: String) throws -> [Int64] { throw Never() }
    func queuedBatches() throws -> [QueuedBatch] { [] }
    func completeQueued(batch: Int64, items: [AttachmentInput?]) throws -> [Int64] { throw Never() }
    func shareTargets() throws -> [ShareTarget] { [] }
    func downloadAttachment(messageId: Int64, index: UInt8) throws { throw Never() }
    func cancelAttachment(messageId: Int64, index: UInt8) throws { throw Never() }
    func retryAttachment(messageId: Int64) throws { throw Never() }
    func askAttachmentAgain(messageId: Int64, index: UInt8) throws -> AskOutcome { throw Never() }
    func markVoicePlayed(messageId: Int64, index: UInt8) throws -> Bool { throw Never() }
    func nextUnplayedVoice(contact: String, after: Int64) throws -> Int64? { throw Never() }
}
#endif

