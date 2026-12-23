import BarkingKit
import SwiftUI

/// Where the contacts stack goes: a contact's page, the Invitations
/// screen, or a request's page.
enum ContactsRoute: Hashable {
    case contact(String)
    case invitations
    case request(String)
}

/// The Contacts tab: every contact, its page, and adding or deleting one.
/// A contact's page offers "Send a message", which opens its conversation
/// under Chats. The Invitations entry leads to every request, hidden or
/// not (invitations/rescue §11.2); accepting one opens its conversation.
struct ContactsView: View {
    let core: CoreService
    @Environment(AppRouter.self) private var router
    @State private var model: ContactsModel
    @State private var adding = false
    /// The contact the add sheet just added: its conversation opens once
    /// the sheet closes.
    @State private var addedContact: String?
    @State private var confirmDelete: ContactRow?
    @State private var path: [ContactsRoute] = []
    /// One clock for every invitation line ("2 h ago", "Accepted" for 7
    /// days), moved each minute while the list is shown.
    @State private var now = Date()

    init(core: CoreService) {
        self.core = core
        _model = State(initialValue: ContactsModel(core: core))
    }

    var body: some View {
        @Bindable var model = model
        NavigationStack(path: $path) {
            List {
                if model.showsInvitations {
                    InvitationsEntry(count: model.invitationCount, unseen: model.invitationUnseen,
                                     route: ContactsRoute.invitations, identifier: "contacts.invitations")
                        .listRowSeparator(.hidden).listRowBackground(Color.surface)
                }
                if model.showsEmptyState {
                    Moment(.sleepingSky, title: "No contacts yet",
                           message: "Add someone from their code, or show them yours.",
                           crowded: model.showsInvitations) {
                        PrimaryButton("Add a contact") { adding = true }
                    }
                    .padding(.vertical, 40)
                        .listRowSeparator(.hidden).listRowBackground(Color.surface)
                }
                ForEach(model.visibleRows) { row in
                    NavigationLink(value: ContactsRoute.contact(row.fingerprint)) { ContactRowView(row: row, now: now) }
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
                        .accessibilityIdentifier("contacts.row.\(row.fingerprint.prefix(8))")
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .background(Color.surface)
            .safeAreaInset(edge: .top, spacing: 0) {
                ListHeader(title: "Contacts", icon: "person-add", actionLabel: "Add a contact",
                           query: $model.query) { adding = true }
            }
            .navigationTitle(Text("Contacts"))
            .toolbarVisibility(.hidden, for: .navigationBar)
            .navigationDestination(for: ContactsRoute.self) { route in
                switch route {
                case .contact(let fingerprint):
                    SafetyCodeView(core: core, contact: fingerprint,
                                   verified: model.rows.first { $0.fingerprint == fingerprint }?.verified) {
                        router.openConversation(with: fingerprint)
                    }
                case .invitations:
                    InvitationsView(core: core) { ContactsRoute.request($0) }
                case .request(let fp):
                    RequestView(core: core, fingerprint: fp,
                                request: model.requests.first { $0.fingerprint == fp }) { openAccepted($0) }
                }
            }
            .sheet(isPresented: $adding, onDismiss: openAdded) {
                AddContactView(core: core, link: nil, onAdded: { addedContact = $0 }) { adding = false }
            }
            // An alert, not a confirmation dialog: on iOS 26 the dialog of a
            // swipe action floats as a popover at the foot of the list.
            .alert(Text("Delete \(confirmDelete?.name ?? "")?"),
                   isPresented: Binding(get: { confirmDelete != nil }, set: { if !$0 { confirmDelete = nil } }),
                   presenting: confirmDelete) { row in
                Button("Delete", role: .destructive) { Task { await model.delete(row.fingerprint) } }
                Button("Cancel", role: .cancel) {}
            } message: { row in
                Text("\(row.name) leaves your contacts on all your devices. They are not told.")
            }
        }
        .task {
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(60))
                now = Date()
            }
        }
        .task {
            await model.reload()
            for await change in await core.changes where model.reloads(on: change) {
                await model.reload()
                // A contact deleted from its page: the page is gone with it.
                if case .contact(let open) = path.last, !model.rows.contains(where: { $0.fingerprint == open }) {
                    path = []
                }
            }
        }
    }

    /// An accepted request: its page leaves this stack (a resolved page
    /// never reloads), and the new contact's conversation opens under Chats.
    private func openAccepted(_ contact: String) {
        if case .request = path.last { path.removeLast() }
        router.openConversation(with: contact)
    }

    /// After the add sheet: the new contact's conversation, under Chats.
    private func openAdded() {
        guard let contact = addedContact else { return }
        addedContact = nil
        router.openConversation(with: contact)
    }
}

/// One contact: its avatar, its name, whether its code was compared, and
/// the invitation I sent (also in "New message": a contact who has not
/// accepted is worth knowing before writing). `now` comes from the list's
/// one clock, so "2 h ago" keeps up and "Accepted" goes after 7 days.
struct ContactRowView: View {
    let row: ContactRow
    var now = Date()
    @Environment(\.locale) private var locale

    var body: some View {
        HStack(spacing: 12) {
            Avatar(name: row.name, fingerprint: row.fingerprint, size: 44)
            VStack(alignment: .leading, spacing: 2) {
                Text(row.name).font(BarkingFont.sans(.headline, size: 16, weight: .semibold))
                    .foregroundStyle(Color.fg).lineLimit(1)
                TrustLine(trust: Trust(verified: row.verified))
                if let line = row.inviteText(now: now, bundle: .strings(for: locale), locale: locale) {
                    Text(verbatim: line).font(.bMeta).foregroundStyle(Color.fgSoft)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: 0)
        }
        .frame(minHeight: 64)
        .accessibilityElement(children: .combine)
    }
}

/// "New message" from Chats: pick the contact to write to, or add one.
struct NewMessageSheet: View {
    let core: CoreService
    let onPick: (String) -> Void
    let onAdd: () -> Void
    @State private var model: ContactsModel
    @Environment(\.dismiss) private var dismiss

    init(core: CoreService, onPick: @escaping (String) -> Void, onAdd: @escaping () -> Void) {
        self.core = core
        self.onPick = onPick
        self.onAdd = onAdd
        _model = State(initialValue: ContactsModel(core: core))
    }

    var body: some View {
        @Bindable var model = model
        NavigationStack {
            List {
                Button { onAdd(); dismiss() } label: {
                    HStack(spacing: 12) {
                        PixelIcon("person-add")
                            .foregroundStyle(Color.accent)
                            .frame(width: 44, height: 44)
                            .background(Color.wash, in: .circle)
                        Text("Add a contact").font(BarkingFont.sans(.headline, size: 16, weight: .semibold))
                            .foregroundStyle(Color.accent)
                    }
                    .frame(minHeight: 64)
                }
                .listRowBackground(Color.surface)
                .listRowSeparator(.hidden)
                ForEach(model.visibleRows) { row in
                    Button { onPick(row.fingerprint); dismiss() } label: { ContactRowView(row: row) }
                        .listRowBackground(Color.surface)
                        .listRowSeparator(.hidden)
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .background(Color.surface)
            .searchable(text: $model.query, placement: .navigationBarDrawer(displayMode: .always))
            .navigationTitle(Text("New message"))
            .toolbarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Close") { dismiss() } }
            }
        }
        .presentationBackground(Color.surface)
        .task { await model.reload() }
    }
}
