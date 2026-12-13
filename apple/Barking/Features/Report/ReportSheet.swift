import BarkingKit
import MessageUI
import SwiftUI

/// How the report sheet ended.
enum ReportOutcome: Equatable {
    case cancelled
    /// The e-mail was sent (or handed to another app): `block` when the
    /// person asked for the block with it.
    case sent(block: Bool)
}

/// The report sheet (anti-abuse spec §5.1): the reason, the messages to
/// attach, the recap with the consent, then the mail composer with the
/// sealed file; with no mail account, the share sheet and the address.
struct ReportSheet: View {
    @State private var model: ReportModel
    let onDone: (ReportOutcome) -> Void
    @Environment(\.locale) private var locale
    /// The file for the mail composer, once built.
    @State private var composing: ReportFileItem?
    /// No mail account: the file, written to the app's own temporary
    /// folder for the share sheet, and removed when it closes.
    @State private var sharing: ReportFileItem?
    /// That folder, removed once the share sheet closes.
    @State private var sharedDir: URL?
    /// The recap's symbol column grows with the text.
    @ScaledMetric(relativeTo: .subheadline) private var recapTile: CGFloat = 24

    init(core: CoreService, target: ReportTarget, key: Data, alsoBlock: Bool = false,
         onDone: @escaping (ReportOutcome) -> Void) {
        _model = State(initialValue: ReportModel(target: target, core: core, key: key, alsoBlock: alsoBlock))
        self.onDone = onDone
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: Space.section) {
                    switch model.step {
                    case .reason: reasonStep
                    case .messages: messagesStep
                    case .recap: recapStep
                    }
                }
                .padding(.horizontal, Space.gutter)
                .padding(.vertical, Space.s4)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .scrollBounceBehavior(.basedOnSize)
            .ctaBar { footer }
            .background(Color.surface)
            .navigationTitle(Text(title))
            // Where the person stands, under the title: not a kicker above the content.
            .navigationSubtitle(Text("Step \(model.position.index) of \(model.position.count)"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    if model.step == model.steps.first {
                        Button("Cancel") { onDone(.cancelled) }.accessibilityIdentifier("report.cancel")
                    } else {
                        Button("Back") { model.back() }.accessibilityIdentifier("report.back")
                    }
                }
            }
        }
        .presentationBackground(Color.surface)
        .accessibilityIdentifier("report.sheet")
        .task { await model.load() }
        .sheet(item: $composing) { item in
            MailComposer(file: item.file, subject: ContactReport.subject(bundle: .strings(for: locale), locale: locale),
                         body: model.mailBody(bundle: .strings(for: locale), locale: locale)) { sent in
                composing = nil
                if sent { onDone(.sent(block: model.alsoBlock)) }
            }
            .ignoresSafeArea()
        }
        .sheet(item: $sharing, onDismiss: removeShared) { item in
            ReportShareFallback(url: item.url!) {
                sharing = nil
                onDone(.sent(block: model.alsoBlock))
            }
        }
    }

    private var title: LocalizedStringKey {
        switch model.step {
        case .reason: "Why are you reporting?"
        case .messages: "Messages to attach"
        case .recap: "What leaves"
        }
    }

    // MARK: Step 1

    private var reasonStep: some View {
        VStack(alignment: .leading, spacing: Space.s4) {
            // Before anything else (spec §5.1): the emergency services and
            // PHAROS come first for child abuse or a danger right now.
            Banner(kind: .warning, title: "Child sexual abuse, or someone in danger now?",
                   message: "Call 112 first (17 for the police in France), and report the content on PHAROS, the French authorities’ platform.",
                   action: .init(label: "Open PHAROS", hint: "Opens internet-signalement.gouv.fr in Safari.") {
                       UIApplication.shared.open(URL(string: "https://www.internet-signalement.gouv.fr/")!)
                   })
            FormCard {
                ForEach(ReportModel.categories, id: \.self) { category in
                    Button { model.category = category } label: {
                        FormRow(title: Text(verbatim: ReportModel.title(category, bundle: .strings(for: locale), locale: locale))) {
                            Image(systemName: model.category == category ? "checkmark.circle.fill" : "circle")
                                .foregroundStyle(model.category == category ? Color.accent : Color.fgSoft)
                                .accessibilityHidden(true)
                        }
                    }
                    .accessibilityAddTraits(model.category == category ? .isSelected : [])
                    .accessibilityIdentifier("report.category.\(ReportModel.categories.firstIndex(of: category) ?? 0)")
                }
            }
        }
    }

    // MARK: Step 2

    private var messagesStep: some View {
        VStack(alignment: .leading, spacing: Space.s4) {
            Text("Choose the messages NakoCorp may read. None is chosen: you can also report without any.")
                .font(.bBody).foregroundStyle(Color.fgMuted)
                .fixedSize(horizontal: false, vertical: true)
            if model.loaded, model.messages.isEmpty {
                Text("They sent you no message a report can carry.")
                    .font(.bBody).foregroundStyle(Color.fgSoft)
            } else {
                FormCard {
                    ForEach(model.messages, id: \.id) { message in
                        let on = model.selection.contains(message.id)
                        Button { model.toggle(message.id) } label: {
                            HStack(alignment: .top, spacing: Space.s3) {
                                Image(systemName: on ? "checkmark.circle.fill" : "circle")
                                    .foregroundStyle(on ? Color.accent : Color.fgSoft)
                                    .accessibilityHidden(true)
                                messageText(message)
                                Spacer(minLength: 0)
                            }
                            .padding(FormRowMetrics.inset)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .contentShape(.rect)
                        }
                        .buttonStyle(.plain)
                        .accessibilityElement(children: .combine)
                        .accessibilityAddTraits(on ? .isSelected : [])
                        .accessibilityIdentifier("report.message.\(message.id)")
                    }
                }
            }
        }
    }

    private func messageText(_ message: ReportableMessage) -> some View {
        let strings = Bundle.strings(for: locale)
        return VStack(alignment: .leading, spacing: Space.s1) {
            Text(verbatim: ReportModel.date(message, locale: locale)).font(.bMeta).foregroundStyle(Color.fgSoft)
            ForEach(Array(ReportModel.lines(message, bundle: strings, locale: locale).enumerated()), id: \.offset) { _, line in
                Text(verbatim: line).font(.bBody).foregroundStyle(Color.fg)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    // MARK: Step 3

    private var recapStep: some View {
        let strings = Bundle.strings(for: locale)
        return VStack(alignment: .leading, spacing: Space.s4) {
            Text("The file is sealed: only NakoCorp can open it. Nothing leaves until you send the e-mail.")
                .font(.bBody).foregroundStyle(Color.fgMuted)
                .fixedSize(horizontal: false, vertical: true)
            // What the file carries, one line each, each with its own symbol.
            FormCard {
                ForEach(model.recapLines(bundle: strings, locale: locale), id: \.self) { line in
                    recapRow(symbol: line.symbol, text: line.text)
                }
                if let category = model.category {
                    recapRow(symbol: "flag",
                             text: String(localized: "Reason: \(ReportModel.title(category, bundle: strings, locale: locale))",
                                          bundle: strings, locale: locale))
                }
            }
            .accessibilityIdentifier("report.recap")
            if !model.chosen.isEmpty {
                VStack(alignment: .leading, spacing: Space.s2) {
                    SectionLabel("Messages attached")
                    FormCard {
                        ForEach(model.chosen, id: \.id) { message in
                            messageText(message).padding(FormRowMetrics.inset)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                    }
                }
            }
            FormCard {
                Toggle(isOn: $model.consent) {
                    Text("I agree that NakoCorp reads these messages").font(.bBody).foregroundStyle(Color.fg)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .tint(Color.toggleOn)
                .padding(FormRowMetrics.inset)
                .accessibilityIdentifier("report.consent")
            }
            // The block is a choice of its own, apart from the consent.
            FormCard {
                Toggle(isOn: $model.alsoBlock) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Block this contact too").font(.bBody).foregroundStyle(Color.fg)
                        Text("Once the e-mail is sent. They aren’t told.")
                            .font(BarkingFont.sans(.footnote, size: 13)).foregroundStyle(Color.fgMuted)
                    }
                    .fixedSize(horizontal: false, vertical: true)
                }
                .tint(Color.toggleOn)
                .padding(FormRowMetrics.inset)
                .accessibilityIdentifier("report.block")
            }
            if model.buildFailed {
                Banner(kind: .danger, title: "The report could not be prepared. Try again.")
            }
        }
    }

    /// A recap line: the symbol tile of a `FormRow`, the text in body weight.
    private func recapRow(symbol: String, text: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: Space.s3) {
            Image(systemName: symbol).font(.bSymbol(15, relativeTo: .subheadline, maximum: 22))
                .foregroundStyle(Color.fgMuted)
                .frame(width: min(recapTile, 32))
                .accessibilityHidden(true)
            Text(verbatim: text).font(.bBody).foregroundStyle(Color.fg)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, FormRowMetrics.inset)
        .padding(.vertical, Space.s3)
    }

    // MARK: Footer

    /// Disabled, the button says what is missing (design system: never a
    /// silent grey button).
    private var footer: some View {
        PrimaryButton(model.step == .recap ? "Open the e-mail" : "Continue",
                      enabled: model.canContinue, isLoading: model.building,
                      reason: missing, identifier: "report.continue") {
            if model.step == .recap { Task { await send() } } else { model.next() }
        }
    }

    private var missing: LocalizedStringKey? {
        switch model.step {
        case .reason: model.category == nil ? "Choose a reason to continue" : nil
        case .messages: nil
        case .recap: model.consent ? nil : "Turn on the agreement to open the e-mail"
        }
    }

    private func send() async {
        guard let file = await model.build() else { return }
        if MFMailComposeViewController.canSendMail() {
            composing = ReportFileItem(file: file)
        } else if let url = Self.writeShared(file) {
            sharedDir = url.deletingLastPathComponent()
            sharing = ReportFileItem(file: file, url: url)
        } else {
            // Not even the temporary folder: the file cannot go.
            sharing = nil
        }
    }

    /// The file in a folder of its own under the app's temporary folder
    /// (inside its container), for the share sheet.
    private static func writeShared(_ file: ReportFile) -> URL? {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("report-\(UUID().uuidString)", isDirectory: true)
        let url = dir.appendingPathComponent(file.name)
        do {
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            try file.bytes.write(to: url, options: [.completeFileProtection])
            return url
        } catch {
            try? FileManager.default.removeItem(at: dir)
            return nil
        }
    }

    private func removeShared() {
        guard let dir = sharedDir else { return }
        try? FileManager.default.removeItem(at: dir)
        sharedDir = nil
    }
}

/// A built file, for `.sheet(item:)`.
struct ReportFileItem: Identifiable {
    let id = UUID()
    let file: ReportFile
    var url: URL?
}

/// No mail account on this iPhone (spec §5.1): the file goes through the
/// share sheet, to the support address, which can be copied.
struct ReportShareFallback: View {
    let url: URL
    let onDone: () -> Void
    @State private var copied = false

    var body: some View {
        NavigationStack {
            // Scrolls: at the largest text sizes the buttons grow instead of truncating.
            ScrollView {
                VStack(alignment: .leading, spacing: Space.s4) {
                    Text("No mail account is set up on this iPhone. Share the report with the app you write e-mails with, to \(LegalLinks.supportAddress).")
                        .font(.bBody).foregroundStyle(Color.fg)
                        .fixedSize(horizontal: false, vertical: true)
                    ShareLink(item: url) {
                        ButtonLabel(title: "Share the report", kind: .primary, state: .enabled)
                    }
                    .buttonStyle(BarkingButtonStyle(kind: .primary, state: .enabled))
                    .accessibilityIdentifier("report.share")
                    SecondaryButton(copied ? "Address copied" : "Copy the address") {
                        UIPasteboard.general.string = LegalLinks.supportAddress
                        copied = true
                    }
                    .accessibilityIdentifier("report.copyAddress")
                }
                .padding(Space.gutter)
            }
            .scrollBounceBehavior(.basedOnSize)
            .background(Color.surface)
            .navigationTitle(Text("Send the report"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done", action: onDone).accessibilityIdentifier("report.fallback.done")
                }
            }
        }
        .accessibilityIdentifier("report.fallback")
    }
}

/// The system mail composer with the sealed file attached.
private struct MailComposer: UIViewControllerRepresentable {
    let file: ReportFile
    let subject: String
    let body: String
    /// True once sent or saved as a draft for later.
    let onFinish: (Bool) -> Void

    func makeUIViewController(context: Context) -> MFMailComposeViewController {
        let mail = MFMailComposeViewController()
        mail.mailComposeDelegate = context.coordinator
        mail.setToRecipients([LegalLinks.supportAddress])
        mail.setSubject(subject)
        mail.setMessageBody(body, isHTML: false)
        mail.addAttachmentData(file.bytes, mimeType: "application/octet-stream", fileName: file.name)
        return mail
    }

    func updateUIViewController(_ controller: MFMailComposeViewController, context: Context) {}

    func makeCoordinator() -> Coordinator { Coordinator(onFinish: onFinish) }

    final class Coordinator: NSObject, MFMailComposeViewControllerDelegate {
        let onFinish: (Bool) -> Void
        init(onFinish: @escaping (Bool) -> Void) { self.onFinish = onFinish }

        func mailComposeController(_ controller: MFMailComposeViewController,
                                   didFinishWith result: MFMailComposeResult, error: Error?) {
            onFinish(result == .sent || result == .saved)
        }
    }
}
