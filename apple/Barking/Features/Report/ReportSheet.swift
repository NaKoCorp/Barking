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

    init(core: CoreService, target: ReportTarget, key: Data, alsoBlock: Bool = false,
         onDone: @escaping (ReportOutcome) -> Void) {
        _model = State(initialValue: ReportModel(target: target, core: core, key: key, alsoBlock: alsoBlock))
        self.onDone = onDone
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: Space.section) {
                    Text("Step \(model.position.index) of \(model.position.count)")
                        .font(.bMeta).foregroundStyle(Color.fgSoft)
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
            .safeAreaInset(edge: .bottom) { footer }
            .background(Color.surface)
            .navigationTitle(Text(title))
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
            Card {
                VStack(alignment: .leading, spacing: Space.s2) {
                    ForEach(Array(model.recap(bundle: strings, locale: locale).enumerated()), id: \.offset) { _, line in
                        Label { Text(verbatim: line).fixedSize(horizontal: false, vertical: true) } icon: {
                            Image(systemName: "doc.text").foregroundStyle(Color.accent)
                        }
                        .font(.bBody).foregroundStyle(Color.fg)
                    }
                    if let category = model.category {
                        Label {
                            Text(verbatim: String(localized: "Reason: \(ReportModel.title(category, bundle: strings, locale: locale))",
                                                  bundle: strings, locale: locale))
                        } icon: { Image(systemName: "tag").foregroundStyle(Color.accent) }
                        .font(.bBody).foregroundStyle(Color.fg)
                    }
                }
                .accessibilityIdentifier("report.recap")
            }
            if !model.chosen.isEmpty {
                FormCard {
                    ForEach(model.chosen, id: \.id) { message in
                        messageText(message).padding(FormRowMetrics.inset)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }
            FormCard {
                Toggle(isOn: $model.consent) {
                    Text("I agree that NakoCorp reads these messages").font(.bBody).foregroundStyle(Color.fg)
                }
                .tint(Color.accent)
                .padding(FormRowMetrics.inset)
                .accessibilityIdentifier("report.consent")
                Toggle(isOn: $model.alsoBlock) {
                    Text("Block this contact too").font(.bBody).foregroundStyle(Color.fg)
                }
                .tint(Color.accent)
                .padding(FormRowMetrics.inset)
                .accessibilityIdentifier("report.block")
            }
            if model.buildFailed {
                Banner(kind: .danger, title: "The report could not be prepared. Try again.")
            }
        }
    }

    // MARK: Footer

    private var footer: some View {
        PrimaryButton(model.step == .recap ? "Open the e-mail" : "Continue",
                      enabled: model.canContinue, isLoading: model.building) {
            if model.step == .recap { Task { await send() } } else { model.next() }
        }
        .accessibilityIdentifier("report.continue")
        .padding(.horizontal, Space.gutter)
        .padding(.vertical, Space.s3)
        .background(Color.surface)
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
            VStack(alignment: .leading, spacing: Space.s4) {
                Text("No mail account is set up on this iPhone. Share the report with the app you write e-mails with, to \(LegalLinks.supportAddress).")
                    .font(.bBody).foregroundStyle(Color.fg)
                    .fixedSize(horizontal: false, vertical: true)
                ShareLink(item: url) {
                    Label("Share the report", systemImage: "square.and.arrow.up")
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
                .tint(Color.accentFill)
                .accessibilityIdentifier("report.share")
                SecondaryButton(copied ? "Address copied" : "Copy the address") {
                    UIPasteboard.general.string = LegalLinks.supportAddress
                    copied = true
                }
                .accessibilityIdentifier("report.copyAddress")
                Spacer()
            }
            .padding(Space.gutter)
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
