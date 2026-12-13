import AVFoundation
import XCTest
@testable import Barking
@testable import BarkingKit

/// The launch seed UI tests use instead of walking the onboarding. Every
/// test ends by erasing the identity: the unit tests share one app container.
@MainActor
final class UITestSeedTests: XCTestCase {
    // Same card as BarkingUITests/Fixtures.swift (the targets share no files).
    private let samCardForTests = "barking3:swNTYW3szbD0LvYMLSQ7aOBfGj65gKPLPRj4iFTPHpSt0ynA1cuO-NgGAezNsPQu9gwtJDto4F8aPrmAo8s9GPiIVM8elK3TKcDVn7ApzaczGS8xcwrC7EmbtqqHosphbrBFvEdNSEuSA5nja0R6qyUl__2ziXDcwdsRe7RLWGKn38e8Tjh55lrnVQVwaG9uZcuO-NgGHzcllSxRKlpuwEIkSf1ZM4iQu5o3v_O0wZfFd2DQuWjCTA29_uRsUdpNJjXrmXj549CjN7gavu4SCImvIPeZBgLDUpq_pT5XEaCgAMEGrRoJLLAIgVllJIUkbCt5tKCi5idJfeh6RR857xw2LeRMabWxhbiMu0OAbXZRTVLNkwcpJc9P9MRevjFYAgG5_3kWsg-4WKwiw6mSGRVKicFHxmGDx2uWBwOXmJeM3QjOcZSTJnBnHChJ5-OWM5NmoY8HAZ-wKc2nMxkvMXMKwuxJm7aqh6LKYW6wRbxHTUhLkgOZ42tEeqslJf_9s4lw3MHbEXu0S1hip9_HvE44eeZa51XngdHRBdndUSddVncYqAlQ4xGul1pwp9i26xyjkIq6RuPTAXtZ7fr8qQGgCZS4PNnsKhclxI_aHx9Gs7MCbjVBjDK7tx7BDvhKTMXDAqWnZGwAnIOiEfuYZ7ZjV_Z8kbP6HIu1tZ10P1aslNZ0JTgglMFAMx4Fnprmp2hQmfymSyJypLUQuYWsxYvBuWTgmD3netHngkpzvfCcrAEMa2dDgvTCZdNlqLTgtHyxrLEMCbLHFLDZeKyEVr3DM2hmRc44ER5oya5sZu10z_A1wDfSvrTbJw6ynxQ8aj_UGPj5Y-JpxTa5Xn-hzI1cqwTzsvuiXRp8srA1tb2je7dVNVrhqv2zjWwbEtu4fC8EIssXgBK2KzWKXJ22rWWZBQTqo3rVeNRlsCUARVkTT4AEw8eAByNCe0LLmNTaaLGcOEmAKdOHU3arXQPASFOjj0JWUlNcbetMwR7xJlbVruEiFTFwH0gnMyTFx2y2tcAWn-P8E-l3mWGagyvrQtDKwwXrBVp8KUwHy7BKTAQbvGfRuFKVkxUKjlEqcZ9RRuKArqDjw1gxC8oER4cSwoiWW3ViBskMBSzDcDczIcDoPwzmPbg8QPLwCmWzhONyzz1HBHbJCZa2HL_ME2qsmfuif9fnLivZppBsbEsWPxllsGF6l1HAptiykZ2Ibuo8a7JiWWGQJZSVovtgpJOmVV6Upp7jzmmyuCUIpgVQm_lzquaKx8xJXt2GPXzHG9paDiIKTzPZOPKBHVP8QjzQBcQjM6ewg252cJesRVtpoeb3D0tHnpBkZvFqipmAMhcCSXdUSBrVhdblx31punD1k2pIB1vKxJtckiIAHbfArT0gFQUHQadxAAuqH-CwmuXUYdPYLZfJFiiEE9t8VRvoMSZEZ-6xvllxh6bqJToCY0ejwHHkwma4qBMzO63zx0Z8to2QRS_XCaMiykibllujq1BzxF7FYCA5GQQpUcF3T1kIjb35YRwMYBthKRjLAFyGEKj4TsRYJFgiHNl0P5pHie-3yrk0fIpSwtUqUZoHAoy2RQfLXLrIM42ZQqTiTTpMr7eRY5QhxgtmbsJyO_HUkkDKBNMTlxtrqyfhbCsYvQrgN3bQx2FERpUHignLS6IwjDzGZrtmPlOgLTOSbO-Iv-i2Xf1Yf2kYpWxXQ6ZLer5zV7opGcqavZEVCoMmhdeUheX3G5JDupWzgLtImv-QyF82MD3YHc02ymaAoxBoDyAJY2aLW9C4IeFcQwLaKjB3Vvc0Kzehw8O1gdzzBg-wFvhDZYPUifpodPPAuk8oCwHwCqJmIe7QMhxwdHLatK8rbHowcB1CQGf7wDcqLd02cNQSC9a8cw7GbRk8Ofx4ynTIaxsrXxN0PiyGH7gqTUUTnAslaa_kDskhyq0kM3qbdFIcmyaWg3kAnUWCh2p7RXPCWNvQppj7h4zrKqW0hgixsP8Vv1gAyBTGl2cghn6wQSRMdGwoqpIImn9zTH9hpoVWAtjpFOByteLXIvGWybyWX5AWIZ33AOuMBGFcqo5ARnj4UBrnoEt2LGexw5GoxKkyCo9WIaqTBSSrNyMDslZ7WDClS311Z4-FsYdbJpCLsPHRDnoEvgz2sJWztTbRgFh2tcalzYbjLH9M3ggyCMysLsYqAAew3GnoSE3JE63Dd-y2L5uxSoYm6zIktm87GB9PUjv43jmwg_dcbREDjL5DMiSrZ6vqJDxeENnXoE6Jx7APKggAy4742Ab0WvrOW5wiWvAE6jBmCMwRDJ-tQ-X6qP7pari6vhKxmVpSRSvVOjTm7P2AsJHz0NJBVwzBhaSeb02kC8SnygULyCFF36UFGT7JKNmy-TfUa5mo1_yNEC4FFOvm3b7wZRX_Ws6_vjH76fqHn9UNjSOwLpMnWeYhFTEx55UzYwKhAQCBo7YlcQOZ_xM334ZYHJNiy4742AYBAg"

    override func setUp() async throws { eraseIdentity() }
    override func tearDown() async throws { eraseIdentity() }

    private func eraseIdentity() {
        try? DeviceFactory.resetIdentity()
        for key in [OnboardingModel.confirmedKey, "barking.appearance", UITestDeliveries.Seed.key] {
            UserDefaults.standard.removeObject(forKey: key)
        }
    }

    func testReadyCreatesAConfirmedIdentityWithSam() throws {
        try UITestSeed.apply(["-BarkingUITestReset", "-BarkingUITestSeed", "ready", "-BarkingUITestSeedCard", samCardForTests])
        XCTAssertTrue(UserDefaults.standard.bool(forKey: OnboardingModel.confirmedKey))
        let device = try XCTUnwrap(DeviceFactory.openExisting(lockTimeoutMs: 1_000))
        XCTAssertEqual(try device.displayName(), "Alice")
        XCTAssertEqual(try device.contacts().map(\.alias), ["Sam"])
    }

    func testReadyWithoutCardHasNoContact() throws {
        try UITestSeed.apply(["-BarkingUITestReset", "-BarkingUITestSeed", "ready"])
        XCTAssertTrue(UserDefaults.standard.bool(forKey: OnboardingModel.confirmedKey))
        let device = try XCTUnwrap(DeviceFactory.openExisting(lockTimeoutMs: 1_000))
        XCTAssertTrue(try device.contacts().isEmpty)
    }

    func testNoSeedArgumentDoesNothing() throws {
        try UITestSeed.apply(["-BarkingUITestReset"])
        XCTAssertNil(try DeviceFactory.openExisting(lockTimeoutMs: 1_000))
    }

    func testUnknownScenarioThrows() {
        XCTAssertThrowsError(try UITestSeed.apply(["-BarkingUITestSeed", "nope"])) {
            XCTAssertEqual($0 as? UITestSeed.Error, .unknownScenario("nope"))
        }
    }

    func testDeliveriesWithoutCardThrows() {
        XCTAssertThrowsError(try UITestSeed.apply(["-BarkingUITestReset", "-BarkingUITestSeed", "deliveries"])) {
            XCTAssertEqual($0 as? UITestSeed.Error, .missingCard("deliveries"))
        }
    }

    // MARK: The deliveries scenario (spec Lot M §6.8)

    private let deliveriesArgs = ["-BarkingUITestReset", "-BarkingUITestSeed", "deliveries"]

    /// The seeded device seen through the decorator, and Sam.
    private func seededDeliveries() throws -> (device: any DeviceHandle, sam: String, ids: [Int64]) {
        let args = deliveriesArgs + ["-BarkingUITestSeedCard", samCardForTests]
        try UITestSeed.apply(args)
        let real = try XCTUnwrap(DeviceFactory.openExisting(lockTimeoutMs: 1_000))
        let device = UITestDeliveries.wrap(real, arguments: args)
        XCTAssertTrue(device is UITestDeliveries)
        let seed = try XCTUnwrap(UITestDeliveries.Seed.load())
        return (device, seed.contact, seed.ids)
    }

    func testDeliveriesForcesTheFourStatesEverywhere() throws {
        let (device, sam, ids) = try seededDeliveries()
        XCTAssertEqual(ids.count, 4)
        let sent = try device.messagesWith(contact: sam)
        XCTAssertEqual(sent.map(\.body), UITestDeliveries.bodies())
        XCTAssertEqual(sent.map { $0.delivery?.state }, [.notDelivered, .received, .onNetwork, .pending])
        let received = try XCTUnwrap(sent[1].delivery)
        XCTAssertEqual([received.devicesReceived, received.devices], [1, 2])
        XCTAssertEqual(try device.deliveriesOf(ids: ids).map { $0.delivery?.state },
                       [.notDelivered, .received, .onNetwork, .pending])
        let sheet = try XCTUnwrap(device.messageDelivery(messageId: ids[1]))
        XCTAssertEqual(sheet.devices.map(\.state), [.received, .onNetwork])
        XCTAssertEqual(sheet.relays.map(\.node), [UITestDeliveries.relay])
        XCTAssertEqual(try device.deliveryCounts(contact: sam),
                       DeliveryCounts(pending: 1, onNetwork: 1, received: 1, notDelivered: 1))
        XCTAssertEqual(try device.deliveryPage(contact: sam, state: .received, limit: 50, offset: 0).map(\.messageId),
                       [ids[1]])
        // "Pending" shows the pending one only, and the Network count is its total.
        let pending = try device.pendingPackets()
        XCTAssertEqual(pending.messages.map(\.messageId), [ids[3]])
        XCTAssertFalse(pending.sync.isEmpty)
        XCTAssertEqual(pending.packets, UInt32(pending.messages.reduce(0) { $0 + $1.packets }
                                              + pending.sync.reduce(0) { $0 + $1.packets }))
        XCTAssertEqual(try device.pendingCount(), pending.packets)
        // No network in this world: a sync says so at once.
        XCTAssertFalse(try device.sync(deadlineMs: 8_000).networkUp)
    }

    func testDeliveriesRetryShowsTheRealStateAndCancelAllKeepsTheOthers() throws {
        let (device, sam, ids) = try seededDeliveries()
        try device.retryMessage(messageId: ids[0])
        XCTAssertEqual(try device.deliveriesOf(ids: [ids[0]]).first?.delivery?.state, .pending)
        XCTAssertEqual(try device.deliveryCounts(contact: sam).notDelivered, 0)
        XCTAssertEqual(try device.pendingPackets().messages.map(\.messageId).sorted(), [ids[0], ids[3]])
        let outcome = try device.cancelAllPending()
        XCTAssertEqual(outcome.deleted, 2)
        XCTAssertEqual(try device.messagesWith(contact: sam).map(\.id), [ids[1], ids[2]])
        let left = try device.pendingPackets()
        XCTAssertTrue(left.messages.isEmpty)
        XCTAssertEqual(try device.pendingCount(), left.packets)
    }

    func testForcedReactionState() throws {
        let args = deliveriesArgs + ["-BarkingUITestSeedCard", samCardForTests,
                                     "-BarkingUITestReactionState", "notDelivered"]
        try UITestSeed.apply(args)
        let real = try XCTUnwrap(DeviceFactory.openExisting(lockTimeoutMs: 1_000))
        let device = UITestDeliveries.wrap(real, arguments: args)
        XCTAssertTrue(device is UITestDeliveries)
        let seed = try XCTUnwrap(UITestDeliveries.Seed.load())
        let (sam, ids) = (seed.contact, seed.ids)
        try device.setReactions(message: ids[1], emojis: ["❤️"])
        let sent = try device.messagesWith(contact: sam)
        let reacted = try XCTUnwrap(sent.first { $0.id == ids[1] })
        XCTAssertEqual(reacted.myReactionState, .notDelivered)
        XCTAssertNil(try XCTUnwrap(sent.first { $0.id == ids[2] }).myReactionState, "no reaction of mine, no state")
        XCTAssertEqual(try device.deliveriesOf(ids: [ids[1]]).first?.myReactionState, .notDelivered)
        XCTAssertNil(try device.deliveriesOf(ids: [ids[2]]).first?.myReactionState)
    }

    func testNoDecoratorWithoutItsArguments() throws {
        try UITestSeed.apply(["-BarkingUITestReset", "-BarkingUITestSeed", "ready", "-BarkingUITestSeedCard", samCardForTests])
        let real = try XCTUnwrap(DeviceFactory.openExisting(lockTimeoutMs: 1_000))
        XCTAssertTrue(UITestDeliveries.wrap(real, arguments: ["-BarkingUITestSeed", "ready"]) === real)
        let fake = UITestDeliveries.wrap(real, arguments: ["-BarkingUITestFakeReceived"])
        let sam = try XCTUnwrap(real.contacts().first?.fingerprint)
        XCTAssertEqual(try fake.messagesWith(contact: sam).map(\.body), ["hi from Sam"])
    }

    // MARK: The album scenario (spec partie C)

    func testAlbumSendsFivePhotosCaptionedPlageStillUploading() throws {
        try UITestSeed.apply(["-BarkingUITestReset", "-BarkingUITestSeed", "album", "-BarkingUITestSeedCard", samCardForTests])
        let device = try XCTUnwrap(DeviceFactory.openExisting(lockTimeoutMs: 1_000))
        let sam = try XCTUnwrap(device.contacts().first?.fingerprint)
        let messages = try device.messagesWith(contact: sam)
        XCTAssertEqual(messages.count, 1)
        let album = try XCTUnwrap(messages.first)
        XCTAssertTrue(album.outgoing)
        XCTAssertEqual(album.body, "Plage")
        let items = try device.attachments(messageId: album.id)
        XCTAssertEqual(items.count, 5)
        XCTAssertEqual(Set(items.map(\.phase)), [.uploading])
        XCTAssertEqual(Set(items.map(\.mime)), ["image/jpeg"])
        XCTAssertEqual([items[0].width, items[0].height], [640, 480])
        XCTAssertEqual([items[1].width, items[1].height], [480, 480])
        XCTAssertTrue(items.allSatisfy { $0.path.map { FileManager.default.fileExists(atPath: $0) } == true })
        XCTAssertEqual(AlbumPhase.of(items, preparing: false),
                       .uploading(done: 0, total: items.reduce(0) { $0 + $1.size }))
    }

    // MARK: The video scenario (spec partie D, plan Task 13, F14)

    /// Two photos and a 3 s video, captioned "Plage", sent to Sam and still
    /// uploading: a mixed album whose files stay here.
    func testVideoSendsAMixedAlbumStillUploading() async throws {
        try UITestSeed.apply(["-BarkingUITestReset", "-BarkingUITestSeed", "video", "-BarkingUITestSeedCard", samCardForTests])
        let device = try XCTUnwrap(DeviceFactory.openExisting(lockTimeoutMs: 1_000))
        let sam = try XCTUnwrap(device.contacts().first?.fingerprint)
        let album = try XCTUnwrap(device.messagesWith(contact: sam).first)
        XCTAssertEqual(album.body, "Plage")
        let items = try device.attachments(messageId: album.id)
        XCTAssertEqual(items.map(\.kind), [.photo, .photo, .video])
        XCTAssertEqual(Set(items.map(\.phase)), [.uploading])
        let video = try XCTUnwrap(items.last)
        XCTAssertEqual(video.mime, "video/mp4")
        XCTAssertEqual([video.width, video.height], [1280, 720])
        XCTAssertEqual(video.durationMs, 3000)
        XCTAssertNotNil(video.blurhash, "drawn from the poster frame's colour")
        let path = try XCTUnwrap(video.path)
        XCTAssertTrue(FileManager.default.fileExists(atPath: path))
        // Kept under the core's own name, without an extension: opened
        // by its MIME, as the app plays it.
        let asset = AVURLAsset(url: URL(fileURLWithPath: path), options: VideoPoster.options(mime: video.mime))
        let seconds = try await asset.load(.duration).seconds
        XCTAssertEqual(seconds, 3, accuracy: 0.1)
        let videoTracks = try await asset.loadTracks(withMediaType: .video)
        let audioTracks = try await asset.loadTracks(withMediaType: .audio)
        let metadata = try await asset.load(.metadata)
        XCTAssertEqual(videoTracks.count, 1)
        XCTAssertEqual(audioTracks.count, 1)
        XCTAssertTrue(metadata.isEmpty, "no metadata")
    }

    func testVideoWithoutCardThrows() {
        XCTAssertThrowsError(try UITestSeed.apply(["-BarkingUITestReset", "-BarkingUITestSeed", "video"])) {
            XCTAssertEqual($0 as? UITestSeed.Error, .missingCard("video"))
        }
    }

    // MARK: The voice scenario (spec partie E, plan Task 12, F17, F24)

    /// A 3 s voice prepared as the app prepares a recording, sent to Sam and
    /// still uploading: its file stays here, its reference carries the
    /// duration and a 32-byte waveform, and no scratch recording is left.
    func testVoiceSendsAPreparedVoiceStillUploading() async throws {
        let scratch = try FileManager.default.contentsOfDirectory(atPath: NSTemporaryDirectory())
            .filter { $0.hasSuffix(".m4a") }
        try UITestSeed.apply(["-BarkingUITestReset", "-BarkingUITestSeed", "voice", "-BarkingUITestSeedCard", samCardForTests])
        let device = try XCTUnwrap(DeviceFactory.openExisting(lockTimeoutMs: 1_000))
        let sam = try XCTUnwrap(device.contacts().first?.fingerprint)
        let messages = try device.messagesWith(contact: sam)
        XCTAssertEqual(messages.count, 1)
        let message = try XCTUnwrap(messages.first)
        XCTAssertTrue(message.outgoing)
        XCTAssertEqual(message.body, "")
        let items = try device.attachments(messageId: message.id)
        XCTAssertEqual(items.map(\.kind), [.voice])
        let voice = try XCTUnwrap(items.first)
        XCTAssertEqual(voice.phase, .uploading)
        XCTAssertEqual(voice.mime, VoiceFormat.mime)
        XCTAssertEqual(Double(try XCTUnwrap(voice.durationMs)), Double(UITestSeed.voiceDurationMs), accuracy: 100)
        XCTAssertEqual(voice.waveform?.count, 32)
        // The tone rises: its last bar is the loudest, never flat.
        XCTAssertEqual(VoiceWaveform.unpack(voice.waveform).last, 15)
        let path = try XCTUnwrap(voice.path)
        XCTAssertTrue(FileManager.default.fileExists(atPath: path))
        let tracks = try await AVURLAsset(url: URL(fileURLWithPath: path), options: VideoPoster.options(mime: voice.mime))
            .loadTracks(withMediaType: .audio)
        XCTAssertEqual(tracks.count, 1)
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: NSTemporaryDirectory())
            .filter { $0.hasSuffix(".m4a") }, scratch, "the scratch recording is left")
    }

    func testVoiceWithoutCardThrows() {
        XCTAssertThrowsError(try UITestSeed.apply(["-BarkingUITestReset", "-BarkingUITestSeed", "voice"])) {
            XCTAssertEqual($0 as? UITestSeed.Error, .missingCard("voice"))
        }
    }

    // MARK: The file scenario (spec partie F, pre-flight P11)

    /// One PDF prepared as the app prepares a picked file, its name given
    /// with a bidi override: the core cleans it at send.
    func testFileScenarioSendsOneCleanedFile() throws {
        try UITestSeed.apply(["-BarkingUITestReset", "-BarkingUITestSeed", "file", "-BarkingUITestSeedCard", samCardForTests])
        let device = try XCTUnwrap(DeviceFactory.openExisting(lockTimeoutMs: 1_000))
        let sam = try XCTUnwrap(device.contacts().first?.fingerprint)
        let messages = try device.messagesWith(contact: sam)
        XCTAssertEqual(messages.count, 1)
        let message = try XCTUnwrap(messages.first)
        XCTAssertTrue(message.outgoing)
        XCTAssertEqual(message.body, "")
        let items = try device.attachments(messageId: message.id)
        XCTAssertEqual(items.map(\.kind), [.file])
        let file = try XCTUnwrap(items.first)
        XCTAssertEqual(file.fileName, "Rapport annuel 2026.pdf")
        XCTAssertEqual(file.fileName, UITestFiles.name)
        XCTAssertEqual(file.mime, "application/pdf")
        XCTAssertEqual(file.phase, .uploading)
        let path = try XCTUnwrap(file.path)
        XCTAssertTrue(FileManager.default.fileExists(atPath: path))
    }

    func testFileWithoutCardThrows() {
        XCTAssertThrowsError(try UITestSeed.apply(["-BarkingUITestReset", "-BarkingUITestSeed", "file"])) {
            XCTAssertEqual($0 as? UITestSeed.Error, .missingCard("file"))
        }
    }

    /// The UI tests' picked file: a one-page PDF outside the container,
    /// named as the seed's cleaned name.
    func testSamplePDFIsAPDF() throws {
        let url = try UITestFiles.samplePDF()
        XCTAssertTrue(FileManager.default.fileExists(atPath: url.path))
        XCTAssertEqual(url.lastPathComponent, UITestFiles.name)
        let container = try SharedPaths.container.standardizedFileURL.path
        XCTAssertFalse(url.standardizedFileURL.path.hasPrefix(container), "inside the app group")
        let pdf = try XCTUnwrap(CGPDFDocument(url as CFURL))
        XCTAssertEqual(pdf.numberOfPages, 1)
    }

    func testAlbumWithoutCardThrows() {
        XCTAssertThrowsError(try UITestSeed.apply(["-BarkingUITestReset", "-BarkingUITestSeed", "album"])) {
            XCTAssertEqual($0 as? UITestSeed.Error, .missingCard("album"))
        }
    }

    /// `contacts6`: Sam and five more, all of them share targets (partie G:
    /// one more than a share may go to).
    func testContacts6SeedsSixShareTargets() throws {
        try UITestSeed.apply(["-BarkingUITestReset", "-BarkingUITestSeed", "contacts6",
                              "-BarkingUITestSeedCard", samCardForTests])
        let device = try XCTUnwrap(DeviceFactory.openExisting(lockTimeoutMs: 1_000))
        XCTAssertEqual(Set(try device.contacts().compactMap(\.alias)), Set(["Sam"] + UITestSeed.moreContacts))
        XCTAssertEqual(try device.shareTargets().count, 6)
    }

    func testContacts6WithoutCardThrows() {
        XCTAssertThrowsError(try UITestSeed.apply(["-BarkingUITestReset", "-BarkingUITestSeed", "contacts6"])) {
            XCTAssertEqual($0 as? UITestSeed.Error, .missingCard("contacts6"))
        }
    }

    /// `-BarkingUITestAlbumSent`: the seeded album reads as sent, so it opens
    /// in the viewer; the real core still has it uploading.
    func testAlbumSentReadsTheUploadAsSent() throws {
        try UITestSeed.apply(["-BarkingUITestReset", "-BarkingUITestSeed", "album", "-BarkingUITestSeedCard", samCardForTests])
        let real = try XCTUnwrap(DeviceFactory.openExisting(lockTimeoutMs: 1_000))
        let device = UITestDeliveries.wrap(real, arguments: ["-BarkingUITestAlbumSent"])
        XCTAssertFalse(device === real)
        let sam = try XCTUnwrap(real.contacts().first?.fingerprint)
        let message = try XCTUnwrap(device.messagesWith(contact: sam).first)
        let items = try device.attachments(messageId: message.id)
        XCTAssertEqual(Set(items.map(\.phase)), [.sent])
        XCTAssertEqual(message.attachments.map(\.phase), items.map(\.phase))
        XCTAssertTrue(items.allSatisfy { $0.doneBytes == $0.size && $0.holders == 2 && $0.path != nil })
        XCTAssertEqual(AlbumPhase.of(items, preparing: false), .ready)
        XCTAssertEqual(Set(try real.attachments(messageId: message.id).map(\.phase)), [.uploading])
    }

    // MARK: Guards on the UI test sources

    private func uiTestSources() throws -> [(name: String, text: String)] {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("BarkingUITests")
        guard let walker = FileManager.default.enumerator(at: root, includingPropertiesForKeys: nil) else {
            throw XCTSkip("UI test sources not readable at \(root.path)")
        }
        return try walker.compactMap { $0 as? URL }.filter { $0.pathExtension == "swift" }
            .map { ($0.lastPathComponent, try String(contentsOf: $0, encoding: .utf8)) }
    }

    /// A test waits for the element the next screen shows; the only `sleep(`
    /// left is the gap between two screenshots in assertNoDotOverWelcomeText.
    func testNoSleepInUITests() throws {
        let files = try uiTestSources()
        XCTAssertTrue(files.contains { $0.name == "TourUITests.swift" }, "BarkingUITests not scanned")
        for file in files {
            var inAllowed = false
            for (i, line) in file.text.components(separatedBy: "\n").enumerated() {
                if line.contains("func assertNoDotOverWelcomeText") { inAllowed = true }
                else if inAllowed, line.hasPrefix("}") { inAllowed = false; continue }
                if !inAllowed, line.contains("sleep(") {
                    XCTFail("\(file.name):\(i + 1): sleep( outside assertNoDotOverWelcomeText")
                }
            }
        }
    }

    /// These tests cover the welcome and onboarding screens: each one still
    /// walks the screen it is about and never starts from the seed.
    func testOnboardingTestsStillOnboard() throws {
        let flow = try XCTUnwrap(try uiTestSources().first { $0.name == "FlowUITests.swift" }?.text)
        // What each body must still do (any one of the strings).
        let walks: [String: [String]] = [
            "testCreateIdentityAndConfirmPhrase": ["onboard("],
            "testFieldFooterIsReadOnce": ["Create my identity"],
            "testWelcomeDotsStayOffTheText": ["-BarkingUITestKeepAnimations"],
            "testRecoverTileSaysItsWord": ["Recover with 24 words"],
            "testLaterKeepsTheBanner": ["onboard("],
            "testAppearanceChosenOnWelcomeIsKept": ["appearance.dark"]]
        XCTAssertEqual(walks.count, 6)
        for (name, needles) in walks {
            let start = try XCTUnwrap(flow.range(of: "func \(name)()"), "\(name) not found")
            let rest = flow[start.upperBound...]
            let end = rest.range(of: "\n    }\n")?.lowerBound ?? rest.endIndex
            let body = rest[..<end]
            XCTAssertTrue(needles.contains { body.contains($0) }, "\(name) lost \(needles)")
            XCTAssertFalse(body.contains("seeded(") || body.contains("-BarkingUITestSeed"),
                           "\(name) must not use the seed")
        }
    }
}
