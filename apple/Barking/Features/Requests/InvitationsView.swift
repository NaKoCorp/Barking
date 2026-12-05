import BarkingKit
import Observation
import SwiftUI

/// Every contact request, the hidden ones apart (design decision 3).
@MainActor @Observable
final class InvitationsModel {
    private let core: CoreService
    private(set) var requests: [ContactRequestInfo] = []
    private(set) var loaded = false
    /// What a full list did since the screen was last opened (spec B8),
    /// taken from the core at each `open()` and added up for as long as this
    /// screen lives: coming back from a request page keeps the line.
    private(set) var overflow = RequestOverflow(evicted: 0, ignored: 0)

    init(core: CoreService) { self.core = core }

    /// Requests in the chat list, newest first.
    var visible: [ContactRequestInfo] { requests.filter { !$0.hidden }.sorted { $0.lastSeen > $1.lastSeen } }
    /// Hidden requests, newest first.
    var hidden: [ContactRequestInfo] { requests.filter(\.hidden).sorted { $0.lastSeen > $1.lastSeen } }

    /// The line at the bottom of the list, if the list was full.
    var overflowLines: [String] { OverflowLine.texts(overflow) }

    /// The screen opened or came back into view: what a full list did is
    /// taken (read and reset in one step, so the line goes at the next
    /// opening of the screen) and added to what this screen shows; no
    /// request is new any more (the chats' entry loses its dot), then the
    /// list.
    func open() async {
        if let taken = try? await core.takeRequestOverflow() {
            overflow = RequestOverflow(evicted: overflow.evicted &+ taken.evicted,
                                       ignored: overflow.ignored &+ taken.ignored)
        }
        try? await core.markRequestsSeen()
        await load()
    }

    /// A failed read keeps the last list.
    func load() async {
        if let requests = try? await core.requests() { self.requests = requests }
        loaded = true
    }

    func setHidden(_ fp: String, hidden: Bool) async {
        try? await core.setRequestHidden(fp, hidden: hidden)
        await load()
    }
}

/// The line at the bottom of the Invitations screen after a full list
/// (spec B8, B11): the requests removed to make room, then the invitations
/// ignored. None when nothing happened.
enum OverflowLine {
    static func texts(_ o: RequestOverflow, bundle: Bundle = .main, locale: Locale = .current) -> [String] {
        var out: [String] = []
        if o.evicted > 0 {
            out.append(String(localized: "The list is full. \(Int(o.evicted)) unopened invitations were removed.",
                              bundle: bundle, locale: locale))
        }
        if o.ignored > 0 {
            out.append(String(localized: "The list is full. \(Int(o.ignored)) new invitations were ignored. Remove some to receive more.",
                              bundle: bundle, locale: locale))
        }
        return out
    }
}

/// Every invitation, visible then hidden, reached from Chats (hidden ones)
/// or Contacts (all). `requestRoute` is a request page in the stack that
/// shows the screen.
struct InvitationsView<Route: Hashable>: View {
    let core: CoreService
    let requestRoute: (String) -> Route
    @State private var model: InvitationsModel

    init(core: CoreService, requestRoute: @escaping (String) -> Route) {
        self.core = core
        self.requestRoute = requestRoute
        _model = State(initialValue: InvitationsModel(core: core))
    }

    var body: some View {
        List {
            ForEach(model.visible, id: \.fingerprint) { row($0) }
            if !model.hidden.isEmpty {
                SectionLabel("Hidden (invitations)")
                    .padding(.top, Space.s4)
                    .listRowSeparator(.hidden).listRowBackground(Color.surface)
                ForEach(model.hidden, id: \.fingerprint) { row($0) }
            }
            // Spec B11: plain text at the bottom, no icon nor background.
            ForEach(model.overflowLines, id: \.self) { line in
                Text(verbatim: line).font(.bMeta).foregroundStyle(Color.fgMuted)
                    .accessibilityIdentifier("invitations.overflow")
                    .listRowSeparator(.hidden).listRowBackground(Color.surface)
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(Color.surface)
        // Reachable only with requests, but it can empty while shown.
        .overlay {
            if model.loaded && model.requests.isEmpty {
                Text("No invitations").font(.bBody).foregroundStyle(Color.fgMuted)
                    .multilineTextAlignment(.center)
            }
        }
        .navigationTitle(Text("Invitations"))
        .toolbarTitleDisplayMode(.inline)
        .task {
            // Marking seen publishes `.contacts`: only the loop below reloads,
            // so it never marks again.
            await model.open()
            for await change in await core.changes where change == .contacts {
                await model.load()
            }
        }
    }

    private func row(_ request: ContactRequestInfo) -> some View {
        NavigationLink(value: requestRoute(request.fingerprint)) { RequestRowView(request: request) }
            .accessibilityIdentifier("invitations.row.\(request.fingerprint.prefix(8))")
            .listRowBackground(Color.surface)
            .listRowSeparator(.hidden)
            .swipeActions {
                Button { Task { await model.setHidden(request.fingerprint, hidden: !request.hidden) } } label: {
                    if request.hidden {
                        Label("Show", systemImage: "eye")
                    } else {
                        Label("Hide", systemImage: "eye.slash")
                    }
                }
                .tint(Color.fgMuted)
            }
    }
}

/// The way to the Invitations screen, with a count and a dot while one is
/// new. Chats shows it for hidden requests only (design decision 2);
/// Contacts for every request, hidden or not (invitations/rescue §11.2).
/// `route` is the screen in the stack that shows the entry. VoiceOver reads
/// one message: "Invitations, 3, 1 new".
struct InvitationsEntry<Route: Hashable>: View {
    let count: Int
    let unseen: Int
    let route: Route
    let identifier: String

    var body: some View {
        NavigationLink(value: route) {
            HStack(spacing: Space.s3) {
                Image(systemName: "envelope").font(.bSymbol(16, relativeTo: .body))
                    .foregroundStyle(Color.fgMuted).accessibilityHidden(true)
                Text("Invitations").font(.bBody).foregroundStyle(Color.fg)
                Spacer(minLength: Space.s2)
                if unseen > 0 {
                    // Drawn as `StatusDot` draws its dot, in the accent: the one "new" mark.
                    Text(verbatim: "●").font(.bSymbol(11, relativeTo: .caption, weight: .bold))
                        .foregroundStyle(Color.accent).accessibilityHidden(true)
                }
                Text(verbatim: "\(count)").font(.bMeta).foregroundStyle(Color.fgSoft)
            }
            .frame(minHeight: 44)
        }
        .accessibilityLabel(Text("Invitations") + Text(verbatim: ", \(count)"))
        .accessibilityValue(unseen > 0 ? Text("\(unseen) new") : Text(verbatim: ""))
        .accessibilityIdentifier(identifier)
    }
}
