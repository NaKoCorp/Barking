import BarkingKit
import SwiftUI

/// Screen 6 of the mockup, plus renaming and deleting the contact. Three
/// parts (UI review U-21): Verify, Contact, and a danger zone.
struct SafetyCodeView: View {
    let core: CoreService
    @State private var model: ContactModel
    @State private var aliasDraft = ""
    @State private var aliasSaved = false
    @State private var aliasFailed = false
    /// Set once the contact is deleted: leaving then saves nothing.
    @State private var deleted = false
    @State private var confirmDelete = false
    @State private var confirmBlock = false
    @State private var blockFailed = false
    @State private var confirmReport = false
    /// "Report and block": the block follows the e-mail.
    @State private var blockAfterReport = false
    /// No mail app took the report: the address and the code are shown.
    @State private var reportUnopened = false
    /// After a block or a report: "Renew your card too?" (anti-abuse §7.2).
    @State private var offersRenewal = false
    /// The report sheet (anti-abuse §5.1), when the app has the moderation
    /// key; without it, the plain e-mail of `ContactReport`.
    @State private var reporting = false
    /// How the sheet ended, acted on once it is gone: an alert asked while
    /// it slides away is never shown.
    @State private var reportOutcome = ReportOutcome.cancelled
    private let moderationKey = ModerationKey.current()
    /// The block went through: the page closes once the offer is answered.
    @State private var closesAfterOffer = false
    @State private var showsMismatch = false
    @State private var showsMyCode = false
    /// A resend is under way: a second tap must not start another.
    @State private var resending = false
    /// Where the safety code ends, under this name, and the room its scene
    /// takes above it: nil until each is measured.
    @State private var codeEnd: FirstScreenSpot<String>?
    @State private var sceneHeight: CGFloat?
    /// The most the screen showed: the keyboard of the alias takes a part of
    /// it, and must not send the scene away.
    @State private var screenHeight: CGFloat = 0
    /// The scene had no room, and stays out for this visit: neither another
    /// name nor a keyboard that goes brings it in above what is being read.
    @State private var sceneLeftOut = false
    /// The invitation sent with the add, when shown right after it.
    private let inviteResult: AddContactModel.InviteResult?
    /// Opened from Contacts: "Send a message" opens the conversation.
    /// Nil from the conversation itself, which is already open.
    private let onMessage: (() -> Void)?
    @Environment(\.dismiss) private var dismiss
    @Environment(\.locale) private var locale
    @Environment(\.openURL) private var openURL

    init(core: CoreService, contact: String, known: KnownContact? = nil,
         inviteResult: AddContactModel.InviteResult? = nil, onMessage: (() -> Void)? = nil) {
        self.core = core
        self.inviteResult = inviteResult
        self.onMessage = onMessage
        _model = State(initialValue: ContactModel(contact: contact, core: core, known: known))
    }

    var body: some View {
        Group {
            VStack(alignment: .leading, spacing: Space.s3) {
                AvatarEditor(name: model.name, fingerprint: model.contact)
                ScreenTitle(model.name.isEmpty ? "Compare with this contact" : "Compare with \(model.name)", size: 22)
                VStack(alignment: .leading, spacing: 0) {
                    DataScene("same-code", shown: model.drawsScene(after: inviteResult), fits: sceneFits, gap: Space.s3)
                        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { sceneHeight = $0 }
                    Text("Read the numbers aloud, in person or on a call you trust. If they match, nobody sits between you.")
                        .font(.bBody).foregroundStyle(Color.fgMuted)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if let onMessage {
                    // Secondary: "The numbers match" stays the page's one primary action.
                    SecondaryButton("Send a message", action: onMessage)
                        .accessibilityIdentifier("contact.message")
                        .padding(.top, Space.s1)
                }
            }
            inviteNotice
            verifySection
            VStack(alignment: .leading, spacing: Space.s2) {
                SectionLabel("Contact")
                BarkingTextField("Alias", text: $aliasDraft, error: aliasFailed ? "Not saved. Try again." : nil,
                                 identifier: "contact.alias") { Task { await saveAlias() } }
                // SwiftUI has no "Save" key; Return saves, and so does leaving.
                .submitLabel(.done)
                .onChange(of: aliasDraft) { aliasSaved = false; aliasFailed = false }
                if aliasSaved {
                    HStack(spacing: Space.s1) {
                        Text(verbatim: "✓").font(.bSymbol(12, relativeTo: .caption, weight: .bold))
                            .accessibilityHidden(true)
                        Text("Saved").font(.bMeta)
                    }
                    .foregroundStyle(Color.ok)
                }
            }
            if model.showsInvite { inviteSection }
            if !model.devices.isEmpty { devicesSection }
            DangerZone {
                DangerButton("Report this contact",
                             hint: moderationKey == nil
                                 ? "Opens an e-mail to NakoCorp with this contact’s code. Your messages are not attached."
                                 : "Opens a report to NakoCorp: you choose the messages to attach.",
                             identifier: "contact.report") {
                    if moderationKey != nil { reporting = true } else { confirmReport = true }
                }
                DangerButton("Block this contact", hint: "Their messages stop reaching you. They are not told.",
                             identifier: "contact.block") {
                    confirmBlock = true
                }
                if blockFailed { Banner(kind: .danger, title: "Not saved. Try again.") }
                DangerButton("Delete this contact", hint: "The history is kept.", identifier: "contact.delete") {
                    confirmDelete = true
                }
            }
        }
        .barkingScreen()
        // Once the page is laid out: it is measured more than once as it opens.
        .task(id: sceneFits) {
            guard sceneFits == false, (try? await Task.sleep(for: .milliseconds(50))) != nil else { return }
            // Not when it leaves for another reason: it may come back.
            if model.drawsScene(after: inviteResult) != false { sceneLeftOut = true }
        }
        // The contact's name (§11.1), never empty: with an empty title iOS 26
        // draws no bar behind the back button, and the scrolled content runs
        // under the status bar unblurred.
        .navigationTitle(Text(verbatim: model.title(bundle: .strings(for: locale), locale: locale)))
        .toolbarTitleDisplayMode(.inline)
        // Pushed from the conversation, which hides the tab bar (U-26).
        .toolbar(.hidden, for: .tabBar)
        .task {
            await model.load()
            aliasDraft = model.alias
            // An invitation answered while the page is open.
            let changes = await core.changes
            for await change in changes { await model.handle(change) }
        }
        // A match is said (banner, haptic, VoiceOver), then the screen goes
        // back to the conversation; the mark can be removed from here later.
        .task(id: model.justVerified) {
            guard model.justVerified else { return }
            Haptic.success.play()
            AccessibilityNotification.Announcement(String(localized: "Verified")).post()
            try? await Task.sleep(for: .seconds(UIAccessibility.isVoiceOverRunning ? 3 : 1.5))
            if !Task.isCancelled { dismiss() }
        }
        // Back without Return still keeps a changed alias.
        .onDisappear {
            if !deleted, aliasDraft.trimmingCharacters(in: .whitespaces) != model.alias {
                Task { await saveAlias() }
            }
        }
        // Alerts, not confirmation dialogs: on iOS 26 a dialog floats as a
        // popover at the foot of the screen, far from what it confirms.
        .alert(Text("Delete \(model.name)?"), isPresented: $confirmDelete) {
            Button("Delete", role: .destructive) { deleted = true; Task { await model.delete(); dismiss() } }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("\(model.name) leaves your contacts on all your devices. They are not told.")
        }
        // Blocked, the contact leaves the chats: the chats list closes its
        // conversation once the change is published.
        .alert(Text("Block \(model.name)?"), isPresented: $confirmBlock) {
            Button("Block", role: .destructive) { block() }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Their messages will no longer reach you and they leave your chats, on all your devices. They are not told. You can unblock them in Settings.")
        }
        // A report is an e-mail the person sends (`ContactReport`); the
        // block is offered with it, never done without being asked.
        .alert(Text("Report \(model.name)?"), isPresented: $confirmReport) {
            Button("Report") { report(thenBlock: false) }
            Button("Report and block", role: .destructive) { report(thenBlock: true) }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(verbatim: ContactReport.message(bundle: .strings(for: locale), locale: locale))
        }
        .supportAddressAlert(isPresented: $reportUnopened, code: ContactReport.code(model.contact)) { afterReport() }
        .renewCardOffer(isPresented: $offersRenewal, core: core) { if closesAfterOffer { dismiss() } }
        .sheet(isPresented: $reporting, onDismiss: {
            if case .sent(let block) = reportOutcome {
                blockAfterReport = block
                afterReport()
            }
            reportOutcome = .cancelled
        }) {
            if let moderationKey {
                ReportSheet(core: core, target: .contact(fingerprint: model.contact), key: moderationKey) { outcome in
                    reportOutcome = outcome
                    reporting = false
                }
            }
        }
        .sheet(isPresented: $showsMismatch) { MismatchSheet() }
        .sheet(isPresented: $showsMyCode) { myCode }
    }

    /// The scene gives way to the code: a long name can leave room for only
    /// one of the two on the first screen. Nil until the page is laid out
    /// under the contact's name. The same answer with the scene and without.
    private var sceneFits: Bool? {
        if sceneLeftOut { return false }
        guard model.wasRead, let sceneHeight, let codeEnd, codeEnd.id == model.name, screenHeight > 0 else { return nil }
        return codeEnd.end - sceneHeight + DataScene.room("same-code", gap: Space.s3) <= screenHeight
    }

    /// What came of the invitation sent with the add (design decision 5);
    /// nothing when it went.
    @ViewBuilder private var inviteNotice: some View {
        switch inviteResult {
        case .tooLarge:
            Banner(kind: .info, title: "Your card is too large for an invitation",
                   message: "Show them your code instead.",
                   action: .init(label: "Show my code", hint: "Opens your code.") { showsMyCode = true })
                .accessibilityIdentifier("contact.inviteTooLarge")
        case .tooSoon(let at):
            if let text = model.tooSoonText(retryAt: at, bundle: .strings(for: locale), locale: locale) {
                Text(verbatim: text)
                    .font(.bBodySmall).foregroundStyle(Color.fgMuted)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("contact.inviteTooSoon")
            }
        case .failed:
            // No invitation is recorded, so the page offers no resend
            // (`offersInviteButton`): the code is the way left.
            Banner(kind: .info, title: "The invitation was not sent",
                   message: "Show them your code instead.",
                   action: .init(label: "Show my code", hint: "Opens your code.") { showsMyCode = true })
                .accessibilityIdentifier("contact.inviteFailed")
        case .staleCard:
            Banner(kind: .warning, title: "This card is too old. Ask for a new one.")
                .accessibilityIdentifier("contact.inviteStaleCard")
        case .sent, nil:
            EmptyView()
        }
    }

    /// My code, for the contact to scan when the invitation cannot carry it.
    private var myCode: some View {
        NavigationStack {
            ScrollView { MyCodeView(core: core).padding(Space.gutter) }
                .background(Color.surface)
                .navigationTitle(Text("My code"))
                .navigationBarTitleDisplayMode(.inline)
                .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close") { showsMyCode = false } } }
        }
        .presentationBackground(Color.surface)
    }

    private func feelFailure() { if model.saveFailed { Haptic.error.play() } }

    private func block() {
        Task {
            if await model.block() {
                deleted = true
                Haptic.success.play()
                closesAfterOffer = true
                offersRenewal = true
            } else {
                blockFailed = true
                Haptic.error.play()
            }
        }
    }

    /// Opens the report in the mail app; with none, the address is shown
    /// first. The block, when asked for, comes after either.
    private func report(thenBlock: Bool) {
        blockAfterReport = thenBlock
        openURL(ContactReport.mail(fingerprint: model.contact, bundle: .strings(for: locale), locale: locale)) { opened in
            if opened { afterReport() } else { reportUnopened = true }
        }
    }

    private func afterReport() {
        guard blockAfterReport else {
            offersRenewal = true
            return
        }
        blockAfterReport = false
        block()
    }

    /// The numbers, the fingerprint, and what the person found.
    private var verifySection: some View {
        VStack(alignment: .leading, spacing: Space.s3) {
            SectionLabel("Verify")
            CodeGrid(groups: model.groups)
                .onFirstScreen(id: model.name) { spot in
                    codeEnd = spot
                    screenHeight = max(screenHeight, spot.screen)
                }
            HStack {
                Rectangle().fill(Color.border).frame(height: 1)
                Text("fingerprint").font(BarkingFont.mono(.caption2, size: 11)).foregroundStyle(Color.fgSoft)
                    // Whole at every size: the rules give way.
                    .fixedSize()
                Rectangle().fill(Color.border).frame(height: 1)
            }
            FingerprintText(model.contact).frame(maxWidth: .infinity)
            Text("The same code shows on all your linked devices: verifying here is enough.")
                .font(BarkingFont.sans(.footnote, size: 13)).foregroundStyle(Color.fgSoft)
                .fixedSize(horizontal: false, vertical: true)
            // The core did not record the mark (or its removal): never silent.
            if model.saveFailed {
                Banner(kind: .danger, title: "Not saved. Try again.")
            }
            if model.justVerified {
                HStack(spacing: Space.s2) {
                    Text(verbatim: "✓").font(.bSymbol(15, relativeTo: .subheadline, weight: .bold))
                        .accessibilityHidden(true)
                    Text("Verified").font(.bBody.weight(.semibold))
                }
                .foregroundStyle(Color.ok)
                .padding(Space.s3)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color.okBg, in: .rect(cornerRadius: Radius.chip))
                .accessibilityElement(children: .combine)
            } else if model.verified {
                Text("✓ verified · safety code matched").font(.bBody).foregroundStyle(Color.ok)
                SecondaryButton("Remove the verified mark", isLoading: model.saving == .undo) {
                    Task { await model.undo(); feelFailure() }
                }
                waitNote
            } else {
                if model.mismatched {
                    // The advice stays once the sheet is closed.
                    Banner(kind: .danger, title: "The numbers do not match",
                           message: "Don't send anything sensitive yet. Compare again in person or on a call you trust.")
                }
                // The record can wait seconds behind a sync: the button
                // answers the tap at once, and nothing else can be tapped.
                PrimaryButton("The numbers match", isLoading: model.saving == .match, identifier: "contact.match") {
                    Task { await model.match(); feelFailure() }
                }
                waitNote
                SecondaryButton("They don't match", enabled: model.saving == nil) {
                    model.mismatch()
                    showsMismatch = true
                }
            }
        }
        // The tap is felt at once, before the record; success follows.
        .sensoryFeedback(Haptic.send.feedback, trigger: model.saving) { _, now in now != nil }
        .barkingAnimation(Motion.feedback, value: model.waitingForSync)
    }
}

/// "They don't match": what to do now, in words the core backs (nothing is
/// blocked; the person decides). One dismiss, in the toolbar.
private struct MismatchSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.dynamicTypeSize) private var size

    var body: some View {
        NavigationStack {
            Group {
                HStack(alignment: .firstTextBaseline, spacing: Space.s2) {
                    Text(verbatim: "✗").font(.bSymbol(20, relativeTo: .title3, weight: .bold))
                        .foregroundStyle(Color.danger)
                        .accessibilityHidden(true)
                    ScreenTitle("The numbers do not match", size: 22)
                }
                Text("Don't send anything sensitive yet. Compare again in person or on a call you trust.")
                    .font(.bBodyLarge).foregroundStyle(Color.fg)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .barkingScreen()
            .navigationTitle(Text("Safety code"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close") { dismiss() } } }
        }
        // At AX sizes the copy needs the whole height.
        .presentationDetents(size.isAccessibilitySize ? [.large] : [.medium, .large])
        .presentationBackground(Color.surface)
    }
}

extension SafetyCodeView {
    /// Past a second behind a sync, why the spinner still turns: the tap
    /// was taken, the record waits its turn. Said once to VoiceOver.
    @ViewBuilder fileprivate var waitNote: some View {
        if model.waitingForSync {
            Text("Saving once the sync in progress ends")
                .font(.bBodySmall).foregroundStyle(Color.fgMuted)
                .multilineTextAlignment(.center)
                .frame(maxWidth: .infinity)
                .fixedSize(horizontal: false, vertical: true)
                .transition(.opacity)
                .onAppear {
                    AccessibilityNotification.Announcement(
                        String(localized: "Saving once the sync in progress ends")).post()
                }
                .accessibilityIdentifier("contact.verify.waiting")
        }
    }

    /// "Saved" only once the core holds the alias; otherwise say so.
    fileprivate func saveAlias() async {
        let wanted = aliasDraft.trimmingCharacters(in: .whitespaces)
        await model.rename(aliasDraft)
        aliasSaved = model.alias == wanted
        aliasFailed = !aliasSaved
        if aliasSaved { AccessibilityNotification.Announcement(String(localized: "Saved")).post() }
    }


    /// The last invitation and its resend (design decision 6). Redrawn each
    /// minute, so "2 h ago" and "Possible in 5 h" keep up with the clock.
    fileprivate var inviteSection: some View {
        TimelineView(.everyMinute) { context in
            VStack(alignment: .leading, spacing: Space.s2) {
                SectionLabel("Invitation")
                inviteState(now: context.date)
                    .font(.bBody).foregroundStyle(Color.fg)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("contact.invite.state")
                if model.inviteAction == .inviteAgain {
                    Text("If \(model.name) deleted you, a new invitation lets them add you back.")
                        .font(.bBodySmall).foregroundStyle(Color.fgMuted)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if model.offersInviteButton(after: inviteResult) { resendButton }
                if model.resendTooLarge {
                    Banner(kind: .info, title: "Your card is too large for an invitation",
                           message: "Show them your code instead.",
                           action: .init(label: "Show my code", hint: "Opens your code.") { showsMyCode = true })
                        .accessibilityIdentifier("contact.invite.tooLarge")
                } else if model.resendStaleCard {
                    Banner(kind: .warning, title: "This card is too old. Ask for a new one.")
                        .accessibilityIdentifier("contact.invite.staleCard")
                } else if model.resendFailed {
                    Banner(kind: .danger, title: "Not sent. Try again in a moment.")
                }
            }
        }
    }

    /// "Invitation sent · 2 h ago", "No answer · sent 8 d ago", "Accepted";
    /// the date in the app's language, as the text around it.
    @ViewBuilder fileprivate func inviteState(now: Date) -> some View {
        let ago = { (at: UInt64) in
            RequestHistory.relative(Date(timeIntervalSince1970: TimeInterval(at)), now: now, locale: locale)
        }
        switch model.invite {
        case .sent(let at): Text("Invitation sent · \(ago(at))")
        case .unanswered(let at): Text("No answer · sent \(ago(at))")
        case .accepted: Text("Accepted")
        case .none: Text("No invitation sent")
        }
    }

    /// Before the delay, the button says when it opens: "Possible in 5 h",
    /// read in words, not only dimmed. VoiceOver hears the action first.
    @ViewBuilder fileprivate var resendButton: some View {
        if let hours = model.hoursUntilRetry {
            SecondaryButton("Possible in \(hours) h", enabled: false) {}
                .accessibilityLabel(Text("Resend the invitation"))
                .accessibilityValue(Text("Possible in \(hours) h"))
                .accessibilityIdentifier("contact.invite.resend")
        } else {
            SecondaryButton(inviteLabel, enabled: !resending) {
                resending = true
                Task {
                    await model.resend()
                    resending = false
                }
            }
            .accessibilityIdentifier("contact.invite.resend")
        }
    }

    fileprivate var inviteLabel: LocalizedStringKey {
        switch model.inviteAction {
        case .send: "Send an invitation"
        case .resend: "Resend the invitation"
        case .inviteAgain: "Invite again"
        }
    }

    /// The contact's devices, with the date each was added to its card.
    fileprivate var devicesSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            SectionLabel("Devices")
            ForEach(model.devices, id: \.id) { d in
                HStack {
                    Text(verbatim: d.name).font(BarkingFont.mono(.subheadline, size: 14, weight: .semibold))
                        .foregroundStyle(Color.fg)
                    Spacer(minLength: 0)
                    Text("added \(Date(timeIntervalSince1970: TimeInterval(d.issuedAt)).formatted(date: .abbreviated, time: .omitted))")
                        .font(.caption).foregroundStyle(Color.fgSoft)
                }
                .frame(minHeight: 36)
                .accessibilityElement(children: .combine)
            }
        }
    }
}
