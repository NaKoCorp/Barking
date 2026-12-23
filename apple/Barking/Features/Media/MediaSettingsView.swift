import BarkingKit
import SwiftUI

/// Settings › Media (spec §9.4, spec GIF §9.3). Turning on goes through
/// the warning sheet only: the switch flips after "Use Klipy". Turning off
/// is immediate. Once on, "In chats" holds two independent switches:
/// loading without a tap, and clips starting with sound.
struct MediaSettingsView: View {
    let core: CoreService
    let model: MediaSettingsModel
    @State private var showsWarning = false
    @Environment(\.locale) private var locale

    var body: some View {
        // Until the core named the provider, nothing names it: the switch
        // waits, off and disabled.
        let name = model.provider?.name ?? ""
        Group {
            VStack(alignment: .leading, spacing: 0) {
                DataScene("media-direct", shown: model.drawsScene)
                use(name)
            }
            if model.enabled {
                VStack(alignment: .leading, spacing: Space.s2) {
                    SectionLabel("In chats")
                    FormCard {
                        toggle("Load automatically", isOn: model.autoLoad, identifier: "media.autoLoad",
                               hint: "Each item shown is requested from \(name) from your address. Off, you choose one by one") { on in
                            await model.setAutoLoad(on)
                        }
                    }
                    note("Each item shown is requested from \(name) from your address. Off, you choose one by one")
                        .accessibilityHidden(true)
                }
                VStack(alignment: .leading, spacing: Space.s2) {
                    FormCard {
                        toggle("Play clips with sound", isOn: model.clipSound, identifier: "media.clipSound",
                               hint: "Clips start with sound. Your ring/silent switch still mutes them") { on in
                            await model.setClipSound(on)
                        }
                    }
                    note("Clips start with sound. Your ring/silent switch still mutes them").accessibilityHidden(true)
                }
            }
            if model.saveFailed {
                Banner(kind: .danger, title: "Not saved. Try again.")
            }
            VStack(alignment: .leading, spacing: Space.s2) {
                NavigationLink { TransparencyView(core: core) } label: {
                    Text("See what was sent in Transparency ›").font(.bBody.weight(.semibold))
                        .foregroundStyle(Color.accent)
                        .frame(minHeight: 44, alignment: .leading)
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("media.transparency")
                note("These settings apply to all your linked devices")
            }
        }
        .barkingScreen()
        .navigationTitle(Text("Media (settings)"))
        .task { await model.load() }
        .sheet(isPresented: $showsWarning) {
            if let provider = model.provider {
                ProviderWarningSheet(provider: provider, linkedDevices: model.linkedDevices, updated: model.updated) {
                    Task { try? await model.enable() }
                }
            }
        }
    }

    private func use(_ name: String) -> some View {
        VStack(alignment: .leading, spacing: Space.s2) {
            FormCard {
                Toggle(isOn: Binding(get: { model.enabled }, set: { on in
                    if on { showsWarning = true } else { Task { await model.disable() } }
                })) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Use \(name)").font(.bBody.weight(.semibold)).foregroundStyle(Color.fg)
                        // The kinds this provider serves for the app.
                        Text(verbatim: Self.kindsLabel(model.provider?.kinds ?? [], locale: locale))
                            .font(BarkingFont.sans(.footnote, size: 13)).foregroundStyle(Color.fgMuted)
                    }
                }
                .tint(Color.toggleOn)
                .disabled(model.provider == nil)
                .padding(.horizontal, FormRowMetrics.inset)
                .frame(minHeight: FormRowMetrics.minHeight(hasSubtitle: true))
                .accessibilityIdentifier("media.use")
                .accessibilityHint(Text(stateNote(name)))
            }
            // What the switch means in its current state, never the other.
            note(stateNote(name)).accessibilityHidden(true)
        }
    }

    /// "GIFs, stickers, clips and memes": what the provider serves, in the
    /// order of the tabs; the tab names, listed, for any other set.
    static func kindsLabel(_ kinds: [MediaKindInfo], locale: Locale) -> String {
        let bundle = Bundle.strings(for: locale)
        let all: [MediaKindInfo] = [.gif, .sticker, .clip, .meme]
        if all.allSatisfy(kinds.contains) {
            return String(localized: "GIFs, stickers, clips and memes", bundle: bundle, locale: locale)
        }
        return all.filter(kinds.contains).map { kind in
            switch kind {
            case .gif: String(localized: "GIFs", bundle: bundle, locale: locale)
            case .sticker: String(localized: "Stickers", bundle: bundle, locale: locale)
            case .clip: String(localized: "Clips", bundle: bundle, locale: locale)
            case .meme: String(localized: "Memes", bundle: bundle, locale: locale)
            }
        }.joined(separator: ", ")
    }

    private func toggle(_ title: LocalizedStringKey, isOn: Bool, identifier: String, hint: LocalizedStringKey,
                        set: @escaping (Bool) async -> Void) -> some View {
        Toggle(isOn: Binding(get: { isOn }, set: { on in Task { await set(on) } })) {
            Text(title).font(.bBody.weight(.semibold)).foregroundStyle(Color.fg)
        }
        .tint(Color.toggleOn)
        .padding(.horizontal, FormRowMetrics.inset)
        .frame(minHeight: FormRowMetrics.minHeight(hasSubtitle: false))
        .accessibilityIdentifier(identifier)
        .accessibilityHint(Text(hint))
    }

    /// Off: Barking never contacts the provider. On: where from and when
    /// ("Turned on from iPhone · 27 Nov"), or what the provider sees when
    /// turned on here.
    private func stateNote(_ name: String) -> LocalizedStringKey {
        guard model.enabled else { return "Off, Barking never contacts \(name)" }
        guard let from = model.enabledFrom else { return "On · \(name) sees your IP address" }
        let who = switch from {
        case .device(let device): device
        case .anotherDevice: String(localized: "another device")
        }
        let day = model.enabledAt?.formatted(.dateTime.day().month(.abbreviated)) ?? ""
        return "Turned on from \(who) · \(day)"
    }

    private func note(_ text: LocalizedStringKey) -> some View {
        Text(text).font(BarkingFont.sans(.footnote, size: 13)).foregroundStyle(Color.fgMuted)
            .fixedSize(horizontal: false, vertical: true)
    }
}
