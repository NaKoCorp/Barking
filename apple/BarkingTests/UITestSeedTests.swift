import AVFoundation
import XCTest
@testable import Barking
@testable import BarkingKit

/// The launch seed UI tests use instead of walking the onboarding. Every
/// test ends by erasing the identity: the unit tests share one app container.
@MainActor
final class UITestSeedTests: XCTestCase {
    // Same card as BarkingUITests/Fixtures.swift (the targets share no files).
    private let samCardForTests = "barking2:swNTYW3SMYRn-w0-QqF59dYlGvQPrFKI7pXGnkx9Rs8t03ySZpbGzNgGAdIxhGf7DT5CoXn11iUa9A-sUojulcaeTH1Gzy3TfJJmFPzOuvKZFb0q3Jfx0DYs75al-if9tvko-2E_0VjzYs_8ZwIrfdSYuq_GPUjJXS1KRe-s9MGMQFj4jiRLh3T7TQlTYW0gcGhvbmWWxszYBtvVJot9VXuE3XgTLuT9E-EkD05wUZP1O9_zcy-gjGN-V9KKQsaEEX-jBpgHV8jCy3LUb7s02SO2C8bo1G9DSAb1-D5MBVIsU4L8brbjD1qNDidP8rDGNECOG2il6POxM2AGLTNOS_UrJuTVhv0fW2xFAbyRGjjX4F4wDlB9qp0Ai6iBixwzQDDVBDzLRf-pLpj2_GkFCEZ4Ex-_F3J2L1xirbqX-JqZk-o6BfEmIyLSaiQ1FN_0WZ0KIfu99rmCBQEU_M668pkVvSrcl_HQNizvlqX6J_22-Sj7YT_RWPNiz_xnAit91Ji6r8Y9SMldLUpF76z0wYxAWPiOJEuHdPtN_qyd9gbRjkpbY7fd2F5Xpbkgk91SCepRsnfUjwBONBDeFT5RJrbFqPEOoAl_KimZR0bAsjVb5DAUzJXeRZQpUVXhgbPvSXxjBByk8B2zmEdN-HntR0vWzFzTCMujEJ2GKh2VHJ2ZcrznsIhAhTJL5HVQzAlMGhvftWiY5cnqRTPj4gFM4iufyZHAdHIt5MDFtpNTmoVsErDmcqaFWRTN952LCysaV3kUGmLs4sfQ4EpZNaP6-nnPS83Fwy0ysD9EawXPCq1VNrKqB2l1Npz9fBo26MPb16csRbkOtsWHgExK5Y4KdcsSu1VTbEvoAccYCDT1QCu804_N9KMTsCnAFIG_xb3TzBXqNDK3ygkg21r7G1lrJ72KdxBDl5AUMIOEa2mbJaqeAMqDCCeXkYLaCSNQJlqKaswzGZ5CIczV1i2XGmFS0yMG6TPAUV15hXm-l7xAhZM8kXUxKbtY8ktqgXM3EmL8cnDdC0VUMASBKlg2AjVU5VYnwWBGohOTgKAT4M-SI3oz4EPIoaVZJZ2VZ4NWa2S-NM0xMLN1LEoiIgrdCGlfla8LYxbBmKkNq7UnVUaqS1GtYkmTRTyI9X1DRAOYYnHh3JthO7cU52GTB2Gl6HZhCwHetHVhqLYjElfBcLKlcFn_F2QECZDIAJtrzLiGkEnPazSpYDSb1jFxSp2ZI6WFBYKeG5Um66PyS1pgLJsUhIfxbIBtyGod5AX90XrzdZQn9LkDxw3WC0wy_IA5A1wvPHyC9SqbmTincM3am3nteR8xc4r9s3Tj5z8yQkD0yXzfuQ5c5LEJ8SDhxc0E5i-spUdZ65sCCDLhjHRp2RB9uKcSdsNk6bToWSAX67yBoGVZ0RzVpyJKAoO5sigeU8yHeQJLBwVFJpH7ArFMt1UKg7tiNMFWuJz2qY7lKp13S0ZruVgKLJt0lysciCp4oxedIV53IrwcW36cCHX79s762FRZ5jI3AohPwCi88L87dilf915-EQr3NQYCcpgk4Q1_s61Q1ayPgjX5J2fTu0-bt67kJCTZdZgOY558OIn1xQCnAwbs2Eq_2RpA0xKs0nV0eM3_S1zFURe5-3eFdsfpcKS8y7WrS6H48SGL5lhDdhm1VQ_r0Zr1XB8kKFup42wnVSHWqpsfO7e-xVbJJbGyoK8hWIogeF_Ol52cAnPTZGQqhQ5UChuhYpPbA7zT80MspyO7FTCfIFdR6lI025XoIHdaZ3SQaatZ83fKkibXBHgkMHleI0nvZcfUSHVmsqb8WiPK8ojJGkCqc0u7KDaRecVzfBgl4rS--HfDRh_I-SFXJU-c2SgNEmOSshgO1jHVCo-hxCaYco7L2Hj01wwyNcWtMTK0ksNhpVb3Ex80UoMf6QTXQGuEyCDj9oc_slw6qXO5pDqRVARg1HE7IM7EFcA6cLpSikDwODLdBDUB4jjHnIu53GmIFJ18pGRPuk19hqZIEAIuUHKBS03QZiNMUo5ElRiseaFGWsKhSMKMGDg3VJYqqojmKxgVUUR2dqSfcwVLpUyPu1ZlCywzsAj0kRHLSkTio3xtg2V3eVYLiWQuBriUGECV2F3C0T965IQtUCM0KUcdE7oFTm8UgEX96L6QH_M5Ugd3jNrZNRXN6uocIpCjfbat3QAAkerEEfbmkcNxVYs9mHxQtWjGHT1vP_64nxC8DLOil5doTAx-Ag1kD6dJdqU_I0gkfrT2GeTKuYMdJbwEafgJAJbGzNgG0ll4AO9Med5Yb5wgxJbdyzz7RJ5qzNKoVkj-BPw3XIZmzxEd4FsGcd5WMh2tDagzBJnK166l2Q3MAT8L97Y3D81eLmnTwnv8SNrpQphe_iFJ20z8rw2p02rDengqQWMWKFmZ_NWSukjJlXk6A0dy95PH1bS4UE5YnwlojUJ9fwMA"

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
