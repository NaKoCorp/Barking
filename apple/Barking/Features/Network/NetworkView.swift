import BarkingKit
import SwiftUI

/// Screen 7 of the mockup, Internet only.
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
    @Environment(AppRouter.self) private var router
    @Environment(\.colorScheme) private var scheme
    @Environment(\.locale) private var locale

    init(core: CoreService) {
        self.core = core
        _model = State(initialValue: NetworkModel(core: core))
    }

    var body: some View {
        NavigationStack {
            ScrollViewReader { proxy in
                ScrollView {
                    VStack(alignment: .leading, spacing: Space.s2) {
                        internetCard
                        if let trouble = model.notice { troubleBlock(trouble).padding(.top, Space.s1) }
                        syncCard.padding(.top, Space.s3)
                        // 24 pt above a section label, 8 below (U-14).
                        SectionLabel("Internet relays").padding(.top, Space.section - Space.s2)
                        relaysCard
                        // A quiet line under the card (§7.1).
                        Text("Relays keep your sealed messages until your contacts pick them up. Tap a relay to see who hosts it and how it behaves.")
                            .font(.bBodySmall).foregroundStyle(Color.fgMuted)
                            .fixedSize(horizontal: false, vertical: true)
                            .padding(.horizontal, Space.s1)
                        listWebSwitch.padding(.top, Space.s3)
                    }
                    .padding(.horizontal, Space.gutter)
                    .padding(.vertical, Space.s4)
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
                case .node(let id): NodeDetailView(core: core, id: id)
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
        .onChange(of: model.notice) { _, trouble in announce(trouble?.text(bundle: .strings(for: locale), locale: locale)) }
        .onChange(of: model.addCheck) { _, check in announce(check?.text(bundle: .strings(for: locale), locale: locale)) }
        .task {
            // Subscribed before the opening sync, so that none of its changes is missed.
            let changes = await core.changes
            await withDiscardingTaskGroup { group in
                group.addTask { await model.appear() }
                group.addTask {
                    for await change in changes {
                        switch change {
                        case .syncStarted: await model.syncStarted()
                        // Anything but a delivery state can move the queue or the relays.
                        case .delivery: continue
                        default: await model.load()
                        }
                    }
                }
            }
        }
    }

    /// The transport, then its state as a glyph and a word (U-19). The ≋
    /// names the transport; the status dot is the only colour of state.
    private var internetCard: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Text(verbatim: "≋").font(.bSymbol(13, relativeTo: .subheadline, weight: .bold))
                    .foregroundStyle(Color.transportNet).accessibilityHidden(true)
                Text(verbatim: "Internet").font(BarkingFont.mono(.subheadline, size: 14, weight: .semibold))
                    .foregroundStyle(Color.fg)
            }
            StatusDot(model.status.dot, label: model.status.label)
            if let at = model.lastSync {
                Text("last sync \(at.formatted(date: .omitted, time: .shortened))")
                    .font(.bMeta).foregroundStyle(Color.fgSoft)
            }
            // Redrawn each minute, so the age keeps up.
            TimelineView(.everyMinute) { context in
                Text(verbatim: NetworkModel.bulletinLine(model.moderation, now: context.date,
                                                         bundle: .strings(for: locale), locale: locale))
                    .font(.bMeta)
                    .foregroundStyle(model.moderation?.stale == true ? Color.warnFg : Color.fgSoft)
            }
            .accessibilityIdentifier("network.bulletin")
        }
        .padding(16).frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.surfaceCard, in: .rect(cornerRadius: Radius.card))
        .overlay(alignment: .top) { Rectangle().fill(Color.transportNet).frame(height: 3) }
        .clipShape(.rect(cornerRadius: Radius.card))
        .overlay(RoundedRectangle(cornerRadius: Radius.card).stroke(Color.border, lineWidth: 1))
        // One VoiceOver element (U-36): "Internet, Reachable, last sync 11:58".
        .accessibilityElement(children: .combine)
    }

    /// Said to VoiceOver too: it comes long after the tap, or without one.
    private func announce(_ text: String?) {
        if let text { AccessibilityNotification.Announcement(text).post() }
    }

    /// Why no relay answers, then what can be done about it. The scan only
    /// when the relays are at fault, and after another try.
    private func troubleBlock(_ trouble: NetworkModel.Trouble) -> some View {
        VStack(alignment: .leading, spacing: Space.s2) {
            Banner(kind: .warning, verbatim: trouble.text(bundle: .strings(for: locale), locale: locale),
                   action: trouble == .offline ? nil : Banner.Action(label: "Try again", hint: "Syncs again") {
                       guard !model.syncing else { return }
                       Task { await model.syncNow() }
                   })
                .accessibilityIdentifier("network.trouble")
            if model.offersScan {
                SecondaryButton("Scan a relay QR code") { scanningRelay = true }
                    .accessibilityIdentifier("network.scan")
            }
        }
    }

    /// Pending packets, "Sync now" (loading while it runs), then what the
    /// sync did, and the CLI lines in the terminal block.
    private var syncCard: some View {
        Card {
            VStack(alignment: .leading, spacing: 12) {
                // Opens "Pending" (§6.6): a 44 pt row with a chevron, also at zero.
                NavigationLink {
                    PendingView(core: core)
                } label: {
                    HStack(spacing: Space.s2) {
                        Text(verbatim: NetworkModel.pendingLine(model.pending, bundle: .strings(for: locale), locale: locale))
                            .font(BarkingFont.mono(.subheadline, size: 14, weight: .semibold)).foregroundStyle(Color.fg)
                            .multilineTextAlignment(.leading)
                            .frame(maxWidth: .infinity, alignment: .leading)
                        RowGlyph()
                    }
                    .frame(minHeight: 44)
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("network.pending")
                PrimaryButton("Sync now", isLoading: model.syncing) { Task { await model.syncNow() } }
                if let result = model.result, !model.syncing {
                    StatusDot(result.dot, verbatim: result.text)
                        .accessibilityIdentifier("network.result")
                }
                if !model.terminal.isEmpty {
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
                            RoundedRectangle(cornerRadius: Radius.card)
                                .strokeBorder(Color.accent.opacity(0.3), lineWidth: 1)
                        }
                    }
                    .accessibilityElement(children: .combine)
                }
            }
        }
    }

    /// The nodes in use (§7.1), then the rest and the blocked ones behind
    /// a row each, "+ Add a relay" and, once a default node was removed,
    /// "Restore the default nodes".
    private var relaysCard: some View {
        Card {
            VStack(alignment: .leading, spacing: 0) {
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
                } else if model.inUse.isEmpty {
                    Text(model.others.isEmpty ? "No relay yet." : "No relay in use yet.")
                        .font(.bBody).foregroundStyle(Color.fgMuted)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.bottom, Space.s2)
                }
                ForEach(Array(model.inUse.enumerated()), id: \.element.id) { i, node in
                    if i > 0 { separator }
                    NodeRow(node: node) { sharing = $0 }
                }
                if !model.others.isEmpty || model.blockedCount > 0 {
                    if !model.inUse.isEmpty { separator }
                    if !model.others.isEmpty {
                        NodeListLink(route: .others, title: String(localized: "Other known nodes (\(model.others.count))",
                                                                   bundle: .strings(for: locale), locale: locale),
                                     identifier: "network.others")
                    }
                    if model.blockedCount > 0 {
                        NodeListLink(route: .blocked, title: String(localized: "Blocked nodes (\(model.blockedCount))",
                                                                    bundle: .strings(for: locale), locale: locale),
                                     identifier: "network.blocked")
                    }
                }
                VStack(alignment: .leading, spacing: Space.s1) {
                    addedRelayLine
                    TextLink("+ Add a relay") { adding = true }
                    if model.showsReset {
                        TextLink("Restore the default nodes") { confirmingReset = true }
                            .accessibilityIdentifier("network.reset")
                    }
                    if let e = model.resetError {
                        Text(verbatim: e).font(.bBodySmall).foregroundStyle(Color.danger)
                    }
                }
                .padding(.top, Space.s1)
                .id(Self.addId)
            }
        }
    }

    private static let addId = "network.add"

    /// "Backup relay list", then what it does and who sees it.
    private var listWebSwitch: some View {
        // Verbatim: a localized key would turn the address into a link.
        let text = Text(verbatim: NetworkModel.listWebText(bundle: .strings(for: locale), locale: locale))
        return VStack(alignment: .leading, spacing: Space.s2) {
            FormCard {
                Toggle(isOn: Binding(get: { model.listWeb ?? true }, set: { on in Task { await model.setListWeb(on) } })) {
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
