import XCTest
@testable import Barking
@testable import BarkingKit

/// Settings › GIFs & stickers (spec §9.4, spec GIF §9.3): what the switches
/// do and what the screen shows, read from the core.
@MainActor
final class MediaSettingsModelTests: XCTestCase {
    private func model(_ d: FakeDevice) -> MediaSettingsModel {
        MediaSettingsModel(core: CoreService(device: d, runner: DirectRunner()))
    }

    /// Turning on passes the warning version the user just read.
    func testEnableCallsCoreWithWarningVersion() async throws {
        let d = FakeDevice()
        d.gifProviderInfo.warningVersion = 3
        let m = model(d)
        await m.load()
        XCTAssertFalse(m.enabled)
        try await m.enable()
        XCTAssertEqual(d.gifEnabled.map(\.provider), [1])
        XCTAssertEqual(d.gifEnabled.map(\.warningVersion), [3])
        XCTAssertTrue(m.enabled)
    }

    /// Turning off is one call, no confirmation, and the screen follows.
    func testDisableIsImmediate() async {
        let d = FakeDevice()
        d.gifSettingsInfo.enabled = true
        let m = model(d)
        await m.load()
        XCTAssertTrue(m.enabled)
        await m.disable()
        XCTAssertEqual(d.gifDisabled, [1])
        XCTAssertFalse(m.enabled)
    }

    /// Turned on from another of my devices: its name is shown.
    func testEnabledFromOtherDeviceShown() async {
        let d = FakeDevice()
        d.gifSettingsInfo = MediaSettingsInfo(enabled: true, autoLoad: false, enabledFromOtherDevice: "iPhone",
                                            enabledAt: 1_795_000_000, consentOutdated: false, enabledFromUnlistedDevice: false, clipSound: false)
        let m = model(d)
        await m.load()
        XCTAssertEqual(m.enabledFrom, .device("iPhone"))
        XCTAssertEqual(m.enabledAt, Date(timeIntervalSince1970: 1_795_000_000))
    }

    /// Turned on from a device no longer listed: the core says so as a
    /// flag, and the app words it, in French too.
    func testEnabledFromUnlistedDeviceIsLocalized() async throws {
        let d = FakeDevice()
        d.gifSettingsInfo = MediaSettingsInfo(enabled: true, autoLoad: false, enabledFromOtherDevice: nil,
                                            enabledAt: 1_795_000_000, consentOutdated: false,
                                            enabledFromUnlistedDevice: true, clipSound: false)
        let m = model(d)
        await m.load()
        XCTAssertEqual(m.enabledFrom, .anotherDevice)
        let fr = try XCTUnwrap(Bundle.main.path(forResource: "Localizable", ofType: "strings", inDirectory: nil,
                                                forLocalization: "fr").flatMap { NSDictionary(contentsOfFile: $0) })
        XCTAssertEqual(fr["another device"] as? String, "un autre appareil")
        // Off: no origin, whatever the flag.
        d.gifSettingsInfo.enabled = false
        await m.load()
        XCTAssertNil(m.enabledFrom)
    }

    /// The core stored the consent but the read that follows failed: the
    /// switch still shows GIFs on (a read must not undo a stored write).
    func testEnableStandsWhenTheReadBackFails() async throws {
        let d = FakeDevice()
        let m = model(d)
        await m.load()
        d.gifSettingsError = BarkingError.Storage(detail: "locked")
        try await m.enable()
        XCTAssertTrue(m.enabled)
        XCTAssertFalse(m.saveFailed)
    }

    /// Turned on here: no origin line.
    func testEnabledHereShowsNoOrigin() async throws {
        let d = FakeDevice()
        let m = model(d)
        await m.load()
        try await m.enable()
        XCTAssertNil(m.enabledFrom)
    }

    /// A refused activation keeps GIFs off and throws.
    func testEnableFailureKeepsOff() async {
        let d = FakeDevice()
        d.gifError = BarkingError.Storage(detail: "disk")
        let m = model(d)
        await m.load()
        do {
            try await m.enable()
            XCTFail("enable should throw")
        } catch {}
        XCTAssertFalse(m.enabled)
    }

    /// A refused deactivation shows what the core holds, and says so.
    func testDisableFailureSaysSo() async {
        let d = FakeDevice()
        d.gifSettingsInfo.enabled = true
        let m = model(d)
        await m.load()
        d.gifError = BarkingError.Storage(detail: "disk")
        await m.disable()
        XCTAssertTrue(m.enabled)
        XCTAssertTrue(m.saveFailed)
    }

    func testSetAutoLoad() async {
        let d = FakeDevice()
        d.gifSettingsInfo.enabled = true
        let m = model(d)
        await m.load()
        XCTAssertFalse(m.autoLoad, "off by default")
        await m.setAutoLoad(true)
        XCTAssertEqual(d.gifAutoLoad, [true])
        XCTAssertTrue(m.autoLoad)
    }

    /// "Play clip sound automatically" shows only once "Play automatically"
    /// is on (spec §9.4); its value is kept while hidden.
    func testClipSoundHiddenUntilAutoPlay() async {
        let d = FakeDevice()
        d.gifSettingsInfo.clipSound = true
        let m = model(d)
        await m.load()
        XCTAssertFalse(m.showsClipSound, "GIFs off")
        d.gifSettingsInfo.enabled = true
        await m.load()
        XCTAssertFalse(m.showsClipSound, "auto-play off")
        XCTAssertTrue(m.clipSound, "kept while hidden")
        await m.setAutoLoad(true)
        XCTAssertTrue(m.showsClipSound)
        await m.setAutoLoad(false)
        XCTAssertFalse(m.showsClipSound)
    }

    /// The switch writes to the core, and a refused write shows what the
    /// core holds, and says so.
    func testSetClipSoundCallsCore() async {
        let d = FakeDevice()
        d.gifSettingsInfo.enabled = true
        d.gifSettingsInfo.autoLoad = true
        let m = model(d)
        await m.load()
        XCTAssertFalse(m.clipSound, "off by default")
        await m.setClipSound(true)
        XCTAssertEqual(d.mediaClipSound, [true])
        XCTAssertTrue(m.clipSound)
        d.gifError = BarkingError.Storage(detail: "disk")
        await m.setClipSound(false)
        XCTAssertTrue(m.clipSound)
        XCTAssertTrue(m.saveFailed)
    }

    /// The warning counts my other devices, not this one.
    func testLinkedDevicesAreTheOtherOnes() async {
        let d = FakeDevice()
        d.devicesList = [
            MyDeviceInfo(id: "a", name: "This", issuedAt: 1, thisDevice: true, admin: true),
            MyDeviceInfo(id: "b", name: "iPad", issuedAt: 1, thisDevice: false, admin: false),
            MyDeviceInfo(id: "c", name: "Mac", issuedAt: 1, thisDevice: false, admin: false),
        ]
        let m = model(d)
        await m.load()
        XCTAssertEqual(m.linkedDevices, 2)
    }

    /// The provider's name and privacy link come from the core.
    func testProviderFromCore() async {
        let d = FakeDevice()
        let m = model(d)
        await m.load()
        XCTAssertEqual(m.provider?.name, "Klipy")
        XCTAssertEqual(m.provider?.privacyUrl, "https://klipy.com/support/privacy-policy")
    }

    /// Before the core named the provider, nothing is named and nothing can
    /// be turned on: no stand-in provider reaches the core.
    func testEnableBeforeLoadRefuses() async {
        let d = FakeDevice()
        let m = model(d)
        XCTAssertNil(m.provider)
        do {
            try await m.enable()
            XCTFail("enable should throw before load")
        } catch {}
        XCTAssertTrue(d.gifEnabled.isEmpty)
        XCTAssertFalse(m.enabled)
    }

    /// A consent for an older warning: off, and the warning says "Updated".
    func testOutdatedConsentShowsUpdated() async throws {
        let d = FakeDevice()
        d.gifSettingsInfo.consentOutdated = true
        let m = model(d)
        await m.load()
        XCTAssertFalse(m.enabled)
        XCTAssertTrue(m.updated)
        try await m.enable()
        XCTAssertTrue(m.enabled)
        XCTAssertFalse(m.updated)
    }

    /// Never turned on: the warning is not "Updated".
    func testNeverEnabledIsNotUpdated() async {
        let d = FakeDevice()
        let m = model(d)
        await m.load()
        XCTAssertFalse(m.updated)
    }

    /// The build's key reaches the core trimmed; none or blank: nil.
    func testKlipyKeyFromInfo() {
        XCTAssertEqual(MediaKeys.klipy(info: ["BarkingKlipyKey": " abc123 "]), "abc123")
        XCTAssertNil(MediaKeys.klipy(info: ["BarkingKlipyKey": ""]))
        XCTAssertNil(MediaKeys.klipy(info: ["BarkingKlipyKey": "  "]))
        XCTAssertNil(MediaKeys.klipy(info: [:]))
    }

    /// Every text of the media screens has French.
    func testMediaStringsInFrench() throws {
        let fr = try XCTUnwrap(Bundle.main.path(forResource: "Localizable", ofType: "strings", inDirectory: nil,
                                                forLocalization: "fr").flatMap { NSDictionary(contentsOfFile: $0) })
        for key in ["GIFs & stickers", "Off (media)", "On · %@ sees your IP address", "Use %@", "Use %@?",
                    "GIFs, stickers, clips and memes",
                    "Off, Barking never contacts %@", "Turned on from %@ · %@", "another device",
                    "Play automatically", "Play automatically ›",
                    "Each item shown is requested from %@ from your address. Off, you choose one by one",
                    "Play clip sound automatically", "Clips start with sound. Your ring/silent switch still mutes them",
                    "See what was sent in Transparency ›", "These settings apply to all your linked devices",
                    "Updated",
                    "To search and show GIFs, stickers, clips and memes, this phone connects directly to %@, a US company. %@ will receive:",
                    "your IP address, which reveals your approximate location", "your searches",
                    "which items you send and show, and when",
                    "By matching requests, %@ can work out who you exchange GIFs, stickers, clips and memes with. Your messages and contacts stay encrypted and are never sent to %@. Barking doesn't control what %@ does with this data.",
                    "You can turn it off anytime in Settings › GIFs & stickers.", "%@ privacy policy ›", "Not now",
                    "GIFs and stickers"] {
            XCTAssertNotNil(fr[key], "missing French for \(key)")
        }
        // The GIF-only texts they replace are gone.
        for key in ["Play GIFs automatically", "Play GIFs automatically ›", "Use GIFs", "Use GIFs from %@?",
                    "Use GIFs from %@", "your GIF searches", "Off (GIFs)"] {
            XCTAssertNil(fr[key], "stale key \(key)")
        }
        for lang in ["en", "fr"] {
            let plurals = try XCTUnwrap(Bundle.main.path(forResource: "Localizable", ofType: "stringsdict", inDirectory: nil,
                                                         forLocalization: lang).flatMap { NSDictionary(contentsOfFile: $0) })
            let rule = (plurals["Applies to your %lld linked devices."] as? NSDictionary)?["n"] as? NSDictionary
            XCTAssertNotNil(rule?["one"], lang)
            XCTAssertNotNil(rule?["other"], lang)
        }
    }

    /// The kinds line follows the app's language (`\.locale`), not the
    /// system's: French reads "Mèmes" whatever the phone's language.
    func testKindsLabelFollowsTheAppLocale() {
        let fr = Locale(identifier: "fr")
        XCTAssertEqual(MediaSettingsView.kindsLabel([.meme], locale: fr), "Mèmes")
        XCTAssertEqual(MediaSettingsView.kindsLabel([.gif, .sticker, .clip, .meme], locale: fr),
                       "GIF, stickers, clips et mèmes")
        XCTAssertEqual(MediaSettingsView.kindsLabel([.meme], locale: Locale(identifier: "en")), "Memes")
    }
}
