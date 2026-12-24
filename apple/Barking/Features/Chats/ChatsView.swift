import BarkingKit
import SwiftUI

/// Where the chats stack goes: a conversation, a contact request, or the
/// Invitations screen.
enum ChatsRoute: Hashable {
    case conversation(String)
    case request(String)
    case invitations
}

/// Screen 3 of the mockup.
struct ChatsView: View {
    let core: CoreService
    /// How long the picture of the empty list waits for what may put a card
    /// above it: some of it may never answer. Longer than one slice of the
    /// stamp's search, which only then says that the identity is not ready.
    private let patience: Duration
    @State private var waited = false
    @Environment(AppRouter.self) private var router
    /// The app's one album sender, handed to each conversation (nil in previews).
    @Environment(AttachmentSender.self) private var sender: AttachmentSender?
    /// The app's voice drafts, handed to each conversation (nil in previews).
    @Environment(VoiceDraftStore.self) private var voiceDrafts: VoiceDraftStore?
    @State private var model: ChatsModel
    /// My own identity excluded: the banner heads the list, and its screen
    /// opens once by itself.
    @State private var exclusion: ExclusionWatch
    @State private var showingExclusion = false
    /// "Preparing your identity…" while my card's stamp is searched: the
    /// first screen after the onboarding.
    @State private var stamp: StampWatch
    /// The notifications' subscriptions, beside the stamp in "Getting
    /// Barking ready".
    @State private var wake: WakeWatch
    /// This device removed from the account: its banner heads the list.
    @Environment(RemovalWatch.self) private var removal
    /// This device leaving by its own choice: said here too.
    @Environment(DevicesModel.self) private var devices
    @State private var adding = false
    /// The "New message" picker is open.
    @State private var composing = false
    /// The picker asked to add a contact: the add sheet opens once it closes.
    @State private var addAfterCompose = false
    @State private var pendingLink: String?
    /// The contact the add sheet just added: its conversation opens once the
    /// sheet closes, however it closes.
    @State private var addedContact: String?
    @State private var confirmDelete: ChatRow?
    /// The screens pushed, so a tapped notification can open a conversation
    /// or a request.
    @State private var path: [ChatsRoute] = []
    /// The message the pushed conversation scrolls to (a failure notice),
    /// and its contact. Not read from `path`: the destination must not
    /// depend on the path, which a push from the conversation
    /// changes; that dependency looped SwiftUI's layout at 100 % CPU.
    @State private var focus: (contact: String, id: Int64)?

    init(core: CoreService, patience: Duration = .milliseconds(Int(Budget.stampSliceMs) + 2_000)) {
        self.core = core
        self.patience = patience
        _model = State(initialValue: ChatsModel(core: core))
        _exclusion = State(initialValue: ExclusionWatch(core: core))
        _stamp = State(initialValue: StampWatch(core: core))
        _wake = State(initialValue: WakeWatch(core: core))
    }

    var body: some View {
        NavigationStack(path: $path) {
            List {
                if showsRemoval {
                    RemovedBanner().listRowSeparator(.hidden).listRowBackground(Color.surface)
                }
                if devices.isDeparting {
                    DepartureRow().listRowSeparator(.hidden).listRowBackground(Color.surface)
                }
                if exclusion.excluded {
                    ExcludedBanner { showingExclusion = true }
                        .listRowSeparator(.hidden).listRowBackground(Color.surface)
                }
                if showsSetup {
                    SetupCard(identity: stamp.preparing ? stamp.fraction : nil, notifications: wake.state)
                        .listRowSeparator(.hidden).listRowBackground(Color.surface)
                }
                if PhraseBanner.current != .hidden {
                    PhraseBanner().listRowSeparator(.hidden).listRowBackground(Color.surface)
                }
                if model.offline {
                    Banner(kind: .info, title: "No relay reachable.",
                           message: "Messages wait here until one answers. They expire after about 7 days.")
                        .listRowSeparator(.hidden).listRowBackground(Color.surface)
                } else if model.syncFailedHere {
                    Banner(kind: .info, title: "Could not sync just now.",
                           message: "Something on this iPhone stopped the sync. Barking tries again on its own while the app is open.")
                        .listRowSeparator(.hidden).listRowBackground(Color.surface)
                }
                if model.hiddenCount > 0 {
                    InvitationsEntry(count: model.hiddenCount, unseen: model.hiddenUnseen,
                                     route: ChatsRoute.invitations, identifier: "chats.invitations")
                        .listRowSeparator(.hidden).listRowBackground(Color.surface)
                }
                if model.showsEmptyState {
                    Group {
                        if model.hasContacts {
                            Moment(.sleepingSky, title: "No chats yet",
                                   message: "Pick a contact to write to. Your contacts stay under Contacts.",
                                   crowded: cards.any, waiting: !settled) {
                                PrimaryButton("New message") { composing = true }
                            }
                        } else {
                            Moment(.sleepingSky, title: "No chats yet",
                                   message: "Add someone from their code, or show them yours.",
                                   crowded: cards.any, waiting: !settled) {
                                PrimaryButton("Add a contact") { adding = true }
                            }
                        }
                    }
                    .padding(.vertical, 40)
                    .listRowSeparator(.hidden).listRowBackground(Color.surface)
                }
                ForEach(model.items) { item in
                    switch item {
                    case .chat(let row):
                        NavigationLink(value: ChatsRoute.conversation(row.contact)) { ChatRowView(row: row) }
                            .listRowBackground(Color.surface)
                            .listRowSeparator(.hidden)
                            .swipeActions {
                                // No `role: .destructive`: in swipe actions it animates the row away
                                // at once, before the confirmation; the row then came back behind it.
                                Button { confirmDelete = row } label: {
                                    Label("Delete", pixel: "trash")
                                }
                                .tint(Color.danger)
                            }
                    case .request(let request):
                        NavigationLink(value: ChatsRoute.request(request.fingerprint)) { RequestRowView(request: request) }
                            .accessibilityIdentifier("chats.request.\(request.fingerprint.prefix(8))")
                            .listRowBackground(Color.surface)
                            .listRowSeparator(.hidden)
                            .swipeActions {
                                // Hiding only: refusing and blocking are confirmed on the request page.
                                Button { Task { await model.hide(request.fingerprint) } } label: {
                                    Label("Hide", pixel: "eye-off")
                                }
                                .tint(Color.fgMuted)
                                .accessibilityIdentifier("chats.request.hide")
                            }
                    }
                }
            }
            .listStyle(.plain)
            .task { await exclusion.watch() }
            .task {
                // Cut short when the screen goes: it starts again with it.
                guard (try? await Task.sleep(for: patience)) != nil else { return }
                waited = true
            }
            // The first time this exclusion is seen, its screen says what it means.
            .onChange(of: exclusion.unseen) { _, unseen in
                guard unseen, !adding, !composing else { return }
                exclusion.markSeen()
                showingExclusion = true
            }
            .sheet(isPresented: $showingExclusion) { ExcludedIdentityView(core: core, since: exclusion.since) }
            .task { await stamp.watch() }
            .task { await wake.watch() }
            .scrollContentBackground(.hidden)
            .background(Color.surface)
            .refreshable {
                _ = await core.sync(reason: .pull)
                await model.reload()
            }
            .safeAreaInset(edge: .top, spacing: 0) { header }
            .sheet(isPresented: $composing, onDismiss: afterCompose) {
                NewMessageSheet(core: core, onPick: { addedContact = $0 }, onAdd: { addAfterCompose = true })
            }
            .navigationTitle(Text("Chats"))
            .toolbarVisibility(.hidden, for: .navigationBar)
            .navigationDestination(for: ChatsRoute.self) { route in
                switch route {
                case .conversation(let contact):
                    ConversationView(core: core, contact: contact, focus: focus?.contact == contact ? focus?.id : nil,
                                     sender: sender, voiceDrafts: voiceDrafts)
                case .request(let fp):
                    RequestView(core: core, fingerprint: fp,
                                request: model.requests.first { $0.fingerprint == fp }) { openAccepted($0) }
                case .invitations:
                    InvitationsView(core: core) { ChatsRoute.request($0) }
                }
            }
            .sheet(isPresented: $adding, onDismiss: openAdded) {
                AddContactView(core: core, link: pendingLink, onAdded: { addedContact = $0 }) { adding = false }
            }
            // An alert, not a confirmation dialog: on iOS 26 the dialog of a
            // swipe action floats as a popover at the foot of the list.
            .alert(Text("Delete this conversation?"),
                   isPresented: Binding(get: { confirmDelete != nil }, set: { if !$0 { confirmDelete = nil } }),
                   presenting: confirmDelete) { row in
                Button("Delete", role: .destructive) { Task { await model.deleteConversation(row.contact) } }
                Button("Cancel", role: .cancel) {}
            } message: { row in
                Text("The messages are erased on all your devices. \(row.name) stays in your contacts.")
            }
        }
        .task {
            await model.reload()
            for await change in await core.changes {
                if ChatsModel.reloads(on: change) { await model.reload() }
                if change == .contacts { await closeBlocked() }
            }
        }
        .onChange(of: router.pendingOpen, initial: true) { _, target in
            guard target != nil, let target = router.takePendingOpen() else { return }
            Task {
                // A contact removed since the notice: nothing to open.
                guard await model.canOpen(target.contact) else { return }
                focus = target.messageId.map { (target.contact, $0) }
                path = [.conversation(target.contact)]
            }
        }
        .onChange(of: router.pendingRequest, initial: true) { _, fp in
            guard fp != nil, let fp = router.takePendingRequest() else { return }
            Task {
                // Accepted, refused or gone since the notice: nothing to open.
                guard await model.canOpenRequest(fp) else { return }
                focus = nil
                path = [.request(fp)]
            }
        }
        .onChange(of: path.isEmpty) { _, empty in if empty { focus = nil } }
        .onChange(of: router.pendingAddContact, initial: true) { _, asked in
            if asked, router.takePendingAddContact() { pendingLink = nil; adding = true }
        }
        .onChange(of: router.pendingCardLink, initial: true) { _, link in
            if link != nil { pendingLink = router.takePendingCardLink(); adding = true }
        }
    }
}

/// The cards above the chats. Any of them needs the room of the empty state's
/// picture.
struct ChatsCards {
    var removed = false
    var excluded = false
    var setup = false
    var phrase = false
    var offline = false
    var invitations = false

    var any: Bool {
        if removed || excluded || setup { return true }
        return phrase || offline || invitations
    }
}

extension ChatsView {
    private var showsRemoval: Bool { removal.removed && !devices.erasesItself }

    private var showsSetup: Bool { stamp.preparing || wake.pending }

    private var cards: ChatsCards {
        ChatsCards(removed: showsRemoval || devices.isDeparting, excluded: exclusion.excluded, setup: showsSetup,
                   phrase: PhraseBanner.current != .hidden, offline: model.offline || model.syncFailedHere,
                   invitations: model.hiddenCount > 0)
    }

    /// Whether every card that could come has been heard of, or waited for.
    private var settled: Bool {
        if waited { return true }
        guard removal.answered, exclusion.answered else { return false }
        return stamp.answered && wake.answered && model.synced
    }

    /// A blocked contact leaves the chats: its open conversation closes.
    private func closeBlocked() async {
        guard case .conversation(let open) = path.last,
              let blocked = try? await core.blockedContacts(),
              blocked.contains(where: { $0.fingerprint == open }) else { return }
        path = []
    }

    /// An accepted request: its page gives way to the new contact's
    /// conversation, in one write, so Back leads where the page came from.
    private func openAccepted(_ contact: String) {
        focus = nil
        guard case .request = path.last else { path.append(.conversation(contact)); return }
        path[path.count - 1] = .conversation(contact)
    }

    /// After the add sheet: the new contact's conversation, unless it was
    /// deleted from its safety code meanwhile.
    private func openAdded() {
        pendingLink = nil
        router.addSheetClosed()
        guard let contact = addedContact else { return }
        addedContact = nil
        Task {
            guard await model.canOpen(contact) else { return }
            focus = nil
            path = [.conversation(contact)]
        }
    }

    /// The mockup's header: title, compose button, search field.
    private var header: some View {
        @Bindable var model = model
        return ListHeader(title: "Chats", icon: "pencil", actionLabel: "New message",
                          query: $model.query) { composing = true }
    }

    /// After the "New message" picker: the picked conversation, or the add
    /// sheet.
    private func afterCompose() {
        if addAfterCompose {
            addAfterCompose = false
            adding = true
        } else {
            openAdded()
        }
    }
}

/// One chat (U-22): a 44 pt avatar, the name and the time, then the last
/// message or the contact's trust, centred in a 64 pt row.
struct ChatRowView: View {
    let row: ChatRow
    @Environment(\.locale) private var locale

    var body: some View {
        HStack(spacing: 12) {
            Avatar(name: row.name, fingerprint: row.contact, size: 44)
            VStack(alignment: .leading, spacing: 2) {
                HStack(alignment: .firstTextBaseline) {
                    Text(row.name).font(BarkingFont.sans(.headline, size: 16, weight: .semibold))
                        .foregroundStyle(Color.fg).lineLimit(1)
                    // Verified stays visible when the second line is a message.
                    if row.verified, row.line != .trust(.verified) {
                        Text(verbatim: "✓").font(.bSymbol(13, relativeTo: .footnote, weight: .bold))
                            .foregroundStyle(Color.ok)
                            .accessibilityLabel(Text("verified"))
                    }
                    Spacer(minLength: 8)
                    if let at = row.lastAt {
                        Text(at, format: .dateTime.hour().minute())
                            .font(.bMeta).foregroundStyle(Color.fgSoft)
                    }
                }
                HStack(spacing: 8) {
                    switch row.line {
                    case .preview(let text):
                        if let s = row.lastStatus { DeliveryGlyph(s) }
                        Text(text).font(.bBodySmall).foregroundStyle(Color.fgMuted).lineLimit(1)
                    case .media(let kind):
                        if let s = row.lastStatus { DeliveryGlyph(s) }
                        Text(verbatim: MediaKind.previewName(kind, bundle: .strings(for: locale), locale: locale))
                            .font(.bBodySmall).foregroundStyle(Color.fgMuted).lineLimit(1)
                    case .attachments(let preview, let caption):
                        if let s = row.lastStatus { DeliveryGlyph(s) }
                        Text(verbatim: ChatRow.attachmentText(preview, caption: caption, locale: locale))
                            .font(.bBodySmall).foregroundStyle(Color.fgMuted).lineLimit(1)
                    case .disappearing:
                        if let s = row.lastStatus { DeliveryGlyph(s) }
                        PixelIcon("hourglass", size: .small).foregroundStyle(Color.fgMuted)
                        Text("Disappearing message").font(.bBodySmall).foregroundStyle(Color.fgMuted).lineLimit(1)
                    case .trust(let trust):
                        TrustLine(trust: trust)
                    }
                    Spacer(minLength: 0)
                    if row.unread > 0 {
                        Text(verbatim: "\(row.unread)").font(BarkingFont.mono(.caption, size: 12, weight: .semibold))
                            .foregroundStyle(.white).padding(.horizontal, 8).frame(minHeight: 22)
                            .background(Color.accentFill, in: .capsule)
                            .accessibilityLabel(Text("\(row.unread) unread"))
                    }
                }
            }
        }
        .frame(minHeight: 64)
    }
}

/// Recovery phrase reminder (spec §5.2): opens the 3-word check while the
/// phrase is still in memory. Once it is gone (the app quit, or the reminder
/// was closed) nothing can be checked any more, so nothing is shown.
struct PhraseBanner: View {
    enum Kind: Equatable { case hidden, confirmable }

    static func state(confirmed: Bool, inMemory: Bool) -> Kind {
        !confirmed && inMemory ? .confirmable : .hidden
    }

    /// Closing the reminder, once the warning is accepted, or checking the
    /// words: the phrase leaves memory for good, and the reminder the list.
    static func dismiss(memory: PhraseMemory = .shared) {
        memory.phrase = nil
    }

    static var current: Kind {
        state(confirmed: UserDefaults.standard.bool(forKey: OnboardingModel.confirmedKey),
              inMemory: PhraseMemory.shared.phrase != nil)
    }

    @State private var checking = false
    @State private var confirmingClose = false
    @State private var model = OnboardingModel()

    var body: some View {
        switch Self.current {
        case .hidden: EmptyView()
        case .confirmable:
            Banner(kind: .warning, title: "Recovery phrase not confirmed",
                   message: "Check three words while you still have your copy.",
                   action: .init(label: "Check now", hint: "Opens the 3-word check.") {
                       model.phrase = PhraseMemory.shared.phrase
                       model.startQuiz()
                       checking = true
                   },
                   close: .init(label: "Hide this reminder", identifier: "phraseBanner.close") {
                       confirmingClose = true
                   })
            .alert(Text("Hide this reminder?"), isPresented: $confirmingClose) {
                Button("Hide", role: .destructive) { Self.dismiss() }
                    .accessibilityIdentifier("phraseBanner.hide")
                Button("Cancel", role: .cancel) {}
            } message: {
                Text("Your phrase will be erased from this iPhone and can never be shown again. Without a written copy, losing this phone means losing your identity.")
            }
            .sheet(isPresented: $checking) {
                NavigationStack {
                    PhraseConfirmView(model: model) {
                        checking = false
                        // "Later" keeps the reminder.
                        if model.phraseConfirmed { Self.dismiss() }
                    }
                }
            }
        }
    }
}
