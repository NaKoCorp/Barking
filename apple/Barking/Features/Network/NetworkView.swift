import BarkingKit
import SwiftUI

/// The Network tab: does the network answer, what waits on this iPhone,
/// through which relays, in that order and on the first screen. Then all the
/// rest: the relays one by one and the details of the last sync.
struct NetworkView: View {
    let core: CoreService
    @State private var model: NetworkModel
    @State private var adding = false
    @State private var relayId = ""
    @State private var relayAddr = ""
    /// The add sheet's camera, and what it last read when not a relay.
    @State private var scanning = false
    @State private var notARelay = false
    /// The scan offered when the relays are silent, and what it read: asked
    /// about once its sheet has closed.
    @State private var scanningRelay = false
    @State private var scannedRelay: AppRouter.RelayLink?
    /// A relay from a shared link, waiting for "Add".
    @State private var confirming: AppRouter.RelayLink?
    /// A relay shown as a QR code, for another phone to scan.
    @State private var sharing: AppRouter.RelayLink?
    @State private var confirmingReset = false
    @State private var showsDetails = false
    @Environment(AppRouter.self) private var router
    @Environment(\.colorScheme) private var scheme
    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var typeSize

    init(core: CoreService) {
        self.core = core
        _model = State(initialValue: NetworkModel(core: core))
    }

    var body: some View {
        NavigationStack {
            ScrollViewReader { proxy in
                ScrollView {
                    VStack(alignment: .leading, spacing: 0) {
                        // A message whose lifetime ends goes from here and from the card, on the minute.
                        TimelineView(.everyMinute) { context in
                            NetworkSkyView(sky: model.sky(waiting: model.queue, at: context.date), gap: Space.s3)
                        }
                        stateBlock
                        if let trouble = model.notice { troubleBanner(trouble).padding(.top, Space.s3) }
                        if model.offersScan {
                            SecondaryButton("Scan a relay QR code") { scanningRelay = true }
                                .accessibilityIdentifier("network.scan")
                                .padding(.top, Space.s3)
                        }
                        queueCard.padding(.top, Space.s4)
                        if showsRelays { relaysCard.padding(.top, Space.s3) }
                        // A quiet line under the card (§7.1).
                        if !model.inUse.isEmpty {
                            Text("Relays keep your sealed messages until your contacts pick them up. Tap a relay to see who hosts it and how it behaves.")
                                .font(.bBodySmall).foregroundStyle(Color.fgMuted)
                                .fixedSize(horizontal: false, vertical: true)
                                .padding(.top, Space.s3)
                        }
                        WhoSeesWhatLink(core: core, point: .relays, identifier: "network.who")
                        listWebSwitch.padding(.top, Space.s2)
                        if hasDetails { detailsCard.padding(.top, Space.s4) }
                    }
                    .padding(.horizontal, Space.gutter)
                    .padding(.vertical, Space.s2)
                }
                // The relay may have been scanned from the top of the screen.
                .onChange(of: model.checkingRelay) { _, checking in
                    if checking { proxy.scrollTo(Self.addId, anchor: .center) }
                }
            }
            .contentMargins(.bottom, 96, for: .scrollContent)
            .background(Color.surface)
            .navigationTitle(Text("Network"))
            .refreshable { await model.syncNow() }
            .sheet(isPresented: $adding, onDismiss: { scanning = false; notARelay = false }) { addSheet }
            .sheet(isPresented: $scanningRelay, onDismiss: {
                notARelay = false
                confirming = scannedRelay ?? confirming
                scannedRelay = nil
            }) { scanSheet }
            .sheet(item: $sharing) { r in RelayCodeSheet(relay: r) { sharing = nil } }
            .navigationDestination(for: NetworkRoute.self) { route in
                switch route {
                case .node(let id): NodeDetailView(core: core, id: id, network: model)
                case .others: OtherNodesView(model: model)
                case .blocked: BlockedNodesView(core: core)
                }
            }
            .alert(Text("Restore the default nodes?"), isPresented: $confirmingReset) {
                Button("Restore") {
                    Task { if await model.resetDefaults() > 0 { Haptic.success.play() } }
                }
                .accessibilityIdentifier("network.reset.confirm")
                Button("Cancel", role: .cancel) {}
            } message: {
                Text(verbatim: NodeLabels.resetMessage(model.dismissedDefaults, lang: .of(locale)))
            }
            .alert(Text("Add this relay?"),
                   isPresented: Binding(get: { confirming != nil }, set: { if !$0 { confirming = nil } }),
                   presenting: confirming) { r in
                Button("Add") { Task { await addLinked(r) } }
                    .accessibilityIdentifier("relay.confirm")
                Button("Cancel", role: .cancel) {}
            } message: { r in
                Text("Barking will use \(r.addr) to send and receive your sealed messages.\n\(String(r.id.prefix(12)))…")
            }
        }
        // A `barking://node#…` link opened from outside: asked, never added silently.
        .onChange(of: router.pendingRelayLink, initial: true) { _, link in
            guard link != nil, let r = router.takePendingRelayLink() else { return }
            adding = false
            scanningRelay = false
            confirming = r
        }
        .onChange(of: model.notice) { _, trouble in say(trouble?.text(bundle: .strings(for: locale), locale: locale)) }
        .onChange(of: model.addCheck) { _, check in say(check?.text(bundle: .strings(for: locale), locale: locale)) }
        .task {
            // Subscribed before the opening sync, so that none of its changes is missed.
            let changes = await core.changes
            await withDiscardingTaskGroup { group in
                group.addTask { await model.appear() }
                group.addTask {
                    for await change in changes {
                        switch change {
                        case .syncStarted: await model.syncStarted()
                        // A part of a message left for a device: said under its name.
                        case .delivery: await model.loadQueue()
                        default: await model.load()
                        }
                    }
                }
            }
        }
    }

    // MARK: The state

    /// The state in a sentence and "Sync now" beside it, one under the other
    /// where the longest word of the sentence would be cut. Without a relay,
    /// what to do about it.
    private var stateBlock: some View {
        let state = model.state
        return VStack(alignment: .leading, spacing: Space.s2) {
            if !state.canSync {
                sentence(state)
            } else if typeSize.isAccessibilitySize {
                sentence(state)
                syncButton
            } else {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: Space.s3) {
                        sentence(state).modifier(WholeWords(text: title(of: state), font: Self.stateFont))
                        syncButton.fixedSize()
                    }
                    VStack(alignment: .leading, spacing: Space.s2) {
                        sentence(state)
                        syncButton
                    }
                }
            }
            if let note = state.note {
                Text(verbatim: String(localized: note, bundle: .strings(for: locale), locale: locale))
                    .font(.bBodySmall).foregroundStyle(Color.fgMuted)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("network.note")
            }
            // Out of date, it still applies: said here, not in the details.
            if model.moderation?.stale == true { bulletin(Color.warnFg) }
            if model.hasNoRelay {
                VStack(spacing: Space.s3) {
                    PrimaryButton("Add a relay", identifier: "network.add") { adding = true }
                    if model.showsReset {
                        SecondaryButton("Restore the default nodes") { confirmingReset = true }
                            .accessibilityIdentifier("network.reset")
                    }
                    resetFailure
                }
                .padding(.top, Space.s2)
            }
        }
    }

    /// Said to VoiceOver too: it comes long after the tap, or without one.
    private func say(_ text: String?) {
        if let text { model.announce(text) }
    }

    /// Why no relay answers, and another try.
    private func troubleBanner(_ trouble: NetworkModel.Trouble) -> some View {
        Banner(kind: .warning, verbatim: trouble.text(bundle: .strings(for: locale), locale: locale),
               action: trouble == .offline ? nil : Banner.Action(label: "Try again", hint: "Syncs again") {
                   guard !model.syncing else { return }
                   Task { await model.syncAndSay(locale: locale) }
               })
            .accessibilityIdentifier("network.trouble")
    }

    private static var stateFont: Font { BarkingFont.mono(.title3, size: 18, weight: .semibold) }

    private func title(of state: NetworkState) -> String {
        String(localized: state.title, bundle: .strings(for: locale), locale: locale)
    }

    private func sentence(_ state: NetworkState) -> some View {
        VStack(alignment: .leading, spacing: Space.s1) {
            Text(verbatim: title(of: state)).font(Self.stateFont).foregroundStyle(Color.fg)
                // Its longest word stays whole at the largest text.
                .dynamicTypeSize(...DynamicTypeSize.accessibility2)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("network.state")
            if state.canSync, let line = model.lastSyncLine(bundle: .strings(for: locale), locale: locale) {
                Text(verbatim: line).font(.bMeta).foregroundStyle(Color.fgMuted)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier(model.result == nil ? "network.lastSync" : "network.result")
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    /// Of one width, whether it waits or runs: the sentence beside it stays.
    private var syncButton: some View {
        let state = ButtonState(enabled: true, isLoading: model.syncing)
        return Button { Task { await model.syncAndSay(locale: locale) } } label: {
            Text("Sync now").lineLimit(1).minimumScaleFactor(0.6).opacity(model.syncing ? 0 : 1)
                .overlay { if model.syncing { ProgressView().tint(.onMedia) } }
        }
        .buttonStyle(BarkingButtonStyle(kind: .primary, state: state))
        .disabled(!state.isInteractive)
        .accessibilityLabel(Text("Sync now"))
        .accessibilityValue(model.syncing ? Text("In progress") : Text(verbatim: ""))
    }

    /// Redrawn each minute, so the age keeps up.
    private func bulletin(_ color: Color) -> some View {
        TimelineView(.everyMinute) { context in
            Text(verbatim: NetworkModel.bulletinLine(model.moderation, now: context.date,
                                                     bundle: .strings(for: locale), locale: locale))
                .font(.bMeta).foregroundStyle(color)
                .fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityIdentifier("network.bulletin")
    }

    // MARK: What waits

    /// How many messages wait, which opens "Pending", also at zero (§6.6),
    /// the three that expire first, and the sync's packets in a line.
    private var queueCard: some View {
        TimelineView(.everyMinute) { context in
            let queue = model.queue.map { NetworkQueue($0, now: context.date, locale: locale) }
            Card {
                VStack(alignment: .leading, spacing: 0) {
                    NavigationLink {
                        PendingView(core: core, network: model)
                    } label: {
                        queueTitle(queue).contentShape(.rect)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(Text(verbatim: model.title(of: queue, locale: locale)))
                    .accessibilityHint(Text("Opens what waits."))
                    .accessibilityIdentifier("network.pending")
                    if let queue {
                        ForEach(queue.lines) { line in
                            separator
                            WaitingLine(line: line).padding(.vertical, Space.s3)
                        }
                        if queue.syncPackets > 0 {
                            separator
                            Text("\(queue.syncPackets) sync packets, sent on their own").font(.bBodySmall).foregroundStyle(Color.fgMuted)
                                .fixedSize(horizontal: false, vertical: true)
                                .padding(.top, Space.s3)
                                .accessibilityIdentifier("network.pending.sync")
                        }
                    }
                    if model.queueFailed {
                        if let queue {
                            separator.padding(.top, queue.syncPackets > 0 ? Space.s3 : 0)
                            Text("This may have changed: the last read failed.").font(.bBodySmall).foregroundStyle(Color.fgMuted)
                                .fixedSize(horizontal: false, vertical: true)
                                .padding(.top, Space.s3)
                                .accessibilityIdentifier("network.pending.failed")
                        }
                        TextLink("Try again") { Task { await model.load() } }
                            .accessibilityIdentifier("network.pending.retry")
                    }
                }
                // The title is 44 pt high, the last line has room of its own.
                .padding(.top, -Space.s2)
                .padding(.bottom, bottomTrim(queue))
            }
        }
    }

    /// What the last thing on the card has under it already: the title alone
    /// as above it, a message or "Try again" a little more.
    private func bottomTrim(_ queue: NetworkQueue?) -> CGFloat {
        if model.queueFailed { return -Space.s3 }
        guard let queue, !queue.isEmpty else { return -Space.s2 }
        return queue.syncPackets == 0 ? -Space.s3 : 0
    }

    private func queueTitle(_ queue: NetworkQueue?) -> some View {
        let name = Text(verbatim: model.title(of: queue, locale: locale)).font(BarkingFont.mono(.subheadline, size: 14, weight: .semibold))
            .foregroundStyle(Color.fg).multilineTextAlignment(.leading)
        let all = Text("See all ›").font(BarkingFont.mono(.footnote, size: 13, weight: .medium)).foregroundStyle(Color.accent)
        return Group {
            if queue?.isEmpty == false {
                ViewThatFits(in: .horizontal) {
                    HStack(alignment: .firstTextBaseline, spacing: Space.s2) {
                        name.lineLimit(1)
                        Spacer(minLength: 0)
                        all.lineLimit(1)
                    }
                    VStack(alignment: .leading, spacing: Space.s1) {
                        name.fixedSize(horizontal: false, vertical: true)
                        all
                    }
                    .padding(.vertical, Space.s2)
                }
            } else {
                HStack(spacing: Space.s2) {
                    name.fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 0)
                    RowGlyph()
                }
            }
        }
        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
    }

    // MARK: The relays

    /// Without a relay, the buttons are above: the card is left with what
    /// else there is to open.
    private var showsRelays: Bool { !model.hasNoRelay || model.blockedCount > 0 || model.loadFailed }

    /// The nodes in use (§7.1), then the rest and the blocked ones behind
    /// a row each, "+ Add a relay" and, once a default node was removed,
    /// "Restore the default nodes".
    private var relaysCard: some View {
        Card {
            VStack(alignment: .leading, spacing: 0) {
                if !model.inUse.isEmpty {
                    Text("Relays in use · \(model.inUse.count)")
                        .font(BarkingFont.mono(.subheadline, size: 14, weight: .semibold)).foregroundStyle(Color.fg)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityAddTraits(.isHeader)
                        .padding(.bottom, Space.s3)
                }
                if model.loadFailed {
                    Banner(kind: .danger, title: "Couldn't load the relays. Try again.",
                           action: Banner.Action(label: "Try again", hint: "Reads the relays again") {
                               Task { await model.load() }
                           })
                        .accessibilityIdentifier("network.loadFailed")
                        .padding(.bottom, Space.s2)
                }
                if !model.loaded && !model.loadFailed {
                    // Never "No relay yet" before the relays were read.
                    HStack(spacing: Space.s2) {
                        ProgressView()
                        Text("Loading the relays…").font(.bBody).foregroundStyle(Color.fgMuted)
                    }
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("network.loading")
                    .padding(.bottom, Space.s2)
                } else if model.state == .noneInUse {
                    Text("No relay in use yet.")
                        .font(.bBody).foregroundStyle(Color.fgMuted)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.bottom, Space.s2)
                }
                ForEach(model.inUse, id: \.id) { node in
                    separator
                    NodeRow(node: node) { sharing = $0 }
                }
                if !model.others.isEmpty || model.blockedCount > 0 {
                    if !model.others.isEmpty {
                        if !model.inUse.isEmpty { separator }
                        NodeListLink(route: .others, title: String(localized: "Other known nodes (\(model.others.count))",
                                                                   bundle: .strings(for: locale), locale: locale),
                                     identifier: "network.others")
                    }
                    if model.blockedCount > 0 {
                        if !model.inUse.isEmpty || !model.others.isEmpty { separator }
                        NodeListLink(route: .blocked, title: String(localized: "Blocked nodes (\(model.blockedCount))",
                                                                    bundle: .strings(for: locale), locale: locale),
                                     identifier: "network.blocked")
                    }
                }
                if !model.hasNoRelay {
                    separator
                    VStack(alignment: .leading, spacing: 0) {
                        addedRelayLine
                        TextLink("+ Add a relay") { adding = true }
                        if model.showsReset {
                            TextLink("Restore the default nodes") { confirmingReset = true }
                                .accessibilityIdentifier("network.reset")
                        }
                        resetFailure
                    }
                    .id(Self.addId)
                }
            }
            // The links are 44 pt high.
            .padding(.bottom, model.resetError == nil ? -Space.s3 : 0)
        }
    }

    @ViewBuilder private var resetFailure: some View {
        if let e = model.resetError {
            Text(verbatim: e).font(.bBodySmall).foregroundStyle(Color.danger)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private static let addId = "network.add"

    /// "Backup relay list", then what it does and who sees it.
    private var listWebSwitch: some View {
        // Verbatim: a localized key would turn the address into a link.
        let text = Text(verbatim: NetworkModel.listWebText(bundle: .strings(for: locale), locale: locale))
        return VStack(alignment: .leading, spacing: Space.s2) {
            FormCard {
                Toggle(isOn: Binding(get: { model.listWeb ?? true }, set: { model.setListWeb($0) })) {
                    Text("Backup relay list").font(.bBody.weight(.semibold)).foregroundStyle(Color.fg)
                }
                .tint(Color.toggleOn)
                .disabled(model.listWeb == nil)
                .padding(.horizontal, FormRowMetrics.inset)
                .frame(minHeight: FormRowMetrics.minHeight(hasSubtitle: false))
                .accessibilityIdentifier("network.listWeb")
                .accessibilityHint(text)
            }
            if model.listWebNotSaved {
                Banner(kind: .danger, title: "Not saved. Try again.")
            }
            text.font(.bBodySmall).foregroundStyle(Color.fgMuted)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, Space.s1)
                .accessibilityHidden(true)
        }
    }

    /// The relay just added: being asked, then whether it answers.
    @ViewBuilder private var addedRelayLine: some View {
        if model.checkingRelay {
            HStack(spacing: Space.s2) {
                ProgressView()
                Text("Checking…").font(.bBody).foregroundStyle(Color.fgMuted)
            }
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("network.checking")
            .padding(.top, Space.s2)
        } else if let check = model.addCheck, let text = check.text(bundle: .strings(for: locale), locale: locale) {
            Group {
                if check == .nobodyAnswers {
                    Banner(kind: .warning, verbatim: text)
                } else {
                    StatusDot(check == .answers ? .ok : .waiting, verbatim: text)
                }
            }
            .accessibilityIdentifier("network.addCheck")
            .padding(.top, Space.s2)
        }
    }

    private var separator: some View { Rectangle().fill(Color.border).frame(height: 1) }

    // MARK: Technical details

    /// A bulletin not read yet is not said to be missing, and one out of date
    /// is above, under the state.
    private var showsBulletin: Bool { model.moderation != nil && model.moderation?.stale != true }
    private var hasDetails: Bool { showsBulletin || !model.terminal.isEmpty }

    /// Folded: the lines of the last sync and the date of the bulletin.
    private var detailsCard: some View {
        Card {
            VStack(alignment: .leading, spacing: Space.s3) {
                Button { showsDetails.toggle() } label: {
                    HStack(spacing: Space.s2) {
                        Text("Technical details").font(BarkingFont.mono(.subheadline, size: 14, weight: .semibold))
                            .foregroundStyle(Color.fg).multilineTextAlignment(.leading)
                            .frame(maxWidth: .infinity, alignment: .leading)
                        RowGlyph(icon: showsDetails ? "chevron-up" : "chevron")
                    }
                    .frame(minHeight: 44)
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityValue(showsDetails ? Text("Expanded") : Text("Collapsed"))
                .accessibilityIdentifier("network.details")
                if showsDetails {
                    if !model.terminal.isEmpty { terminal }
                    if showsBulletin { bulletin(Color.fgMuted) }
                }
            }
            .padding(.vertical, -Space.s2)
            .padding(.bottom, showsDetails ? Space.s2 : 0)
        }
    }

    private var terminal: some View {
        VStack(alignment: .leading, spacing: 2) {
            ForEach(model.terminal, id: \.self) { Text(verbatim: $0) }
        }
        .font(.bMeta)
        .foregroundStyle(Color.terminalFg)
        .padding(12).frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.terminalBg, in: .rect(cornerRadius: Radius.card))
        .overlay {
            // On Ink the block keeps an edge of its own.
            if scheme == .dark {
                RoundedRectangle(cornerRadius: Radius.card).strokeBorder(Color.accent.opacity(0.3), lineWidth: 1)
            }
        }
        .accessibilityElement(children: .combine)
    }

    /// A relay from a link, once confirmed. If it fails, the add sheet opens
    /// with the relay filled in and the error under it.
    private func addLinked(_ r: AppRouter.RelayLink) async {
        if await model.addAndCheck(id: r.id, addr: r.addr, kept: { Haptic.success.play() }) == .refused {
            relayId = r.id; relayAddr = r.addr
            adding = true
        }
    }

    /// A relay QR code read by the add sheet's camera fills the fields; the
    /// user still taps Add.
    private func scanned(_ data: Data?, _ text: String?) {
        guard let r = NetworkModel.scannedRelay(data, text: text) else { notARelay = true; return }
        relayId = r.id; relayAddr = r.addr
        notARelay = false
        scanning = false
        Haptic.success.play()
    }

    /// The scan from the relays' trouble: straight to "Add this relay?",
    /// without the form.
    private var scanSheet: some View {
        NavigationStack {
            Group {
                ScannerView(onBytes: { ask($0, $1) }, onText: { ask(nil, $0) },
                            unavailable: "The camera is not available. Paste the relay link instead.")
                if notARelay {
                    Text("This is not a Barking relay code").font(.bBodySmall).foregroundStyle(Color.danger)
                }
                SecondaryButton("Paste a relay link") { ask(nil, UIPasteboard.general.string) }
                    .accessibilityIdentifier("relay.paste")
            }
            .barkingScreen()
            .navigationTitle(Text("Add a relay"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { scanningRelay = false } }
            }
        }
        .presentationBackground(Color.surface)
    }

    private func ask(_ data: Data?, _ text: String?) {
        guard let r = NetworkModel.scannedRelay(data, text: text) else { notARelay = true; return }
        // The camera reads on until the sheet is gone.
        guard scannedRelay == nil else { return }
        scannedRelay = AppRouter.RelayLink(id: r.id, addr: r.addr)
        scanningRelay = false
        Haptic.success.play()
    }

    private var addSheet: some View {
        NavigationStack {
            Group {
                BarkingTextField("Identifier", text: $relayId, identifier: "relay.id")
                    .textInputAutocapitalization(.characters).autocorrectionDisabled()
                BarkingTextField("Address", text: $relayAddr, prompt: "ip:port", identifier: "relay.addr")
                    .keyboardType(.numbersAndPunctuation).autocorrectionDisabled()
                    .textInputAutocapitalization(.never)
                if scanning {
                    ScannerView(onBytes: { scanned($0, $1) }, onText: { scanned(nil, $0) },
                                unavailable: "The camera is not available. Paste the relay link instead.")
                    if notARelay {
                        Text("This is not a Barking relay code").font(.bBodySmall).foregroundStyle(Color.danger)
                    }
                } else {
                    SecondaryButton("Scan a relay QR code") { notARelay = false; scanning = true }
                        .accessibilityIdentifier("relay.scan")
                }
                SecondaryButton("Paste a relay link") {
                    if let s = UIPasteboard.general.string, let r = NetworkModel.parseRelay(link: s) {
                        relayId = r.id; relayAddr = r.addr
                    }
                }
                if let e = model.addError {
                    Text(LocalizedStringKey(e)).font(.bBodySmall).foregroundStyle(Color.danger)
                }
            }
            .barkingScreen()
            .navigationTitle(Text("Add a relay"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { adding = false } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Add") { Task { _ = await model.addAndCheck(id: relayId, addr: relayAddr, kept: { adding = false }) } }
                }
            }
        }
        .presentationBackground(Color.surface)
    }
}

/// A message that waits: who it is for, how long it has waited and has left,
/// where a part of it went. Never what it says.
private struct WaitingLine: View {
    let line: NetworkQueue.Line

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s1) {
            WaitingName(name: Text(verbatim: line.name).font(BarkingFont.sans(.subheadline, size: 15, weight: .semibold))
                .foregroundStyle(Color.fg), left: line.dots, warn: line.warn)
            ExpiryText(since: line.waited, expires: line.expires, warn: line.warn)
            if let left = line.left {
                Text(verbatim: left).font(.bMeta).foregroundStyle(Color.fgMuted)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(verbatim: line.spoken))
        .accessibilityIdentifier("network.waiting")
    }
}

/// Asks at least for the width of the longest word of `text`: beside another
/// view, a sentence then wraps between its words, never inside one.
private struct WholeWords: ViewModifier {
    let text: String
    let font: Font

    func body(content: Content) -> some View {
        ZStack(alignment: .leading) {
            ForEach(Array(Set(text.split(separator: " "))), id: \.self) { word in
                Text(verbatim: String(word)).font(font).fixedSize().frame(height: 0).hidden()
            }
            content.frame(idealWidth: 0, maxWidth: .infinity, alignment: .leading)
        }
    }
}
