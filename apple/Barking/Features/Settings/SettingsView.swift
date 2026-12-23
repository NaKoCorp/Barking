import BarkingKit
import SwiftUI

/// Screen 8 of the mockup. The language is the phone's: the row opens
/// the iPhone's Settings › Barking, where iOS offers a per-app language.
struct SettingsView: View {
    let core: CoreService
    let openNetwork: () -> Void
    @Environment(\.openURL) private var openURL
    @Environment(\.locale) private var locale
    @State private var model: SettingsModel
    /// No mail app took the support e-mail: the address is shown instead.
    @State private var supportUnopened = false
    /// Shared with Settings › Media: the row's subtitle follows the switch.
    @State private var media: MediaSettingsModel
    /// Shared with Settings › Contacts backup: the row's subtitle follows it.
    @State private var backup: BackupModel
    /// My own identity excluded: the banner heads the screen and opens its screen.
    @State private var exclusion: ExclusionWatch
    @State private var showingExclusion = false
    /// This device removed from the account: its banner comes first.
    @Environment(RemovalWatch.self) private var removal

    init(core: CoreService, openNetwork: @escaping () -> Void = {}) {
        self.core = core
        self.openNetwork = openNetwork
        _model = State(initialValue: SettingsModel(core: core))
        _media = State(initialValue: MediaSettingsModel(core: core))
        _backup = State(initialValue: BackupModel(core: core))
        _exclusion = State(initialValue: ExclusionWatch(core: core))
    }

    var body: some View {
        NavigationStack {
            Group {
                if removal.removed { RemovedBanner() }
                if exclusion.excluded { ExcludedBanner { showingExclusion = true } }
                VStack(alignment: .leading, spacing: Space.s2) {
                    SectionLabel("Appearance")
                    AppearanceSegments()
                }
                FormCard {
                    NavigationLink { DevicesView(core: core) } label: {
                        FormRow("Linked devices", subtitle: "receive, write, send", icon: "device") { RowGlyph() }
                    }
                    NavigationLink { MyIdentityView(core: core, model: model) } label: {
                        FormRow(title: Text("My identity"),
                                subtitle: Text(verbatim: model.fingerprintShort).font(.bMeta)
                                    .accessibilityLabel(Text(verbatim: FingerprintFormat.spoken(model.fingerprint, form: .short))),
                                icon: "key") { RowGlyph() }
                    }
                    NavigationLink { NotificationsView(core: core) } label: {
                        FormRow("Notifications", subtitle: "Instant wake-ups and previews", icon: "bell") { RowGlyph() }
                    }
                    .accessibilityIdentifier("settings.notifications")
                    NavigationLink { MediaSettingsView(core: core, model: media) } label: {
                        FormRow(title: Text("Media (settings)"),
                                subtitle: mediaSubtitle,
                                icon: "smile") { RowGlyph() }
                    }
                    .accessibilityIdentifier("settings.media")
                    NavigationLink { BackupView(model: backup) } label: {
                        FormRow(title: Text("Contacts backup"),
                                subtitle: BackupModel.subtitle(backup.status, now: .now).map {
                                    Text(verbatim: $0)
                                        .foregroundStyle(BackupModel.subtitleWarns(backup.status) ? Color.warnFg : Color.fgMuted)
                                },
                                icon: "archive") { RowGlyph() }
                    }
                    .accessibilityIdentifier("settings.backup")
                    NavigationLink { SecuritySettingsView(core: core) } label: {
                        FormRow("Security", subtitle: "Lock, wipe, rescue key", icon: "padlock") { RowGlyph() }
                    }
                    NavigationLink { BlockedContactsView(core: core) } label: {
                        FormRow("Blocked contacts", subtitle: "Their messages no longer reach you", icon: "hand") { RowGlyph() }
                    }
                    .accessibilityIdentifier("settings.blocked")
                    RenewCardRow(core: core)
                    NavigationLink { TransparencyView(core: core) } label: {
                        FormRow("Transparency", subtitle: "What this phone did, and who could see it", icon: "eye") { RowGlyph() }
                    }
                    .accessibilityIdentifier("settings.transparency")
                    Button(action: openNetwork) {
                        FormRow("Network and relays", subtitle: "Internet", icon: "signal") { RowGlyph() }
                    }
                }
                FormCard {
                    Button {
                        if let url = URL(string: UIApplication.openSettingsURLString) { openURL(url) }
                    } label: {
                        FormRow(title: Text("Language"),
                                subtitle: Text("\(Self.languageName) · change it in the iPhone's Settings"),
                                icon: "internet") { RowGlyph(icon: "external") }
                    }
                    .accessibilityIdentifier("settings.language")
                    NavigationLink { LicensesView() } label: {
                        FormRow("Licenses", subtitle: "Data and font Barking ships with", icon: "words") { RowGlyph() }
                    }
                    .accessibilityIdentifier("settings.licenses")
                }
                // The pages open in the browser and the e-mail in the mail app,
                // as the GitHub row below: nothing is fetched from here, so
                // nakocorp.com only sees whoever taps.
                FormCard {
                    Button { openURL(LegalLinks.privacy(for: locale)) } label: {
                        FormRow("Privacy policy", subtitle: "What Barking and NakoCorp can and cannot see",
                                icon: "padlock") { RowGlyph(icon: "external") }
                    }
                    .accessibilityIdentifier("settings.privacy")
                    Button { openURL(LegalLinks.terms(for: locale)) } label: {
                        FormRow("Terms of use", subtitle: "What you accepted by using Barking",
                                icon: "words") { RowGlyph(icon: "external") }
                    }
                    .accessibilityIdentifier("settings.terms")
                    Button {
                        openURL(LegalLinks.support) { opened in if !opened { supportUnopened = true } }
                    } label: {
                        FormRow(title: Text("Contact support"), subtitle: Text(verbatim: LegalLinks.supportAddress),
                                icon: "mailbox") { RowGlyph(icon: "external") }
                    }
                    .accessibilityIdentifier("settings.support")
                }
                // The row leaves the app for github.com: nothing is fetched
                // from here, so GitHub only sees whoever taps (no star count).
                FormCard {
                    Button { openURL(Self.repository) } label: {
                        FormRow("Star Barking on GitHub", subtitle: "Its code is open: a star helps others find it",
                                icon: "star") { RowGlyph(icon: "external") }
                    }
                    .accessibilityIdentifier("settings.github")
                }
                #if BARKING_DEV
                FormCard {
                    NavigationLink { DevView() } label: {
                        FormRow(title: Text("Development"), subtitle: Text(verbatim: "BARKING_DEV"), icon: "terminal") { RowGlyph() }
                    }
                }
                #endif
                VStack(spacing: Space.s2) {
                    MadeInFranceChip()
                    Text(verbatim: "Barking \(Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "") · NakoCorp · AGPL-3.0")
                        .font(.bMeta).foregroundStyle(Color.fgMuted)
                }
                .frame(maxWidth: .infinity)
            }
            .barkingScreen(tabRoot: true)
            .navigationTitle(Text("Settings"))
            .supportAddressAlert(isPresented: $supportUnopened)
        }
        .task {
            await model.load()
            await media.load()
            await backup.load()
        }
        .task { await exclusion.watch() }
        .sheet(isPresented: $showingExclusion) { ExcludedIdentityView(core: core, since: exclusion.since) }
    }

    /// "On · Klipy sees your IP address", the provider named by the core
    /// (read as on only once it is known).
    private var mediaSubtitle: Text {
        if media.enabled, let provider = media.provider {
            Text("On · \(provider.name) sees your IP address")
        } else {
            Text("Off (media)")
        }
    }

    /// The public repository: the code, and the Star button (a star needs a
    /// GitHub account, which Barking never holds).
    static let repository = URL(string: "https://github.com/NaKoCorp/Barking")!

    /// The language the app shows, in that language ("Français", "English").
    static var languageName: String {
        let code = Bundle.main.preferredLocalizations.first ?? "en"
        return Locale(identifier: code).localizedString(forLanguageCode: code)?.localizedCapitalized ?? code
    }
}

/// Fingerprint, my code and link, display name.
struct MyIdentityView: View {
    let core: CoreService
    let model: SettingsModel
    @State private var name = ""
    @State private var editing = false
    @State private var saved = false
    @State private var failed = false

    var body: some View {
        Group {
            VStack(alignment: .leading, spacing: Space.s2) {
                if editing {
                    BarkingTextField("Your name", text: $name,
                                     footer: "Your name travels in your contact card. No phone number, no email.",
                                     error: failed ? "Not saved. Try again." : nil,
                                     identifier: "identity.name", onSubmit: save)
                        .textContentType(.name)
                        .submitLabel(.done)
                    HStack(spacing: Space.s3) {
                        SecondaryButton("Cancel") { editing = false }
                        PrimaryButton("Save", enabled: SettingsModel.validName(name) != nil, action: save)
                    }
                } else {
                    SectionLabel("Your name")
                    FormCard {
                        FormRow(title: Text(verbatim: model.displayName)) {
                            TextLink("Edit") {
                                name = model.displayName
                                saved = false
                                failed = false
                                editing = true
                            }
                            .accessibilityIdentifier("identity.edit")
                        }
                    }
                    if saved {
                        HStack(spacing: Space.s1) {
                            Text(verbatim: "✓").font(.bSymbol(12, relativeTo: .caption, weight: .bold))
                                .accessibilityHidden(true)
                            Text("Saved").font(.bMeta)
                        }
                        .foregroundStyle(Color.ok)
                    }
                }
            }
            VStack(alignment: .leading, spacing: Space.s2) {
                SectionLabel("Fingerprint")
                Card { FingerprintText(model.fingerprint, form: .full) }
            }
            VStack(alignment: .leading, spacing: Space.s2) {
                SectionLabel("My code")
                MyCodeView(core: core, shareInToolbar: true)
            }
        }
        .barkingScreen()
        .navigationTitle(Text("My identity"))
    }

    /// "Saved" only once the core holds the new name.
    private func save() {
        guard let wanted = SettingsModel.validName(name) else { return }
        Task {
            await model.rename(wanted)
            saved = model.displayName == wanted
            failed = !saved
            if saved {
                editing = false
                AccessibilityNotification.Announcement(String(localized: "Saved")).post()
            }
        }
    }
}

/// Screen 9 of the mockup, without per-device switches: linking, the admin
/// transfer, removing a device, and disconnecting this one (spec §8.2).
struct DevicesView: View {
    let core: CoreService
    @Environment(AppRouter.self) private var router
    @Environment(RemovalWatch.self) private var removal
    @State private var model: DevicesModel
    @State private var linking = false
    @State private var transferTarget: MyDeviceInfo?
    @State private var removeTarget: MyDeviceInfo?
    @State private var confirmingLeave = false
    @State private var confirmingErase = false
    @State private var choosingSuccessor = false
    @State private var successor: MyDeviceInfo?

    init(core: CoreService) {
        self.core = core
        _model = State(initialValue: DevicesModel(core: core))
    }

    var body: some View {
        Group {
            // While it erases itself, its own row below says how that goes.
            if removal.removed, !model.erasesItself { RemovedBanner() }
            VStack(alignment: .leading, spacing: Space.s3) {
                Text("One identity on several devices.").font(.bBody).foregroundStyle(Color.fgMuted)
                FormCard {
                    ForEach(model.devices, id: \.id) { d in deviceRow(d) }
                }
                Text("\(model.count) of 8 devices").font(.bMeta).foregroundStyle(Color.fgSoft)
            }
            if model.transferFailed {
                Banner(kind: .danger, title: "The transfer could not start. Sync, then try again.")
            }
            if model.removeFailed {
                Banner(kind: .danger, title: "The removal could not start. Sync, then try again.")
            }
            departureRow
            if model.canLink {
                PrimaryButton("Link a new device") { Task { if await model.confirmLink() { linking = true } } }
            } else if model.pendingTarget != nil, model.departure == .idle {
                Text("The admin key is on its way to your other device.").font(.bBody).foregroundStyle(Color.fgMuted)
            } else if !model.removed, model.departure == .idle {
                Text("Only your admin device can link new ones").font(.bBody).foregroundStyle(Color.fgMuted)
            }
            if let me = model.devices.first(where: \.thisDevice), model.canDisconnect(me) {
                // Its own zone, 32 pt below the rest (U-2); it always asks first.
                DangerZone {
                    DangerButton("Disconnect this device", identifier: "devices.disconnect") { startDisconnect() }
                }
            }
        }
        .barkingScreen()
        .navigationTitle(Text("Linked devices"))
        .confirmationDialog("Make admin", isPresented: present($transferTarget),
                            titleVisibility: .visible, presenting: transferTarget) { d in
            Button("Make admin") { Task { await model.transfer(to: d) } }
        } message: { _ in
            Text("This device will lose the admin key once the transfer is received.")
        }
        .confirmationDialog(Text(verbatim: ""), isPresented: present($removeTarget),
                            titleVisibility: .hidden, presenting: removeTarget) { d in
            Button("Remove \(d.name)", role: .destructive) { Task { await model.remove(d) } }
        } message: { d in
            Text("\(d.name) will no longer receive or send your messages.")
        }
        .confirmationDialog(Text(verbatim: Self.disconnectTitle(myName)), isPresented: $confirmingLeave,
                            titleVisibility: .visible) {
            Button("Disconnect this device", role: .destructive) {
                // Erased at the end: the voice stops before its files go.
                router.player?.stop()
                Task { await model.disconnect() }
            }
        } message: {
            Text("Your other devices will remove this one, then everything on this iPhone will be erased.")
        }
        .confirmationDialog("Erase", isPresented: $confirmingErase, titleVisibility: .visible) {
            Button("Erase", role: .destructive) {
                router.player?.stop()
                Task { await model.disconnect() }
            }
        } message: {
            Text("Everything on this iPhone will be erased. Your contacts will not be told. To get your identity back, you will need the 24-word phrase.")
        }
        .confirmationDialog(Text(verbatim: ""), isPresented: present($successor),
                            titleVisibility: .hidden, presenting: successor) { d in
            Button("Hand over to \(d.name) and disconnect", role: .destructive) {
                router.player?.stop()
                Task { await model.handOver(to: d) }
            }
        } message: { d in
            Text("\(d.name) receives the admin key, then removes this device. Everything on this iPhone will then be erased.")
        }
        .sheet(isPresented: $choosingSuccessor) { successorSheet }
        .sheet(isPresented: $linking, onDismiss: { Task { await model.load() } }) {
            LinkNewDeviceView(core: core, confirmed: true) { linking = false }
        }
        .task { await model.load() }
        .task(id: model.departure) {
            // Waits for the ack of the root key, every few seconds.
            while case .handingOver = model.departure, !Task.isCancelled {
                try? await Task.sleep(for: .seconds(5))
                guard !Task.isCancelled else { return }
                await model.pollHandover()
            }
        }
        .onChange(of: model.departure) { _, now in
            if now == .wiped { router.restartOnboarding() }
        }
    }

    /// Name, tags ("this device", "admin", "Transfer pending"), the date it
    /// was added, and what can be done with it.
    private func deviceRow(_ d: MyDeviceInfo) -> some View {
        HStack(alignment: .center, spacing: Space.s3) {
            VStack(alignment: .leading, spacing: Space.s1) {
                Text(verbatim: d.name).font(BarkingFont.mono(.subheadline, size: 14, weight: .semibold))
                    .foregroundStyle(Color.fg)
                if d.thisDevice || d.admin || model.pendingTarget == d.id {
                    FlowLayout {
                        if d.thisDevice { Tag("this device", style: .accent) }
                        if d.admin { Tag(verbatim: "admin") }
                        if model.pendingTarget == d.id { Tag("Transfer pending") }
                    }
                }
                Text("added \(Date(timeIntervalSince1970: TimeInterval(d.issuedAt)).formatted(date: .abbreviated, time: .omitted))")
                    .font(.bMeta).foregroundStyle(Color.fgSoft)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .combine)
            if model.canTransfer(to: d) {
                TextLink("Make admin") { transferTarget = d }
            }
            if model.canRemove(d) {
                Button(role: .destructive) { removeTarget = d } label: {
                    Text("Remove").font(BarkingFont.mono(.footnote, size: 13, weight: .medium))
                        .foregroundStyle(Color.danger)
                        .frame(minWidth: 44, minHeight: 44)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("devices.remove.\(d.id)")
            }
        }
        .padding(.horizontal, FormRowMetrics.inset)
        .padding(.vertical, Space.s2)
        .frame(minHeight: FormRowMetrics.minHeight(hasSubtitle: true))
    }

    @ViewBuilder private var departureRow: some View {
        switch model.departure {
        case .idle, .wiped:
            EmptyView()
        case .handingOver(let name):
            HStack(spacing: 10) {
                ProgressView()
                Text("Handing over to \(name)…").foregroundStyle(Color.fgMuted)
            }
            .accessibilityElement(children: .combine)
        case .handoverFailed(let name):
            VStack(alignment: .leading, spacing: 8) {
                Banner(kind: .danger, title: "The handover to \(name) did not finish. Nothing was erased: this device is still your admin.")
                Button("OK") { model.dismissDeparture() }.frame(minHeight: 44)
            }
        case .sending:
            HStack(spacing: 10) {
                ProgressView()
                Text("Sending the request to your other devices…").foregroundStyle(Color.fgMuted)
            }
            .accessibilityElement(children: .combine)
        case .notSent:
            VStack(alignment: .leading, spacing: 8) {
                Banner(kind: .danger, title: "The request has not left this iPhone yet. Nothing was erased: try again.")
                Button("Try again") { Task { await model.finishLeaving() } }.frame(minHeight: 44)
            }
        case .wipeFailed:
            VStack(alignment: .leading, spacing: 8) {
                Banner(kind: .danger, title: "Barking could not erase everything. Try again.")
                Button("Try again") { Task { await model.retryWipe() } }.frame(minHeight: 44)
            }
        case .failed:
            VStack(alignment: .leading, spacing: 8) {
                Banner(kind: .danger, title: "Something went wrong. Your data is safe.")
                Button("OK") { model.dismissDeparture() }.frame(minHeight: 44)
            }
        }
    }

    private var successorSheet: some View {
        NavigationStack {
            List {
                Text("It receives the admin key, then removes this device.").foregroundStyle(Color.fgMuted)
                if case .handOver(let candidates) = model.disconnectPlan {
                    ForEach(candidates, id: \.id) { d in
                        Button {
                            choosingSuccessor = false
                            successor = d
                        } label: {
                            Text(verbatim: d.name).font(BarkingFont.mono(.subheadline, size: 14, weight: .semibold))
                                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                        }
                    }
                }
            }
            .navigationTitle(Text("Choose the next admin"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { choosingSuccessor = false } }
            }
        }
        .presentationDetents([.medium])
    }

    /// The confirmation names the device (spec §8.2).
    static func disconnectTitle(_ name: String) -> String { String(localized: "Disconnect \(name)?") }

    private var myName: String {
        model.devices.first(where: \.thisDevice)?.name ?? String(localized: "This device")
    }

    private func startDisconnect() {
        switch model.disconnectPlan {
        case .leave: confirmingLeave = true
        case .erase: confirmingErase = true
        case .handOver: choosingSuccessor = true
        }
    }

    private func present<T>(_ item: Binding<T?>) -> Binding<Bool> {
        Binding(get: { item.wrappedValue != nil }, set: { if !$0 { item.wrappedValue = nil } })
    }
}
