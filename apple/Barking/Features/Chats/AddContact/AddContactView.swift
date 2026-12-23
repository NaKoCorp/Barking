import BarkingKit
import SwiftUI
import VisionKit

/// Add a contact (spec §5.3): scan a QR code, or show mine; a link opens the
/// confirmation directly. Once added, the sheet shows the contact's safety
/// code: compare now, or later.
struct AddContactView: View {
    let core: CoreService
    let link: String?
    /// Called with the contact's fingerprint as soon as it is added, before
    /// the safety code: the sheet may then close any way (Later, a match,
    /// a swipe).
    let onAdded: (String) -> Void
    let onDone: () -> Void
    @State private var model: AddContactModel
    @State private var tab = 0
    @State private var alias = ""
    /// "Preparing your identity…" while my card's stamp is searched.
    @State private var stamp: StampWatch

    init(core: CoreService, link: String?, onAdded: @escaping (String) -> Void = { _ in },
         onDone: @escaping () -> Void) {
        self.core = core
        self.link = link
        self.onAdded = onAdded
        self.onDone = onDone
        _model = State(initialValue: AddContactModel(core: core))
        _stamp = State(initialValue: StampWatch(core: core))
    }

    var body: some View {
        NavigationStack {
            if let contact = model.added {
                // Its own dismiss: a match closes the sheet, as it goes back
                // from a conversation.
                SafetyCodeView(core: core, contact: contact, known: model.known, inviteResult: model.inviteResult)
                    .toolbar {
                        ToolbarItem(placement: .cancellationAction) {
                            Button("Later", action: onDone).accessibilityIdentifier("addContact.later")
                        }
                    }
            } else {
                entry
            }
        }
        .presentationBackground(Color.surface)
        .task { if let link { await model.opened(link: link) } }
        .task { await stamp.watch() }
    }

    private var entry: some View {
        Group {
            if let p = model.preview {
                confirmation(p)
            } else {
                VStack(spacing: Space.s4) {
                    BarkingSegmented("Add a contact", selection: $tab, options: [(0, LocalizedStringKey("Scan")), (1, LocalizedStringKey("My code"))],
                                     labelAtAXSizes: true)
                    if stamp.preparing { IdentityPreparationBanner(fraction: stamp.fraction) }
                    if let e = model.error { errorText(e) }
                    if tab == 0 {
                        ScannerView(onBytes: { data, text in Task { await model.scanned(data, text: text) } },
                                    onText: { s in Task { await model.scannedText(s) } })
                    } else {
                        ScrollView { MyCodeView(core: core) }
                    }
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, Space.gutter)
                .padding(.top, Space.s2)
                .background(Color.surface)
            }
        }
        // A short inline title, never an empty one (iOS 26 then draws no
        // bar behind the toolbar): the confirmation's headline is the name.
        .navigationTitle(Text("Add a contact"))
        .toolbarTitleDisplayMode(.inline)
        .toolbar {
            // One dismiss control (U-29): Cancel discards a pending add.
            ToolbarItem(placement: .cancellationAction) {
                if model.preview == nil { Button("Close", action: onDone) } else { Button("Cancel", action: onDone) }
            }
        }
    }

    private func errorText(_ e: AddContactModel.AddError) -> some View {
        let text: LocalizedStringKey = switch e {
        case .notACard: "This is not a Barking card"
        case .staleCard: "This card is too old. Ask for a new one."
        case .ownCard: "This is your own card"
        case .blocked: "You blocked this person. Unblock them in Settings › Blocked contacts first."
        case .failed: "Something went wrong. Your data is safe."
        case .deviceTaken(let name, let fingerprint):
            "This device already belongs to \(DeclaredName.quoted(name, fingerprint: fingerprint))."
        }
        return Text(text).font(.bBodySmall).foregroundStyle(Color.danger).frame(maxWidth: .infinity, alignment: .leading)
    }

    /// Send an invitation with the add (design decision 5): on by default,
    /// and on again at every add.
    private var invitation: some View {
        VStack(alignment: .leading, spacing: Space.s2) {
            FormCard {
                Toggle(isOn: $model.sendsInvitation) {
                    Text("Send an invitation").font(.bBody.weight(.semibold)).foregroundStyle(Color.fg)
                }
                .tint(Color.toggleOn)
                .disabled(model.isAdding)
                .padding(.horizontal, FormRowMetrics.inset)
                .frame(minHeight: FormRowMetrics.minHeight(hasSubtitle: false))
                .accessibilityIdentifier("add.invite")
                .accessibilityHint(Text("Your card goes, encrypted, to their devices. Without it, they see your messages only after adding you."))
            }
            Text("Your card goes, encrypted, to their devices. Without it, they see your messages only after adding you.")
                .font(.bBodySmall).foregroundStyle(Color.fgMuted)
                .fixedSize(horizontal: false, vertical: true)
                // The switch's hint says it: VoiceOver hears it once.
                .accessibilityHidden(true)
        }
    }

    private func confirmation(_ p: CardPreview) -> some View {
        Group {
            VStack(alignment: .leading, spacing: Space.s3) {
                Avatar(name: p.displayName, fingerprint: p.fingerprint, size: 64)
                ScreenTitle(verbatim: DeclaredName.quoted(p.displayName, fingerprint: p.fingerprint), size: 22)
                FingerprintText(p.fingerprint)
                Text("After adding, compare the safety code with \(DeclaredName.quoted(p.displayName, fingerprint: p.fingerprint)) to be sure it is them.")
                    .font(.bBody).foregroundStyle(Color.fgMuted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            BarkingTextField("Alias (optional)", text: $alias, identifier: "addContact.alias")
            invitation
            if let e = model.error { errorText(e) }
        }
        .barkingScreen()
        .ctaBar {
            // One add at a time (review final #14): the spinner shows, and a
            // second tap while it runs is ignored.
            PrimaryButton("Add", isLoading: model.isAdding) {
                guard !model.isAdding else { return }
                // The contact's page comes next: it opens on the whole screen.
                UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
                Task {
                    guard await model.add(alias: alias), let contact = model.added else { return }
                    Haptic.success.play()
                    onAdded(contact)
                }
            }
        }
    }
}

/// VisionKit scanner; each QR code's raw symbol is decoded as bytes, handed
/// over with the scanner's own text.
struct ScannerView: View {
    let onBytes: (Data, String?) -> Void
    var onText: (String) -> Void = { _ in }
    /// What to do without a camera: it differs between adding a contact and
    /// linking a device.
    var unavailable: LocalizedStringKey = "The camera is not available. Ask your contact for their link."

    var body: some View {
        if DataScannerViewController.isSupported && DataScannerViewController.isAvailable {
            // A bounded height: inside a ScrollView the camera has no size of its own.
            Representable(onBytes: onBytes, onText: onText)
                .clipShape(.rect(cornerRadius: Radius.card))
                .frame(minHeight: 280, idealHeight: 420, maxHeight: 420)
        } else {
            Text(unavailable)
                .font(.bBody).foregroundStyle(Color.fgMuted)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.vertical, Space.s4)
        }
    }

    private struct Representable: UIViewControllerRepresentable {
        let onBytes: (Data, String?) -> Void
        let onText: (String) -> Void

        func makeUIViewController(context: Context) -> DataScannerViewController {
            let vc = DataScannerViewController(recognizedDataTypes: [.barcode(symbologies: [.qr])],
                                               qualityLevel: .accurate, isHighlightingEnabled: true)
            vc.delegate = context.coordinator
            try? vc.startScanning()
            return vc
        }

        func updateUIViewController(_ vc: DataScannerViewController, context: Context) {}
        func makeCoordinator() -> Coordinator { Coordinator(onBytes: onBytes, onText: onText) }

        final class Coordinator: NSObject, DataScannerViewControllerDelegate {
            let onBytes: (Data, String?) -> Void
            let onText: (String) -> Void
            init(onBytes: @escaping (Data, String?) -> Void, onText: @escaping (String) -> Void) {
                self.onBytes = onBytes
                self.onText = onText
            }

            func dataScanner(_ s: DataScannerViewController, didAdd items: [RecognizedItem], allItems: [RecognizedItem]) {
                for case .barcode(let b) in items {
                    if let d = (b.observation.barcodeDescriptor as? CIQRCodeDescriptor).flatMap(QRPayload.bytes(from:)) {
                        onBytes(d, b.payloadStringValue)
                        return
                    }
                    // Not byte mode (numeric, alphanumeric…): its text decides.
                    if let s = b.payloadStringValue { onText(s); return }
                }
            }
        }
    }
}

/// My card as a QR code (white ground in both themes) and a link to share:
/// the link first, the QR at most 260 pt with "Show larger" (U-27).
struct MyCodeView: View {
    let core: CoreService
    /// Also puts "Share my link" in the navigation bar (My identity).
    var shareInToolbar = false
    @State private var card: (bytes: Data, text: String)?
    @State private var notAdmin = false
    @State private var failed = false
    @State private var larger = false
    /// The root is sealed and its key gone: the 24 words seal it again.
    @State private var keyGone = false
    @State private var resealing = false
    @Environment(RootController.self) private var root

    var body: some View {
        VStack(spacing: Space.s4) {
            if let card, let img = QRPayload.image(for: card.bytes, scale: 6) {
                let link = AppLink.card(card.text) ?? URL(string: "barking://card#\(card.text)")!
                ShareLink(item: link) { Text("Share my link") }
                    .buttonStyle(.barkingPrimary)
                qr(img).frame(maxWidth: 260)
                Text("This card lets people reach you for about a month.")
                    .font(.bMeta).foregroundStyle(Color.fgMuted)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
                TextLink("Show larger") { larger = true }
                    .sheet(isPresented: $larger) { largerCode(img) }
                    .toolbar {
                        if shareInToolbar {
                            ToolbarItem(placement: .primaryAction) {
                                ShareLink(item: link) { Label("Share my link", pixel: "share") }
                            }
                        }
                    }
            } else if notAdmin {
                Text("Show your code from your admin device").foregroundStyle(Color.fgMuted)
            } else if keyGone {
                Text("Your identity is locked: the key that opened it on this iPhone is gone.")
                    .foregroundStyle(Color.fgMuted)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
                SecondaryButton("Lock again with your 24 words") { resealing = true }
                    .accessibilityIdentifier("mycode.reseal")
            } else if failed {
                Text("Something went wrong. Your data is safe.").foregroundStyle(Color.fgMuted)
                SecondaryButton("Try again") { Task { await load() } }
            } else {
                ProgressView()
            }
        }
        .frame(maxWidth: .infinity)
        .task { await load() }
        .sheet(isPresented: $resealing, onDismiss: { Task { await load() } }) {
            NavigationStack {
                ResealRootView(core: core)
                    .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close") { resealing = false } } }
            }
            .presentationBackground(Color.surface)
        }
    }

    private func qr(_ img: UIImage) -> some View {
        Image(uiImage: img).interpolation(.none).resizable().scaledToFit()
            .padding(12).background(Color.white, in: .rect(cornerRadius: Radius.card))
            .accessibilityLabel(Text("My QR code. A contact scans it to add you."))
    }

    private func largerCode(_ img: UIImage) -> some View {
        NavigationStack {
            qr(img)
                .padding(Space.gutter)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(Color.surface)
                .navigationTitle(Text("My code"))
                .navigationBarTitleDisplayMode(.inline)
                .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close") { larger = false } } }
        }
        .presentationBackground(Color.surface)
    }

    /// Only the device holding the root signs a card: tell that apart from an error.
    private func load() async {
        failed = false
        keyGone = false
        do {
            card = try await core.myCard()
        } catch BarkingError.RootLocked where root.status == .keyMissing {
            // The unlock found no key (refreshed by `unlockOnDemand`): only
            // the 24 words open the identity again, nothing to retry.
            keyGone = true
        } catch {
            let devices = (try? await core.myDevices()) ?? []
            if devices.contains(where: { $0.thisDevice && !$0.admin }) { notAdmin = true } else { failed = true }
        }
    }
}
