import BarkingKit
import SwiftUI

/// On the existing device: offer QR, scan the request, confirm, share the file.
struct LinkNewDeviceView: View {
    let onDone: () -> Void
    @State private var model: LinkModel
    @State private var history = true
    @State private var scanning = false

    /// `confirmed`: the owner was checked on the way in, for the first code.
    init(core: CoreService, confirmed: Bool = false, onDone: @escaping () -> Void) {
        self.init(model: LinkModel(core: core, confirmed: confirmed), onDone: onDone)
    }

    init(model: LinkModel, onDone: @escaping () -> Void) {
        self.onDone = onDone
        _model = State(initialValue: model)
    }

    var body: some View {
        NavigationStack {
            // One stable container: what runs once must not run at each step.
            VStack(spacing: 0) {
                if case .offer(let offer) = model.state, !scanning {
                    LinkOfferPanel(offer: offer, onScan: { scanning = true }, onNewCode: { Task { await model.start() } })
                } else if case .share(let url) = model.state {
                    steps.ctaBar {
                        ShareLink(item: url) { Text("Send the link file") }
                            .buttonStyle(.barkingPrimary)
                    }
                } else {
                    steps
                }
            }
            .background(Color.surface)
            // Its own short title: « Lier un nouvel appareil » truncated in the
            // inline bar at AX3 (review B5 #3). The button keeps the long one.
            .navigationTitle(Text("Link a device"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close", action: onDone) } }
        }
        .presentationBackground(Color.surface)
        .task { if model.state == .idle { await model.start() } }
        // Face ID refused: back to the devices, no message (spec B11).
        .onChange(of: model.state) { _, state in if state == .cancelled { onDone() } }
        .onDisappear { model.cleanup() }
    }

    /// Scrolls: at accessibility sizes the steps, the code and the button are
    /// taller than the sheet.
    private var steps: some View {
        Group {
            if let stop = model.stop { Track.link(stop) }
            switch model.state {
            case .idle, .cancelled:
                ProgressView().frame(maxWidth: .infinity)
            case .offer:
                LinkInstruction(.thisDevice, "Scan the code the new device shows.")
                ScannerView(onBytes: { data, _ in Task { await model.scannedRequest(data) } },
                            unavailable: "The camera is not available. Linking needs it to scan the new device's code.")
            case .confirm(let name):
                ScreenTitle("Link \(name)?", size: 22)
                Toggle("Transfer encrypted history", isOn: $history).toggleStyle(CheckboxStyle())
                PrimaryButton("Link") { Task { await model.accept(history: history) } }
            case .share:
                VStack(alignment: .leading, spacing: 0) {
                    StepScene("second-device")
                    LinkInstruction(.thisDevice, "Send the file to the new device over a channel you control.")
                }
                LinkInstruction(.thenNewDevice, "Open the file you received: it opens in Barking.")
                // The new device takes the file up to a day after the code expired.
                Text("Usable once, within a day.").font(.bBody).foregroundStyle(Color.fgMuted)
            case .refused(let text):
                Banner(kind: .danger, title: LocalizedStringKey(text))
                PrimaryButton("Start again") { Task { scanning = false; await model.start() } }
            }
        }
        .barkingScreen(spacing: Space.s4)
    }
}

/// What to do, headed by the phone it happens on, from the point of view of
/// the one in hand. Read as one line by VoiceOver.
struct LinkInstruction: View {
    enum Place {
        case thisDevice, otherDevice, thenNewDevice

        var heading: LocalizedStringKey {
            switch self {
            case .thisDevice: "On this device"
            case .otherDevice: "On your other device"
            case .thenNewDevice: "Then on the new device"
            }
        }
    }

    private let place: Place
    private let text: LocalizedStringKey
    @Environment(\.dynamicTypeSize) private var typeSize

    init(_ place: Place, _ text: LocalizedStringKey) {
        self.place = place
        self.text = text
    }

    var body: some View {
        HStack(alignment: .top, spacing: Space.s3) {
            if !typeSize.isAccessibilitySize {
                PixelIcon("device").foregroundStyle(Color.accent)
                    .frame(width: 32, height: 32)
                    .background(Color.wash, in: .rect(cornerRadius: Radius.tile))
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(place.heading).font(BarkingFont.mono(.subheadline, size: 15, weight: .medium)).foregroundStyle(Color.fg)
                Text(text).font(.bBody).foregroundStyle(Color.fgMuted)
            }
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .accessibilityElement(children: .combine)
    }
}

/// The offer (U-28): the code with what to do on each phone, the time it has
/// left (a live mm:ss, or a fixed "valid until" under Reduce Motion) and, once it
/// has expired, a new code instead of the scan button.
private struct LinkOfferPanel: View {
    let offer: Data
    let onScan: () -> Void
    let onNewCode: () -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        if let expiry = LinkOfferExpiry.date(of: offer) {
            if reduceMotion {
                // Redrawn once, when the offer expires: nothing ticks.
                TimelineView(.explicit([expiry])) { _ in
                    screen(LinkCountdown.of(now: Date(), expiry: expiry, reduceMotion: true))
                }
            } else {
                TimelineView(.periodic(from: .now, by: 1)) { context in
                    screen(LinkCountdown.of(now: context.date, expiry: expiry, reduceMotion: false))
                }
            }
        } else {
            screen(nil)
        }
    }

    /// The button is pinned, and the code leaves room for the time it has left
    /// above it on a small iPhone.
    private func screen(_ countdown: LinkCountdown?) -> some View {
        Group {
            Track.link(0)
            if countdown == .expired {
                Banner(kind: .info, title: "This code has expired.")
            } else {
                LinkInstruction(.otherDevice, "Tap I already have an identity, then I still have my other device. Scan this code.")
                LinkCode(data: offer, scale: 8, side: 260, label: "Link code. The new device scans it.")
                    .accessibilityIdentifier("link.code")
                validity(countdown)
                LinkInstruction(.thisDevice, "Then tap Scan the new device's code and scan the code it shows.")
            }
        }
        .barkingScreen(spacing: Space.s4)
        .ctaBar {
            if countdown == .expired {
                PrimaryButton("New code", action: onNewCode)
            } else {
                PrimaryButton("Scan the new device's code", action: onScan)
            }
        }
    }

    @ViewBuilder private func validity(_ countdown: LinkCountdown?) -> some View {
        switch countdown {
        case .live(let clock): line(Text("Expires in \(clock) · usable once"))
        case .until(let date): line(Text("Valid until \(date, format: .dateTime.hour().minute()) and usable once."))
        case .expired: EmptyView()
        case nil: Text("Valid for 10 minutes and usable once.").font(.bBody).foregroundStyle(Color.fgMuted)
        }
    }

    private func line(_ text: Text) -> some View {
        text.font(BarkingFont.mono(.footnote, size: 13)).foregroundStyle(Color.fgMuted)
            .monospacedDigit()
            .multilineTextAlignment(.center)
            .frame(maxWidth: .infinity)
    }
}

/// A code the other phone scans, on white in both themes.
private struct LinkCode: View {
    let data: Data
    let scale: CGFloat
    /// Its largest side: a code with more dots takes more room.
    let side: CGFloat
    let label: LocalizedStringKey

    var body: some View {
        if let img = QRPayload.image(for: data, scale: scale) {
            Image(uiImage: img).interpolation(.none).resizable().scaledToFit()
                .frame(maxWidth: side)
                .padding(12).background(Color.white, in: .rect(cornerRadius: Radius.card))
                .frame(maxWidth: .infinity)
                .accessibilityLabel(Text(label))
        }
    }
}

/// On the new device (onboarding): scan the offer, show the request, wait
/// for the `.barkinglink` file, then the page that says it is linked.
struct LinkFromExistingView: View {
    @Environment(AppRouter.self) private var router
    @State private var model: NewDeviceLinkModel
    @State private var importing = false
    /// What a button of the last page does; nil: the app's own effects.
    private let exits: OnboardingModel.RestoreExits?

    init(resume: CoreService? = nil) {
        self.init(model: NewDeviceLinkModel(resume: resume))
    }

    init(model: NewDeviceLinkModel, exits: OnboardingModel.RestoreExits? = nil) {
        self.exits = exits
        _model = State(initialValue: model)
    }

    var body: some View {
        VStack(spacing: 0) {
            if let facts = model.facts {
                ReadyView(facts: facts, onAdd: { leave(adding: true) }, onLater: { leave(adding: false) })
            } else if model.state == .waiting || isShowingCode {
                steps.ctaBar { SecondaryButton("Open the link file") { importing = true } }
            } else {
                steps
            }
        }
        .background(Color.surface)
        // Short: the full "Link to an existing device" truncated in the
        // inline bar at AX3 (UI review B5 carry).
        .navigationTitle(Text("Link this device"))
        .toolbarTitleDisplayMode(.inline)
        .fileImporter(isPresented: $importing, allowedContentTypes: [.barkingLink, .data]) { result in
            if case .success(let url) = result { Task { await receive(url) } }
        }
        .onChange(of: router.pendingLinkFile, initial: true) { _, url in
            if let url = router.takePendingLinkFile() { Task { await receive(url) } }
        }
    }

    private var isShowingCode: Bool { if case .request = model.state { true } else { false } }

    /// A button of the last page: the app opens, then iOS asks about notifications.
    private func leave(adding: Bool) {
        guard let core = model.core else { return }
        (exits ?? .app(router)).leave(core, adding: adding)
    }

    /// Scrolls like the other forms: at AX sizes the field, its footer, the
    /// steps and the camera are taller than the screen.
    private var steps: some View {
        Group {
            if let stop = model.stop { Track.link(stop) }
            switch model.state {
            case .scanOffer:
                VStack(alignment: .leading, spacing: 0) {
                    StepScene("second-device")
                    BarkingTextField("This device's name", text: $model.deviceName,
                                     footer: "Shown on your other devices, and to your contacts in your card.",
                                     identifier: "link.deviceName")
                }
                LinkInstruction(.otherDevice, "Open Settings, Linked devices, Link a new device.")
                LinkInstruction(.thisDevice, "Scan the code it shows.")
                // Linking needs the camera: the other device's code is only a QR (U-13).
                ScannerView(onBytes: { data, _ in Task { await model.scannedOffer(data) } },
                            unavailable: "The camera is not available. Linking needs it to scan your other device's code.")
            case .request(let request):
                LinkInstruction(.otherDevice, "Tap Scan the new device's code, then scan this code.")
                LinkCode(data: request, scale: 5, side: 320, label: "Link code. Your other device scans it.")
                    .accessibilityIdentifier("link.request")
                waiting.frame(maxWidth: .infinity)
            case .waiting:
                waiting
                LinkInstruction(.thisDevice, "Open the link file once your other device has sent it.")
                Button("Start again") { Task { await model.startAgain(); router.restartOnboarding() } }
                    .foregroundStyle(Color.accent).frame(minHeight: 44)
            case .done:
                // The last page took over: it comes with the file.
                EmptyView()
            case .refused(let text):
                Banner(kind: .danger, title: LocalizedStringKey(text))
                PrimaryButton("Start again") { Task { await model.startAgain() } }
            }
        }
        .barkingScreen(spacing: Space.s4)
    }

    private var waiting: some View {
        Text("Waiting for your other device").font(BarkingFont.mono(.footnote, size: 13))
            .foregroundStyle(Color.fgMuted)
    }

    private func receive(_ url: URL) async {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        // A link file is at most the core's bundle limit plus the history.
        let size = (try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? 0
        guard size <= 8 * 1024 * 1024, let data = try? Data(contentsOf: url) else { return }
        await model.received(package: data)
    }
}
