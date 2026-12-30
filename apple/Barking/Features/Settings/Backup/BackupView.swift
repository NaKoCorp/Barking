import BarkingKit
import SwiftUI

/// Settings › Contacts backup (spec §11.5): what it holds and who sees what
/// before it is on, then how the last write went and a single way out.
struct BackupView: View {
    let core: CoreService
    let model: BackupModel
    @Environment(RootController.self) private var root

    var body: some View {
        Group {
            switch model.phase {
            case .loading:
                if model.loadFailed {
                    TextLink("Try again", glyph: "›") { Task { await model.load() } }
                        .accessibilityIdentifier("backup.reload")
                } else {
                    ProgressView().frame(maxWidth: .infinity)
                }
            case .linked:
                linked
            case .restorePending:
                restorePending
            case .off:
                activation
            case .on(let health):
                state(health)
            }
            if model.failed {
                Banner(kind: .danger, title: "Something went wrong. Your data is safe.")
            }
        }
        .barkingScreen()
        .navigationTitle(Text("Contacts backup"))
        .toolbarTitleDisplayMode(.inline)
        .task { await model.load() }
        .confirmationDialog("Erase your backup from the network?", isPresented: Binding(
            get: { model.confirmingErase }, set: { model.confirmingErase = $0 }),
                            titleVisibility: .visible) {
            Button("Turn off and erase from the network", role: .destructive) {
                Task { await model.confirmErase() }
            }
        } message: {
            // F6: a node down during the erase keeps its copy until it expires.
            Text(verbatim: "\(String(localized: "The nodes holding it erase it. Your contacts stay on this phone."))\n\(String(localized: "A node that cannot be reached may keep the encrypted copy up to 90 days."))")
        }
        .confirmationDialog("Go on without your backup?", isPresented: Binding(
            get: { model.confirmingAbandon }, set: { model.confirmingAbandon = $0 }),
                            titleVisibility: .visible) {
            Button("Go on without your backup", role: .destructive) {
                Task { await model.confirmAbandon() }
            }
        } message: {
            // Going on without it only stops looking for it (`abandon_restore`).
            Text(verbatim: "\(String(localized: "The contacts in your backup won’t come back. You can then turn on a new backup."))\n\(String(localized: "Nothing is erased from the nodes: they may keep the old encrypted copy up to 90 days."))")
        }
    }

    // MARK: Off

    /// What is backed up, what never is, what the nodes see, how long, and
    /// the risk; then the one button.
    private var activation: some View {
        Group {
            if let erase = model.pendingErase {
                VStack(alignment: .leading, spacing: Space.s1) {
                    erasing(erase)
                    TextLink("Retry erasing", glyph: "›") { Task { await model.retryErase() } }
                        .disabled(model.busy)
                        .accessibilityIdentifier("backup.retryErase")
                }
            }
            restoreBanner
            VStack(alignment: .leading, spacing: 0) {
                DataScene("contacts-copy", shown: model.drawsScene)
                facts
            }
            Banner(kind: .warning, title: "Whoever has your phrase can read your contact list.")
            PrimaryButton("Turn on backup", isLoading: model.busy, identifier: "backup.enable") {
                Task { await model.enable() }
            }
        }
    }

    /// Off here, still on some nodes (R48, R57): how many are left, what
    /// becomes of one that never answers, and that nothing has to be done.
    private func erasing(_ erase: EraseSummary) -> some View {
        VStack(alignment: .leading, spacing: Space.s2) {
            Banner(kind: .warning, verbatim: BackupModel.erasingLine(erase))
                .accessibilityIdentifier("backup.erasing")
            Text(verbatim: BackupModel.erasingNote(erase))
                .font(BarkingFont.sans(.footnote, size: 13)).foregroundStyle(Color.fgMuted)
                .fixedSize(horizontal: false, vertical: true)
            // The deletion needs the root, open only while the app is in front.
            note("The app tries again by itself while it is open on the iPhone that holds your phrase.")
        }
    }

    private var facts: some View {
        VStack(alignment: .leading, spacing: Space.s3) {
            paragraph("Backed up: your contacts, their aliases, compared codes, blocks, and removed contacts so they don’t come back.")
            paragraph("Never backed up: messages, photos, invitations.")
            // What a relay could see gets the purple rule, as in `DeliveryTimeline`.
            paragraph("Nodes can see: an encrypted block whose size is rounded (16 KB to 1 MB), the time of each write, that these writes come from the same person, and the IP address of whoever writes. Not your identity, not your contacts.")
                .padding(.leading, Space.s2)
                .overlay(alignment: .leading) { Rectangle().fill(Color.accent).frame(width: 2) }
            note("Kept 90 days after the last write.")
            // Writes need the root, open only while the app is in front.
            note("Backups are written while the app is open on the iPhone that holds your phrase.")
            who
        }
    }

    // MARK: On

    @ViewBuilder private func state(_ health: BackupModel.Health) -> some View {
        restoreBanner
        VStack(alignment: .leading, spacing: Space.s2) {
            if let status = model.status, let line = BackupModel.statusLine(status, now: .now) {
                Text(verbatim: line).font(.bBody).foregroundStyle(Color.fg)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("backup.status")
            }
            switch health {
            case .partial(let nodes):
                Text(verbatim: BackupModel.partialLine(nodes: nodes))
                    .font(.bBodySmall.weight(.semibold)).foregroundStyle(Color.warnFg)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("backup.partial")
            case .notYet, .unreachable:
                if health == .notYet, let status = model.status {
                    Text(verbatim: BackupModel.notYetLine(status))
                        .font(.bBodySmall.weight(.semibold)).foregroundStyle(Color.warnFg)
                        .fixedSize(horizontal: false, vertical: true)
                }
                TextLink("Try again", glyph: "›") { Task { await model.retryWrite { await root.unlockOnDemand($0) } } }
                    .disabled(model.busy)
                    .accessibilityIdentifier("backup.retry")
            case .tooLarge:
                Text("Your contact list is over 1 MB and can’t be backed up.")
                    .font(.bBodySmall.weight(.semibold)).foregroundStyle(Color.warnFg)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("backup.tooLarge")
            case .ok:
                EmptyView()
            }
            if let nodes = model.status?.nodes, !nodes.isEmpty {
                FormCard {
                    ForEach(nodes, id: \.self) { node in
                        Text(verbatim: node)
                            .font(BarkingFont.mono(.footnote, size: 13, weight: .medium))
                            .foregroundStyle(Color.fg)
                            .padding(.horizontal, FormRowMetrics.inset)
                            .frame(maxWidth: .infinity, minHeight: FormRowMetrics.minHeight(hasSubtitle: false),
                                   alignment: .leading)
                    }
                }
            }
        }
        who
        DangerZone {
            DangerButton("Turn off and erase from the network", identifier: "backup.erase",
                         enabled: !model.busy) {
                Task { await model.requestErase() }
            }
        }
    }

    // MARK: Restore pending, linked device

    private var restorePending: some View {
        Group {
            paragraph("You can turn it on once your backup is found")
            restoreBanner
            VStack(spacing: Space.s3) {
                PrimaryButton("Retry restore", isLoading: model.busy, identifier: "backup.retryRestore") {
                    Task { await model.retryRestore { await root.unlockOnDemand($0) } }
                }
                SecondaryButton("Go on without your backup", enabled: !model.busy) {
                    Task { await model.requestAbandon() }
                }
                .accessibilityIdentifier("backup.abandon")
            }
        }
    }

    /// What the last "Retry restore" came to, also once it ended the
    /// restore (found: the contacts are back).
    @ViewBuilder private var restoreBanner: some View {
        if model.rescuing {
            Banner(kind: .info, verbatim: RestoreResultView.message(for: .searching, rescuing: true))
        } else if let outcome = model.restoreOutcome {
            Banner(kind: .info, verbatim: RestoreResultView.message(for: outcome))
        }
    }

    private var who: some View { WhoSeesWhatLink(core: core, point: .relays, identifier: "backup.who") }

    private var linked: some View {
        VStack(alignment: .leading, spacing: Space.s2) {
            paragraph("Backup is managed from the device that holds your phrase")
            if let erase = model.pendingErase {
                erasing(erase)
            } else if let status = model.status {
                if let line = BackupModel.statusLine(status, now: .now) ?? BackupModel.subtitle(status, now: .now) {
                    Text(verbatim: line).font(BarkingFont.sans(.footnote, size: 13)).foregroundStyle(Color.fgMuted)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            who
        }
    }

    private func paragraph(_ text: LocalizedStringKey) -> some View {
        Text(text).font(.bBody).foregroundStyle(Color.fg)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func note(_ text: LocalizedStringKey) -> some View {
        Text(text).font(BarkingFont.sans(.footnote, size: 13)).foregroundStyle(Color.fgMuted)
            .fixedSize(horizontal: false, vertical: true)
    }
}
