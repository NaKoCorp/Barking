import BarkingKit
import SwiftUI

/// "Renew my card" (anti-abuse spec §7.2): a new introduction secret, so
/// whoever saw my card can no longer send me an invitation. My contacts get
/// the new card; the QR codes and links already given out stop working, and
/// the screen says so before it acts. In Settings, and offered after a
/// block or a report.
@MainActor @Observable
final class RenewCardModel {
    private(set) var renewing = false
    private(set) var failed = false
    private(set) var renewed = false
    private let core: CoreService

    init(core: CoreService) { self.core = core }

    /// One at a time: a second tap during a renewal does nothing.
    func renew() async {
        guard !renewing else { return }
        renewing = true
        defer { renewing = false }
        failed = false
        do {
            try await core.renewCard()
            renewed = true
        } catch {
            failed = true
        }
    }

    /// What the confirmation says (§7.2): what it stops, and what it breaks.
    static func warning(bundle: Bundle = .main, locale: Locale = .current) -> String {
        String(localized: "Whoever saw your card can no longer send you invitations. The QR codes and links you already shared stop working. Your contacts get the new card.",
               bundle: bundle, locale: locale)
    }
}

/// The Settings row, its confirmation, and what came of it.
struct RenewCardRow: View {
    @State private var model: RenewCardModel
    @State private var confirming = false
    @Environment(\.locale) private var locale

    init(core: CoreService) { _model = State(initialValue: RenewCardModel(core: core)) }

    var body: some View {
        Button { confirming = true } label: {
            FormRow(title: Text("Renew my card"),
                    subtitle: subtitle,
                    icon: "arrow.triangle.2.circlepath") {
                if model.renewing { ProgressView() } else { RowGlyph() }
            }
        }
        .disabled(model.renewing)
        .accessibilityIdentifier("settings.renewCard")
        .alert(Text("Renew your card?"), isPresented: $confirming) {
            Button("Renew my card", role: .destructive) { Task { await model.renew() } }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(verbatim: RenewCardModel.warning(bundle: .strings(for: locale), locale: locale))
        }
    }

    private var subtitle: Text {
        if model.failed {
            return Text("Your card could not be renewed. Try again.").foregroundStyle(Color.danger)
        }
        if model.renewed { return Text("Renewed: your contacts get the new card.") }
        return Text("Old QR codes and links stop working")
    }
}

extension View {
    /// After a block or a report: "Renew your card too?", with the same
    /// warning as Settings. `then` runs once it is answered, the renewal
    /// done or declined (a failed one can be done again from Settings).
    func renewCardOffer(isPresented: Binding<Bool>, core: CoreService,
                        then: @escaping () -> Void = {}) -> some View {
        modifier(RenewCardOffer(isPresented: isPresented, core: core, then: then))
    }
}

private struct RenewCardOffer: ViewModifier {
    @Binding var isPresented: Bool
    let core: CoreService
    let then: () -> Void
    @Environment(\.locale) private var locale

    func body(content: Content) -> some View {
        content.alert(Text("Renew your card too?"), isPresented: $isPresented) {
            Button("Renew my card") {
                Task {
                    try? await core.renewCard()
                    then()
                }
            }
            .accessibilityIdentifier("renewCard.offer.renew")
            Button("Not now", role: .cancel) { then() }
                .accessibilityIdentifier("renewCard.offer.later")
        } message: {
            Text(verbatim: RenewCardModel.warning(bundle: .strings(for: locale), locale: locale))
        }
    }
}
