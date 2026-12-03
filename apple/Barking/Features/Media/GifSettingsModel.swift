import BarkingKit
import Foundation
import Observation

/// Settings › GIFs (spec GIF §9.3): the provider's consent and "Play GIFs
/// automatically", as the core holds them. One instance serves the Settings
/// row and the screen, so the row's subtitle follows a change at once.
@MainActor @Observable
final class GifSettingsModel {
    private let core: CoreService

    /// GIFs are on: a still accepted warning stands (here or synced).
    private(set) var enabled = false
    /// Play GIFs automatically; off by default, kept while GIFs are off.
    private(set) var autoLoad = false
    /// Clips start with sound on their own (with auto-play); off by default.
    private(set) var clipSound = false
    /// While on: which of my other devices they were turned on from; nil
    /// when turned on here.
    private(set) var enabledFrom: GifConsentOrigin?
    /// When the consent in force was given.
    private(set) var enabledAt: Date?
    /// The active provider, as the core names it: what the warning names
    /// and links. Nil until `load` read it: nothing can be turned on then,
    /// and no settings are shown.
    private(set) var provider: MediaProviderInfo?
    /// My other devices, which the consent applies to as well.
    private(set) var linkedDevices = 0
    /// The warning changed since the version accepted (spec §6.4): GIFs are
    /// off and the warning shows again with "Updated".
    private(set) var updated = false
    /// The last change was not stored: the screen shows what the core holds.
    private(set) var saveFailed = false

    init(core: CoreService) {
        self.core = core
    }

    func load() async {
        if provider == nil { provider = try? await core.gifProvider() }
        linkedDevices = ((try? await core.myDevices()) ?? []).filter { !$0.thisDevice }.count
        await readSettings()
    }

    /// The settings again, as the core holds them now (changed in Settings,
    /// or by a sync from another of my devices).
    func refresh() async {
        if provider == nil { await load() } else { await readSettings() }
    }

    /// After "Use GIFs": the core records the warning version just shown.
    /// Throws when it did not store it (GIFs stay off). The settings are
    /// read in the write's own call: a read after it could wait on the sync
    /// it starts.
    func enable() async throws {
        // Never a provider or a warning version the core did not name.
        guard let provider else { throw GifSettingsError.providerNotLoaded }
        do {
            let s = try await core.enableMediaProvider(provider.id, warningVersion: provider.warningVersion)
            saveFailed = false
            if let s { apply(s) } else { enabled = true; enabledFrom = nil; updated = false }
        } catch {
            saveFailed = true
            await readSettings()
            throw error
        }
    }

    /// Immediate, without confirmation.
    func disable() async {
        guard let provider else { return }
        let previous = enabled
        enabled = false
        do {
            let s = try await core.disableGifProvider(provider.id)
            saveFailed = false
            if let s { apply(s) } else { enabledFrom = nil; enabledAt = nil }
        } catch {
            saveFailed = true
            enabled = previous
            await readSettings()
        }
    }

    func setAutoLoad(_ on: Bool) async {
        let previous = autoLoad
        autoLoad = on
        do {
            let s = try await core.setGifAutoLoad(on)
            saveFailed = false
            if let s { apply(s) }
        } catch {
            saveFailed = true
            autoLoad = previous
            await readSettings()
        }
    }

    /// Only once the provider is known: the settings are its settings.
    private func readSettings() async {
        guard provider != nil, let s = try? await core.mediaSettings() else { return }
        apply(s)
    }

    private func apply(_ s: MediaSettingsInfo) {
        enabled = s.enabled
        autoLoad = s.autoLoad
        clipSound = s.clipSound
        enabledFrom = s.enabled ? GifConsentOrigin(s) : nil
        enabledAt = s.enabledAt.map { Date(timeIntervalSince1970: TimeInterval($0)) }
        updated = !s.enabled && s.consentOutdated
    }
}

/// Where GIFs were turned on, when not on this phone.
enum GifConsentOrigin: Equatable {
    /// One of my devices, by its name.
    case device(String)
    /// A device no longer in my list (or without a name): "another device",
    /// in the app's language.
    case anotherDevice

    /// Nil when turned on here.
    init?(_ s: MediaSettingsInfo) {
        if let name = s.enabledFromOtherDevice, !name.isEmpty {
            self = .device(name)
        } else if s.enabledFromUnlistedDevice {
            self = .anotherDevice
        } else {
            return nil
        }
    }
}

enum GifSettingsError: Error {
    /// `enable` before `load` read the provider from the core.
    case providerNotLoaded
}
