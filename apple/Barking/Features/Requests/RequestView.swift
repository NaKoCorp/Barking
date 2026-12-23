import BarkingKit
import SwiftUI

/// A contact request's page (design decision 4): who they say they are,
/// the safety code that proves it, the history, then the answers. Nothing
/// of theirs is shown before it is accepted. Accepting hands over to the
/// new contact's conversation (`onAccepted`); refusing, blocking or the
/// request leaving the core goes back.
struct RequestView: View {
    let core: CoreService
    let onAccepted: (String) -> Void
    @State private var model: RequestModel
    @State private var alias = ""
    @State private var confirmRefuse = false
    @State private var confirmBlock = false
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
    @Environment(\.dismiss) private var dismiss
    @Environment(\.locale) private var locale
    @Environment(\.openURL) private var openURL

    /// `request`: what the list that opens the page knows of it.
    init(core: CoreService, fingerprint: String, request: ContactRequestInfo? = nil,
         onAccepted: @escaping (String) -> Void) {
        self.core = core
        self.onAccepted = onAccepted
        _model = State(initialValue: RequestModel(fingerprint: fingerprint, core: core, request: request))
    }

    private var quoted: String {
        DeclaredName.quoted(model.request?.displayName ?? "", fingerprint: model.fingerprint)
    }

    var body: some View {
        Group {
            header
            if model.nameClash {
                Banner(kind: .warning, title: "Same name as one of your contacts")
                    .accessibilityIdentifier("request.clash")
            }
            // Under who it says it comes from, where the warning would be.
            VStack(alignment: .leading, spacing: 0) {
                DataScene("invitation", shown: model.drawsScene, gap: Space.section)
                codeSection
            }
            if let request = model.request { historySection(request) }
            actions
            DangerZone {
                DangerButton("Decline", hint: "Nothing is sent. A new invitation brings it back.",
                             identifier: "request.refuse", enabled: model.canAct) {
                    confirmRefuse = true
                }
                DangerButton("Block", hint: "Their invitations and messages are dropped. They are not told.",
                             identifier: "request.block", enabled: model.canAct) {
                    confirmBlock = true
                }
                // Not held back by `canAct`: a report only opens an e-mail.
                DangerButton("Report",
                             hint: moderationKey == nil
                                 ? "Opens an e-mail to NakoCorp with this contact’s code. Your messages are not attached."
                                 : "Opens a report to NakoCorp: you choose the messages to attach.",
                             identifier: "request.report") {
                    if moderationKey != nil { reporting = true } else { confirmReport = true }
                }
            }
        }
        .barkingScreen()
        // Kept: with an empty title iOS 26 draws no bar behind the back button.
        .navigationTitle(Text("Invitation"))
        .toolbarTitleDisplayMode(.inline)
        // The danger zone ends the page: the floating tab bar would cover it.
        .toolbar(.hidden, for: .tabBar)
        .task {
            // Subscribe before reading: a change during the load is not lost.
            let changes = await core.changes
            await model.open()
            for await change in changes { await model.handle(change) }
        }
        .onChange(of: model.vanished) { _, gone in if gone { dismiss() } }
        .confirmationDialog(Text(verbatim: confirmation(.refuse).title), isPresented: $confirmRefuse,
                            titleVisibility: RequestConfirmation.titleVisibility) {
            Button("Decline", role: .destructive) { Task { finish(await model.refuse()) } }
                .accessibilityIdentifier("request.refuse.confirm")
        } message: {
            Text(verbatim: confirmation(.refuse).message)
        }
        .confirmationDialog(Text(verbatim: confirmation(.block).title), isPresented: $confirmBlock,
                            titleVisibility: RequestConfirmation.titleVisibility) {
            Button("Block", role: .destructive) { Task { blocked(await model.block()) } }
                .accessibilityIdentifier("request.block.confirm")
        } message: {
            Text(verbatim: confirmation(.block).message)
        }
        // A report is an e-mail the person sends (`ContactReport`); the
        // block is offered with it, never done without being asked.
        .confirmationDialog(Text(verbatim: confirmation(.report).title), isPresented: $confirmReport,
                            titleVisibility: RequestConfirmation.titleVisibility) {
            Button("Report") { report(thenBlock: false) }
                .accessibilityIdentifier("request.report.confirm")
            Button("Report and block", role: .destructive) { report(thenBlock: true) }
                .accessibilityIdentifier("request.report.block")
        } message: {
            Text(verbatim: confirmation(.report).message)
        }
        .supportAddressAlert(isPresented: $reportUnopened, code: ContactReport.code(model.fingerprint)) { afterReport() }
        .renewCardOffer(isPresented: $offersRenewal, core: core) { if closesAfterOffer { finish(true) } }
        .sheet(isPresented: $reporting, onDismiss: {
            if case .sent(let block) = reportOutcome {
                blockAfterReport = block
                afterReport()
            }
            reportOutcome = .cancelled
        }) {
            if let moderationKey {
                ReportSheet(core: core, target: .request(fingerprint: model.fingerprint), key: moderationKey) { outcome in
                    reportOutcome = outcome
                    reporting = false
                }
            }
        }
    }

    /// Opens the report in the mail app; with none, the address is shown
    /// first. The block, when asked for, comes after either.
    private func report(thenBlock: Bool) {
        blockAfterReport = thenBlock
        openURL(ContactReport.mail(fingerprint: model.fingerprint, bundle: .strings(for: locale), locale: locale)) { opened in
            if opened { afterReport() } else { reportUnopened = true }
        }
    }

    private func afterReport() {
        guard blockAfterReport else {
            offersRenewal = true
            return
        }
        blockAfterReport = false
        Task { blocked(await model.block()) }
    }

    /// Blocked: the renewal is offered, then the page closes.
    private func blocked(_ done: Bool) {
        guard done else { return finish(false) }
        closesAfterOffer = true
        offersRenewal = true
    }

    /// The dialog's words in the app's language, naming the person as the
    /// header does (their declared name, quoted).
    private func confirmation(_ kind: RequestConfirmation) -> (title: String, message: String) {
        let strings = Bundle.strings(for: locale)
        return (kind.title(name: quoted, bundle: strings, locale: locale),
                kind.message(bundle: strings, locale: locale))
    }

    /// The avatar, the declared name in quotes, and what that name is worth.
    private var header: some View {
        VStack(alignment: .leading, spacing: Space.s3) {
            Avatar(name: model.request?.initialName ?? String(model.fingerprint.prefix(8)), fingerprint: model.fingerprint, size: 64)
            ScreenTitle(verbatim: quoted, size: 22)
            Text("Introduces themselves as \(quoted). This name is not verified.")
                .font(.bBody).foregroundStyle(Color.fgMuted)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    /// The one proof of who they are: the page's rich moment.
    private var codeSection: some View {
        VStack(alignment: .leading, spacing: Space.s3) {
            SectionLabel("Safety code")
            CodeGrid(groups: model.codeGroups)
            FingerprintText(model.fingerprint).frame(maxWidth: .infinity)
            Text("Compare it aloud with the person before you accept.")
                .font(.bBody).foregroundStyle(Color.fgMuted)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private func historySection(_ request: ContactRequestInfo) -> some View {
        VStack(alignment: .leading, spacing: Space.s2) {
            SectionLabel("History")
            ForEach(RequestHistory.long(request, now: .now, bundle: .strings(for: locale), locale: locale),
                    id: \.self) { line in
                Text(verbatim: line).font(.bBody).foregroundStyle(Color.fg)
            }
            if RequestHistory.waitingCount(request) > 0 {
                Text("\(RequestHistory.waitingCount(request)) messages waiting. You can read them once you accept.")
                    .font(.bBody).foregroundStyle(Color.fgMuted)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private var actions: some View {
        VStack(alignment: .leading, spacing: Space.s3) {
            BarkingTextField("Alias (optional)", text: $alias,
                             error: model.error == .aliasTaken ? "This alias is already used" : nil,
                             identifier: "request.alias")
                .submitLabel(.done)
                .onChange(of: alias) { model.aliasEdited() }
            PrimaryButton("Accept", enabled: model.canAct, isLoading: model.isAccepting,
                          identifier: "request.accept") {
                Task {
                    if let contact = await model.accept(alias: alias) {
                        Haptic.success.play()
                        onAccepted(contact)
                    } else if model.error != nil {
                        Haptic.error.play()
                    }
                }
            }
            SecondaryButton(model.request?.hidden == true ? "Show in the list" : "Hide", enabled: model.canAct) {
                Task { await model.setHidden(!(model.request?.hidden ?? false)) }
            }
            .accessibilityIdentifier("request.hide")
            if model.error == .failed {
                Banner(kind: .danger, title: "Not saved. Try again.")
            }
            if model.error == .staleCard {
                Banner(kind: .warning, title: "This card is too old. Ask for a new one.")
                    .accessibilityIdentifier("request.staleCard")
            }
            if case .deviceTaken(let name, let fingerprint) = model.error {
                Banner(kind: .danger,
                       title: "This device already belongs to \(DeclaredName.quoted(name, fingerprint: fingerprint)).")
                    .accessibilityIdentifier("request.deviceTaken")
            }
        }
    }

    /// Refused or blocked: back to the list. A failure stays, said by the banner.
    private func finish(_ done: Bool) {
        if done {
            Haptic.success.play()
            dismiss()
        } else if model.error != nil {
            Haptic.error.play()
        }
    }
}

/// What Refuse, Block and Report ask before they act (invitations/rescue
/// §11.2): a visible title naming the person, then what follows for them.
enum RequestConfirmation {
    case refuse, block, report

    /// Always shown: the title says whom the answer is for.
    static let titleVisibility: Visibility = .visible

    /// "Decline “Léa”’s invitation?", "Block “Léa”?", "Report “Léa”?". `name`
    /// is quoted already.
    func title(name: String, bundle: Bundle = .main, locale: Locale = .current) -> String {
        switch self {
        case .refuse: String(localized: "Decline \(name)’s invitation?", bundle: bundle, locale: locale)
        case .block: String(localized: "Block \(name)?", bundle: bundle, locale: locale)
        case .report: String(localized: "Report \(name)?", bundle: bundle, locale: locale)
        }
    }

    func message(bundle: Bundle = .main, locale: Locale = .current) -> String {
        switch self {
        case .refuse:
            String(localized: "They aren’t told. If they invite you again, the invitation will come back here.",
                   bundle: bundle, locale: locale)
        case .block:
            String(localized: "No more invitations or messages from them. They aren’t told. You can unblock them in Settings.",
                   bundle: bundle, locale: locale)
        case .report:
            ContactReport.message(bundle: bundle, locale: locale)
        }
    }
}
