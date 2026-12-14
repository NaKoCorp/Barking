import XCTest
@testable import Barking
@testable import BarkingKit

@MainActor
final class ConversationModelTests: XCTestCase {
    func make(_ d: FakeDevice) -> ConversationModel {
        d.contactList = [Contact(fingerprint: "b", alias: "bob", displayName: "Bob", verified: false, inviteLine: .none)]
        return ConversationModel(contact: "b", core: CoreService(device: d, runner: DirectRunner()))
    }

    func testDoubleSendSendsOnce() async {
        let d = FakeDevice()
        d.syncDelay = 0.1
        let m = make(d)
        m.draft = "hello"
        async let a: Void = m.send()
        async let b: Void = m.send()
        _ = await (a, b)
        XCTAssertEqual(d.sent.count, 1)
        XCTAssertEqual(m.draft, "")
    }

    /// A send waits on the core lock while a sync holds it: the bubble shows
    /// at once, Pending, and the core's row takes its place.
    func testSentTextShowsAtOnce() async throws {
        let d = FakeDevice()
        d.syncDelay = 0.5
        let m = make(d)
        await m.onAppear()
        m.draft = "hello"
        let send = Task { await m.send() }
        for _ in 0..<50 where m.items.isEmpty { try await Task.sleep(for: .milliseconds(5)) }
        XCTAssertTrue(d.sent.isEmpty, "the core has not sealed it yet")
        XCTAssertEqual(m.items.map(\.text), ["hello"])
        XCTAssertEqual(m.items.first?.state, .pending)
        await m.handle(.messages(contact: "b"))
        XCTAssertEqual(m.items.map(\.text), ["hello"], "a reload meanwhile keeps it")
        d.messageList = ["b": [Message(id: 5, outgoing: true, body: "hello", at: 1, delivery: .state(.pending))]]
        await send.value
        XCTAssertEqual(m.items.map(\.id), [5], "the core's row replaces the shown one")
    }

    /// The core writes the row and publishes `.messages` before the send
    /// returns: the reload then must not show the row and the local bubble
    /// both. An older message with the same text does not count.
    func testReloadDuringSendShowsTheCoreRowOnce() async throws {
        let d = FakeDevice()
        d.messageList = ["b": [Message(id: 3, outgoing: true, body: "hello", at: 1, delivery: .state(.received))]]
        d.syncDelay = 0.5
        let m = make(d)
        await m.onAppear()
        m.draft = "hello"
        let send = Task { await m.send() }
        for _ in 0..<50 where m.items.count < 2 { try await Task.sleep(for: .milliseconds(5)) }
        await m.handle(.messages(contact: "b"))
        XCTAssertEqual(m.items.count, 2, "the old message, then the local bubble")
        XCTAssertEqual(m.items.last?.local, true)
        d.messageList["b"]?.append(Message(id: 5, outgoing: true, body: "hello", at: 2, delivery: .state(.pending)))
        await m.handle(.messages(contact: "b"))
        XCTAssertEqual(m.items.map(\.id), [3, 5], "the core's row, not a second bubble")
        await send.value
        XCTAssertEqual(m.items.map(\.id), [3, 5])
    }

    /// An album handed to the sender shows at once as a local row at its
    /// final size, in "Preparing"; once the core has it, the row leaves and
    /// the messages are read again (Review Focus 3).
    func testSenderAlbumShowsThenReloads() async {
        let d = FakeDevice()
        let preparations = FakePreparations(held: true)
        let core = CoreService(device: d, runner: DirectRunner())
        let sender = AttachmentSender(core: core, preparePhoto: preparations.prepare, background: { _, _ in {} })
        d.contactList = [Contact(fingerprint: "b", alias: "bob", displayName: "Bob", verified: false, inviteLine: .none)]
        let m = ConversationModel(contact: "b", core: core, sender: sender)
        await m.onAppear()
        let id = UUID()
        sender.enqueue(.file(URL(fileURLWithPath: "/tmp/a.jpg")), id: id, size: CGSize(width: 4000, height: 3000))
        sender.send(PendingAlbum(id: UUID(), contact: "b",
                                 items: [PreviewItem(id: id, kind: .photo, size: CGSize(width: 4000, height: 3000), source: nil,
                                                     state: .preparing(progress: nil))],
                                 caption: "Plage", replyTo: nil, ttlSecs: nil))
        await poll { m.items.contains { $0.preparing != nil } }
        let row = m.items.first { $0.preparing != nil }
        XCTAssertEqual(row?.preparing?.map(\.width), [4000])
        XCTAssertEqual(row?.preparing?.map(\.height), [3000])
        XCTAssertEqual(row?.phase, .preparing(progress: nil))
        XCTAssertEqual(row?.text, "Plage")
        XCTAssertEqual(row?.local, true)
        d.messageList = ["b": [Message(id: 9, outgoing: true, body: "Plage", at: 1, delivery: .state(.pending))]]
        preparations.releaseAll()
        await sender.settle()
        await poll { m.items.map(\.id) == [9] }
        XCTAssertEqual(m.items.map(\.id), [9], "the core's row, read again, replaces the local one")
    }

    /// My file being prepared shows as a local row with its name and size
    /// from its peek; once prepared, from its copy.
    func testLocalFileItem() async throws {
        let d = FakeDevice()
        let files = FakeFiles(held: true, name: "Rapport final.pdf", bytes: 2_411_000)
        let core = CoreService(device: d, runner: DirectRunner())
        let sender = AttachmentSender(core: core, preparePhoto: FakePreparations().prepare,
                                      prepareFile: files.prepare, isActive: FakeActive().read,
                                      background: { _, _ in {} }, continued: ContinuedCompression(submit: { _, _, _ in }))
        d.contactList = [Contact(fingerprint: "b", alias: "bob", displayName: "Bob", verified: false, inviteLine: .none)]
        let m = ConversationModel(contact: "b", core: core, sender: sender)
        await m.onAppear()
        let preview = SendPreviewModel(sender: sender, peek: { _ in FilePeek(name: "Rapport.pdf", bytes: 2_411_725) })
        preview.add(document: URL(fileURLWithPath: "/tmp/Rapport.pdf"))
        XCTAssertTrue(m.sendAlbum(preview))
        await poll { m.items.contains { $0.preparing != nil } }
        let item = try XCTUnwrap(m.items.first { $0.preparing != nil }?.preparing?.first)
        XCTAssertEqual(item.kind, .file)
        XCTAssertEqual(item.fileName, "Rapport.pdf")
        XCTAssertEqual(item.bytes, 2_411_725)
        XCTAssertEqual(item.width, 0)
        XCTAssertNil(item.blurhash)

        let ready = PreviewItem(id: UUID(), kind: .file, size: .zero, source: nil,
                                state: .ready(.file(PreparedFile(url: URL(fileURLWithPath: "/tmp/x"),
                                                                 fileName: "Rapport final.pdf",
                                                                 mime: "application/pdf", bytes: 2_411_000))),
                                file: FilePeek(name: "Rapport.pdf", bytes: 2_411_725))
        let local = ConversationModel.localItem(ready)
        XCTAssertEqual(local.fileName, "Rapport final.pdf")
        XCTAssertEqual(local.bytes, 2_411_000)
        XCTAssertNil(ConversationModel.localItem(PreviewItem(id: UUID(), kind: .photo, size: .zero, source: nil,
                                                             state: .preparing(progress: nil))).fileName)
        files.release()
        await sender.settle()
        XCTAssertEqual(d.attachmentSends.first?.items.first?.kind, .file)
    }

    /// My album with a video compressing at 40 % and a photo: its local row
    /// is "Preparing" at 40 %, its cells the video then the photo at their
    /// probed sizes. Cancelling it drops it from the sender: the row goes,
    /// and the core is never asked.
    func testLocalVideoAlbumShowsProgressAndCancels() async {
        let d = FakeDevice()
        let preparations = FakePreparations(held: true)
        let videos = FakeVideos(held: true)
        videos.durationMs = 20_000
        videos.progress = [0.4]
        let core = CoreService(device: d, runner: DirectRunner())
        let sender = AttachmentSender(core: core, preparePhoto: preparations.prepare, probeVideo: videos.probe,
                                      prepareVideo: videos.prepare, isActive: FakeActive().read,
                                      background: { _, _ in {} }, continued: ContinuedCompression(submit: { _, _, _ in }))
        d.contactList = [Contact(fingerprint: "b", alias: "bob", displayName: "Bob", verified: false, inviteLine: .none)]
        let m = ConversationModel(contact: "b", core: core, sender: sender)
        await m.onAppear()
        let movie = UUID()
        let photo = UUID()
        sender.enqueue(FakeVideos.movie("clip"), id: movie, size: CGSize(width: 1920, height: 1080))
        sender.enqueue(.file(URL(fileURLWithPath: "/tmp/a.jpg")), id: photo, size: CGSize(width: 4000, height: 3000))
        sender.send(PendingAlbum(id: UUID(), contact: "b",
                                 items: [PreviewItem(id: movie, kind: .video, size: CGSize(width: 1920, height: 1080),
                                                     source: nil, state: .preparing(progress: 0)),
                                         PreviewItem(id: photo, kind: .photo, size: CGSize(width: 4000, height: 3000),
                                                     source: nil, state: .preparing(progress: nil))],
                                 caption: "", replyTo: nil, ttlSecs: nil))
        await poll { m.items.first?.phase == .preparing(progress: 0.4) }
        let row = m.items.first { $0.preparing != nil }
        XCTAssertEqual(row?.phase, .preparing(progress: 0.4))
        XCTAssertEqual(row?.preparing?.map(\.kind), [.video, .photo])
        XCTAssertEqual(row?.preparing?.map(\.width), [1280, 4000], "the video at its probed size")
        XCTAssertEqual(row?.preparing?.map(\.height), [720, 3000])
        XCTAssertEqual(row?.preparing?.first?.durationMs, 20_000)
        XCTAssertEqual(row?.preparing?.first?.estimatedBytes, 500_000, "the probe's estimate")
        XCTAssertNil(row?.preparing?.last?.estimatedBytes, "a photo has none")
        XCTAssertEqual(row?.preparing?.first?.blurhash, "LEHV6nWB2yk8pyo0adR*.7kCMdnj")
        XCTAssertNil(row?.preparing?.last?.progress)
        guard let local = row?.id else { return XCTFail("no local row") }
        await m.cancelTransfer(local)
        await poll { m.items.isEmpty }
        XCTAssertTrue(m.items.isEmpty, "the row goes")
        XCTAssertTrue(sender.pending(for: "b").isEmpty)
        XCTAssertTrue(d.attachmentCalls.isEmpty, "nothing was in the core")
        XCTAssertTrue(d.attachmentSends.isEmpty)
        videos.releaseAll()
        preparations.releaseAll()
        await sender.settle()
    }

    /// My album the core took keeps its bubble while the core's row is
    /// read, and that row then takes the bubble's place and identity: no
    /// gap, no jump (final review M5).
    func testAlbumHandOverKeepsItsPlace() async {
        let d = FakeDevice()
        let preparations = FakePreparations(held: true)
        let core = CoreService(device: d, runner: DirectRunner())
        let sender = AttachmentSender(core: core, preparePhoto: preparations.prepare, background: { _, _ in {} })
        d.contactList = [Contact(fingerprint: "b", alias: "bob", displayName: "Bob", verified: false, inviteLine: .none)]
        let m = ConversationModel(contact: "b", core: core, sender: sender)
        await m.onAppear()
        let picked = UUID()
        sender.enqueue(.file(URL(fileURLWithPath: "/tmp/h.jpg")), id: picked, size: CGSize(width: 400, height: 300))
        sender.send(PendingAlbum(id: UUID(), contact: "b",
                                 items: [PreviewItem(id: picked, kind: .photo, size: CGSize(width: 400, height: 300), source: nil,
                                                     state: .preparing(progress: nil))],
                                 caption: "Plage", replyTo: nil, ttlSecs: nil))
        await poll { m.items.contains { $0.preparing != nil } }
        guard let local = m.items.first(where: { $0.preparing != nil })?.id else { return XCTFail("no local row") }
        d.holdMessages = true
        preparations.releaseAll()
        await sender.settle()
        await poll { d.messagesHeld >= 1 }
        XCTAssertEqual(d.messagesHeld, 1, "the hand-over reads the messages")
        XCTAssertEqual(m.items.map(\.id), [local], "the bubble stays while the core's row is read")
        d.messageList = ["b": [Message(id: 1001, outgoing: true, body: "Plage", at: 1,
                                       attachments: [photo(.uploading, size: 100, done: 10)])]]
        d.holdMessages = false
        await poll { m.items.map(\.id) == [1001] }
        XCTAssertEqual(m.items.map(\.id), [1001], "the core's row replaces it")
        XCTAssertEqual(m.items.first?.rowKey, local, "in the bubble's place")
        await m.reload()
        XCTAssertEqual(m.items.first?.rowKey, local, "and keeps it")
    }

    /// Once every item is prepared the album is handed to the core, which
    /// may wait on its lock: from then on it can no longer be cancelled, so
    /// its row offers no Cancel (its compression's ring is gone too), and
    /// a cancel then changes nothing.
    func testHandOffOffersNoCancel() async {
        let d = FakeDevice()
        let videos = FakeVideos(held: true)
        videos.durationMs = 20_000
        let core = CoreService(device: d, runner: DirectRunner())
        let sender = AttachmentSender(core: core, preparePhoto: FakePreparations().prepare, probeVideo: videos.probe,
                                      prepareVideo: videos.prepare, isActive: FakeActive().read,
                                      background: { _, _ in {} }, continued: ContinuedCompression(submit: { _, _, _ in }))
        d.contactList = [Contact(fingerprint: "b", alias: "bob", displayName: "Bob", verified: false, inviteLine: .none)]
        let m = ConversationModel(contact: "b", core: core, sender: sender)
        await m.onAppear()
        let movie = UUID()
        sender.enqueue(FakeVideos.movie("clip"), id: movie, size: CGSize(width: 1920, height: 1080))
        sender.send(PendingAlbum(id: UUID(), contact: "b",
                                 items: [PreviewItem(id: movie, kind: .video, size: CGSize(width: 1920, height: 1080),
                                                     source: nil, state: .preparing(progress: 0))],
                                 caption: "", replyTo: nil, ttlSecs: nil))
        await poll { m.items.first?.phase == .preparing(progress: 0) }
        XCTAssertEqual(m.items.first.flatMap(\.phase).map { AlbumBubble.actions($0, askOutcome: nil) }, [.cancel],
                       "compressing: it can be cancelled")
        d.holdSends = true
        videos.releaseAll()
        await poll { d.sendsHeld >= 1 }
        await poll { m.items.first?.phase == .preparing(progress: nil) }
        let row = m.items.first
        XCTAssertEqual(row?.phase, .preparing(progress: nil), "handed to the core: no ring")
        XCTAssertEqual(row.flatMap(\.phase).map { AlbumBubble.actions($0, askOutcome: nil) }, [], "no Cancel")
        if let local = row?.id { await m.cancelTransfer(local) }
        // The core took it; its row is read: the local row stays meanwhile,
        // still without a Cancel.
        d.holdMessages = true
        d.holdSends = false
        await sender.settle()
        XCTAssertEqual(d.attachmentSends.count, 1, "the album went")
        await poll { d.messagesHeld >= 1 }
        XCTAssertEqual(m.items.map(\.id), [row?.id], "the local row stays while the core's is read")
        XCTAssertEqual(m.items.first?.phase, .preparing(progress: nil), "still nothing to cancel")
        d.holdMessages = false
    }

    /// The core's row keeps the local row's view (same `rowKey`), so its
    /// bubble never appears again: it is on screen as the local row was,
    /// and the ticks keep moving its progress.
    func testAlbumHandedOverOnScreenKeepsMoving() async {
        let d = FakeDevice()
        let preparations = FakePreparations(held: true)
        let core = CoreService(device: d, runner: DirectRunner())
        let sender = AttachmentSender(core: core, preparePhoto: preparations.prepare, background: { _, _ in {} })
        d.contactList = [Contact(fingerprint: "b", alias: "bob", displayName: "Bob", verified: false, inviteLine: .none)]
        let m = ConversationModel(contact: "b", core: core, sender: sender)
        await m.onAppear()
        let picked = UUID()
        sender.enqueue(.file(URL(fileURLWithPath: "/tmp/h.jpg")), id: picked, size: CGSize(width: 400, height: 300))
        sender.send(PendingAlbum(id: UUID(), contact: "b",
                                 items: [PreviewItem(id: picked, kind: .photo, size: CGSize(width: 400, height: 300), source: nil,
                                                     state: .preparing(progress: nil))],
                                 caption: "Plage", replyTo: nil, ttlSecs: nil))
        await poll { m.items.contains { $0.preparing != nil } }
        guard let local = m.items.first(where: { $0.preparing != nil })?.id else { return XCTFail("no local row") }
        m.bubbleAppeared(local)
        d.messageList = ["b": [Message(id: 1001, outgoing: true, body: "Plage", at: 1,
                                       attachments: [photo(.uploading, size: 100, done: 10)])]]
        preparations.releaseAll()
        await sender.settle()
        await poll { m.items.map(\.id) == [1001] }
        XCTAssertEqual(m.items.first?.rowKey, local)
        d.attachmentList[1001] = [photo(.uploading, size: 100, done: 60)]
        await m.handle(.transfers)
        XCTAssertEqual(m.items.first?.attachments.first?.doneBytes, 60, "the tick reads the handed-over album")
    }

    /// An album none of whose photos could be prepared is said in the banner.
    func testSenderFailureIsSaid() async {
        let d = FakeDevice()
        let preparations = FakePreparations()
        preparations.failing = ["a.jpg"]
        let core = CoreService(device: d, runner: DirectRunner())
        let sender = AttachmentSender(core: core, preparePhoto: preparations.prepare, background: { _, _ in {} })
        let m = ConversationModel(contact: "b", core: core, sender: sender)
        await m.onAppear()
        let id = UUID()
        sender.enqueue(.file(URL(fileURLWithPath: "/tmp/a.jpg")), id: id, size: .zero)
        sender.send(PendingAlbum(id: UUID(), contact: "b",
                                 items: [PreviewItem(id: id, kind: .photo, size: .zero, source: nil,
                                                     state: .preparing(progress: nil))],
                                 caption: "", replyTo: nil, ttlSecs: nil))
        await sender.settle()
        await poll { m.notice != nil }
        XCTAssertEqual(m.notice, .notPrepared(.unreadable(.photo)))
        XCTAssertNil(sender.failure(for: "b"), "said once")
    }

    /// The camera's movie that could not be copied is said, never taken for
    /// a cancel (C-D-T6).
    func testCameraVideoNotKeptIsSaid() {
        let m = ConversationModel(contact: "b", core: CoreService(device: FakeDevice(), runner: DirectRunner()))
        m.cameraVideoNotKept()
        XCTAssertEqual(m.notice, .notPrepared(.unreadable(.video)))
        XCTAssertEqual(m.notice?.text(bundle: .strings(for: Locale(identifier: "fr")), locale: Locale(identifier: "fr")),
                       "Impossible de préparer cette vidéo")
    }

    /// A model the view builds and throws away (each `ConversationView.init`)
    /// takes nothing from the sender: the failure waits for the
    /// conversation on screen, which says it once (final review M6).
    func testOnlyTheConversationOnScreenTakesTheFailure() async {
        let d = FakeDevice()
        let preparations = FakePreparations()
        preparations.failing = ["a.jpg"]
        let core = CoreService(device: d, runner: DirectRunner())
        let sender = AttachmentSender(core: core, preparePhoto: preparations.prepare, background: { _, _ in {} })
        let id = UUID()
        sender.enqueue(.file(URL(fileURLWithPath: "/tmp/a.jpg")), id: id, size: .zero)
        sender.send(PendingAlbum(id: UUID(), contact: "b",
                                 items: [PreviewItem(id: id, kind: .photo, size: .zero, source: nil,
                                                     state: .preparing(progress: nil))],
                                 caption: "", replyTo: nil, ttlSecs: nil))
        await sender.settle()
        XCTAssertEqual(sender.failure(for: "b"), .notPrepared(.unreadable(.photo)))
        let thrownAway = ConversationModel(contact: "b", core: core, sender: sender)
        XCTAssertNil(thrownAway.notice)
        XCTAssertEqual(sender.failure(for: "b"), .notPrepared(.unreadable(.photo)), "a model never shown took the failure")
        let m = ConversationModel(contact: "b", core: core, sender: sender)
        await m.onAppear()
        XCTAssertEqual(m.notice, .notPrepared(.unreadable(.photo)))
        XCTAssertNil(sender.failure(for: "b"), "said once")
    }

    /// The reply and the delay set apply to the album, then are dropped.
    func testSendAlbumTakesReplyAndDelay() async {
        let d = FakeDevice()
        d.messageList = ["b": [Message(id: 4, outgoing: false, body: "hi", at: 1)]]
        let core = CoreService(device: d, runner: DirectRunner())
        let sender = AttachmentSender(core: core, preparePhoto: FakePreparations().prepare, background: { _, _ in {} })
        d.contactList = [Contact(fingerprint: "b", alias: "bob", displayName: "Bob", verified: false, inviteLine: .none)]
        let m = ConversationModel(contact: "b", core: core, sender: sender)
        await m.onAppear()
        m.startReply(4)
        m.ttl = 300
        let preview = SendPreviewModel(sender: sender)
        preview.add([.image(URL(fileURLWithPath: "/tmp/b.jpg"))])
        XCTAssertTrue(m.sendAlbum(preview))
        XCTAssertNil(m.replyingTo)
        XCTAssertNil(m.ttl)
        await sender.settle()
        XCTAssertEqual(d.attachmentSends.first?.replyTo, 4)
        XCTAssertEqual(d.attachmentSends.first?.ttlSecs, 300)
    }

    /// The preview sheet is a cover of the conversation: going under it and
    /// back keeps the delay and the reply chosen before, and the album takes
    /// both (final review C1).
    func testCoverKeepsDelayAndReplyForTheAlbum() async {
        let d = FakeDevice()
        d.messageList = ["b": [Message(id: 4, outgoing: false, body: "hi", at: 1)]]
        let core = CoreService(device: d, runner: DirectRunner())
        let sender = AttachmentSender(core: core, preparePhoto: FakePreparations().prepare, background: { _, _ in {} })
        d.contactList = [Contact(fingerprint: "b", alias: "bob", displayName: "Bob", verified: false, inviteLine: .none)]
        let m = ConversationModel(contact: "b", core: core, sender: sender)
        await m.onAppear()
        m.startReply(4)
        m.ttl = 3600
        m.onDisappear(underCover: true)
        XCTAssertEqual(m.ttl, 3600, "a cover is not leaving")
        XCTAssertEqual(m.replyingTo?.id, 4)
        XCTAssertTrue(m.visible, "a pick finishing under the cover still reaches the sheet")
        let preview = SendPreviewModel(sender: sender)
        preview.add([.image(URL(fileURLWithPath: "/tmp/c.jpg"))])
        XCTAssertTrue(m.sendAlbum(preview), "sent from the sheet, still under the cover")
        await m.onAppear()
        await sender.settle()
        XCTAssertEqual(d.attachmentSends.first?.ttlSecs, 3600)
        XCTAssertEqual(d.attachmentSends.first?.replyTo, 4)
    }

    /// A video playing is one of the conversation's covers (pre-flight F3):
    /// under it the delay and the change subscription stay, so an ephemeral
    /// erased meanwhile still leaves (closing its player), and the album
    /// sent next keeps its delay.
    func testPlayerKeepsDelayAndChanges() async throws {
        let d = FakeDevice()
        d.messageList = ["b": [Message(id: 4, outgoing: false, body: "hi", at: 1)]]
        d.contactList = [Contact(fingerprint: "b", alias: "bob", displayName: "Bob", verified: false, inviteLine: .none)]
        let core = CoreService(device: d, runner: DirectRunner())
        let sender = AttachmentSender(core: core, preparePhoto: FakePreparations().prepare, background: { _, _ in {} })
        let m = ConversationModel(contact: "b", core: core, sender: sender)
        await m.onAppear()
        await m.observeChanges()
        m.ttl = 300
        m.onDisappear(underCover: ConversationView.presentsCover(preview: false, viewing: false, capturing: false,
                                                                 playing: true, opening: false))
        XCTAssertEqual(m.ttl, 300, "the player is not leaving")
        d.messageList = ["b": []]
        try await core.cancelAttachment(4, index: 0, contact: "b")
        await poll { m.items.isEmpty }
        XCTAssertTrue(m.items.isEmpty, "the erasure reached the conversation under its player")
        await m.onAppear()
        let preview = SendPreviewModel(sender: sender)
        preview.add([.image(URL(fileURLWithPath: "/tmp/p.jpg"))])
        XCTAssertTrue(m.sendAlbum(preview))
        await sender.settle()
        XCTAssertEqual(d.attachmentSends.first?.ttlSecs, 300)
    }

    /// Back from the viewer, the delay is still set for the next text; the
    /// conversation really left drops it.
    func testCoverKeepsTheDelayLeavingDropsIt() async {
        let d = FakeDevice()
        let m = make(d)
        await m.onAppear()
        m.ttl = 300
        m.onDisappear(underCover: true)
        await m.onAppear()
        XCTAssertEqual(m.ttl, 300)
        m.onDisappear()
        XCTAssertNil(m.ttl)
        XCTAssertFalse(m.visible)
    }

    /// Under a cover the conversation still follows the core: a message
    /// deleted elsewhere leaves (final review C1, I2); once left, nothing.
    func testChangesAreReadUnderACoverNotOnceLeft() async throws {
        let d = FakeDevice()
        d.messageList = ["b": [Message(id: 4, outgoing: false, body: "hi", at: 1)]]
        d.contactList = [Contact(fingerprint: "b", alias: "bob", displayName: "Bob", verified: false, inviteLine: .none)]
        let core = CoreService(device: d, runner: DirectRunner())
        let m = ConversationModel(contact: "b", core: core)
        await m.onAppear()
        await m.observeChanges()
        m.onDisappear(underCover: true)
        d.messageList = ["b": []]
        try await core.cancelAttachment(4, index: 0, contact: "b")
        await poll { m.items.isEmpty }
        XCTAssertTrue(m.items.isEmpty, "the deletion reached the conversation under its cover")
        m.onDisappear()
        let reads = d.messagesCalls
        try await core.cancelAttachment(4, index: 0, contact: "b")
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertEqual(d.messagesCalls, reads, "a conversation left reads nothing")
    }

    func testFailedSendTakesItsBubbleBack() async {
        let d = FakeDevice()
        d.sendError = BarkingError.Locked
        let m = make(d)
        await m.onAppear()
        m.draft = "hello"
        await m.send()
        XCTAssertTrue(m.items.isEmpty)
        XCTAssertEqual(m.draft, "hello")
        XCTAssertNotNil(m.sendError)
    }

    /// A card too old is said where the send failed, with the text kept.
    func testStaleCardSendSaysSoAndKeepsTheDraft() async {
        let d = FakeDevice()
        d.sendError = BarkingError.StaleCard
        let m = make(d)
        await m.onAppear()
        m.draft = "hello"
        await m.send()
        XCTAssertEqual(m.draft, "hello")
        XCTAssertEqual(m.sendError, ConversationModel.staleCardText)
    }

    func testStaleCardRetrySaysSo() async {
        let d = FakeDevice()
        d.messageList = ["b": [sent(7, .notDelivered)]]
        let m = make(d)
        await m.onAppear()
        d.retryError = BarkingError.StaleCard
        d.deliveryUpdates[7] = update(7, .notDelivered)
        await m.retry(7)
        XCTAssertEqual(m.notice, .staleCard)
        XCTAssertEqual(m.notice?.text(), "This card is too old. Ask for a new one.")
    }

    func testDraftLoadedOnAppear() async {
        let d = FakeDevice()
        d.drafts = ["b": "hello"]
        let m = make(d)
        await m.onAppear()
        XCTAssertEqual(m.draft, "hello")
    }

    func testSaveDraftStoresTheDraft() async {
        let d = FakeDevice()
        let m = make(d)
        await m.onAppear()
        m.draft = "x"
        await m.saveDraft()
        XCTAssertEqual(d.drafts["b"], "x")
    }

    func testDraftClearedOnlyAfterSuccessfulSend() async {
        let d = FakeDevice()
        d.drafts = ["b": "hello"]
        let m = make(d)
        await m.onAppear()
        await m.send()
        XCTAssertNil(d.drafts["b"])
        XCTAssertEqual(d.sent.count, 1)
    }

    func testFailedSendKeepsStoredDraft() async {
        let d = FakeDevice()
        d.drafts = ["b": "hello"]
        d.sendError = BarkingError.Locked
        let m = make(d)
        await m.onAppear()
        await m.send()
        XCTAssertEqual(d.drafts["b"], "hello")
        XCTAssertEqual(m.draft, "hello")
    }

    func testOversizeDraftIsNotSaved() async {
        let d = FakeDevice()
        d.drafts = ["b": "ok"]
        let m = make(d)
        await m.onAppear()
        m.draft = String(repeating: "a", count: 4001)
        await m.saveDraft()
        XCTAssertEqual(d.drafts["b"], "ok")
        XCTAssertNil(m.sendError)
    }

    /// The send empties the field: a save then must not erase the stored draft.
    func testSaveDraftDuringASendKeepsTheStoredDraft() async throws {
        let d = FakeDevice()
        d.drafts = ["b": "hello"]
        d.syncDelay = 0.3
        let m = make(d)
        await m.onAppear()
        let send = Task { await m.send() }
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(m.draft, "")
        await m.saveDraft()
        XCTAssertEqual(d.drafts["b"], "hello")
        await send.value
        XCTAssertNil(d.drafts["b"])
    }

    func testUnchangedDraftIsNotRewritten() async {
        let d = FakeDevice()
        d.drafts = ["b": "hello"]
        let m = make(d)
        await m.onAppear()
        await m.saveDraft()
        XCTAssertEqual(d.setDraftCalls, 0, "right after a load")
        m.draft = "x"
        await m.saveDraft()
        await m.saveDraft()
        XCTAssertEqual(d.setDraftCalls, 1)
    }

    func testFailedSaveIsRetriedAndSaysNothing() async {
        let d = FakeDevice()
        d.setDraftError = BarkingError.Locked
        let m = make(d)
        await m.onAppear()
        m.draft = "x"
        await m.saveDraft()
        XCTAssertNil(d.drafts["b"])
        XCTAssertNil(m.sendError)
        XCTAssertNil(m.notice)
        d.setDraftError = nil
        await m.saveDraft()
        XCTAssertEqual(d.setDraftCalls, 2)
        XCTAssertEqual(d.drafts["b"], "x")
    }

    func testRemovedDeviceNeitherLoadsNorSavesDrafts() async {
        let d = FakeDevice()
        d.removedInfo = RemovedInfo(version: 1, at: 1)
        d.drafts = ["b": "hello"]
        let m = make(d)
        await m.onAppear()
        XCTAssertTrue(m.removed)
        XCTAssertEqual(m.draft, "")
        m.draft = "x"
        await m.saveDraft()
        XCTAssertEqual(d.setDraftCalls, 0)
        XCTAssertEqual(d.drafts["b"], "hello")
    }

    func testTextTypedDuringTheLoadIsNotOverwritten() async throws {
        let d = FakeDevice()
        d.drafts = ["b": "stored"]
        d.draftDelay = 0.3
        let m = make(d)
        let appear = Task { await m.onAppear() }
        try await Task.sleep(for: .milliseconds(100))
        m.draft = "typed"
        await appear.value
        XCTAssertEqual(m.draft, "typed")
    }

    /// A disappear during the send skipped its save; the failure stores the text.
    func testFailedSendStoresTheRestoredDraft() async {
        let d = FakeDevice()
        d.sendError = BarkingError.Locked
        let m = make(d)
        await m.onAppear()
        m.draft = "hello"
        await m.send()
        XCTAssertEqual(m.draft, "hello")
        XCTAssertEqual(d.drafts["b"], "hello")
    }

    func testCounterAndLimit() {
        let m = make(FakeDevice())
        m.draft = String(repeating: "a", count: 3499)
        XCTAssertFalse(m.showsCounter)
        m.draft = String(repeating: "a", count: 3500)
        XCTAssertTrue(m.showsCounter)
        m.draft = String(repeating: "a", count: 4001)
        XCTAssertFalse(m.canSend)
        m.draft = String(repeating: "😀", count: 1001) // 4 bytes each: 4004 bytes
        XCTAssertEqual(m.byteCount, 4004)
        XCTAssertFalse(m.canSend)
        m.draft = "   "
        XCTAssertFalse(m.canSend)
    }

    private func sent(_ id: Int64, at: UInt64 = 1, _ state: DeliveryState?) -> Message {
        Message(id: id, outgoing: true, body: "m\(id)", at: at, delivery: state.map { .state($0) })
    }

    private func update(_ id: Int64, _ state: DeliveryState?, removed: Bool = false) -> DeliveryUpdate {
        DeliveryUpdate(messageId: id, delivery: state.map { .state($0) }, removed: removed)
    }

    /// The sync a send starts holds the core through its network round, and
    /// a write (clearing the stored draft) waits for it. The send's own row
    /// must stand for the bubble at once, not after that round: a local
    /// bubble can be neither opened nor long-pressed.
    func testSentRowReplacesTheLocalBubbleBeforeTheSyncEnds() async {
        let d = FakeDevice()
        d.sentRowsAppear = true
        d.networkDelay = 3
        let m = make(d)
        await m.onAppear()
        m.draft = "hello"
        let start = Date()
        await m.send()
        XCTAssertLessThan(Date().timeIntervalSince(start), 1.5, "the send does not wait for the sync")
        XCTAssertEqual(m.items.last?.text, "hello")
        XCTAssertEqual(m.items.last?.local, false, "the core's row, which opens and has its menu")
        XCTAssertEqual(m.items.filter { $0.text == "hello" }.count, 1)
    }

    /// Spec Lot M §6.3: a state change patches the rows it names; only
    /// `.messages` of this contact reloads the conversation.
    func testDeliveryChangePatchesWithoutReload() async {
        let d = FakeDevice()
        d.messageList = ["b": [sent(7, .pending), sent(8, .pending), sent(9, .onNetwork),
                               Message(id: 10, outgoing: false, body: "x", at: 2)]]
        let m = make(d)
        await m.onAppear()
        let calls = d.messagesCalls
        d.deliveryUpdates[7] = update(7, .received)
        d.deliveryUpdates[8] = update(8, nil, removed: true)
        d.deliveryUpdates[9] = update(9, nil)
        await m.handle(.delivery(contact: "b", ids: [7, 8, 9]))
        XCTAssertEqual(d.messagesCalls, calls, "a state change does not reload")
        XCTAssertEqual(m.items.map(\.id), [7, 9, 10], "a removed row goes")
        XCTAssertEqual(m.items[0].state, .received)
        XCTAssertNil(m.items[1].delivery, "no summary: time only")
        XCTAssertNil(m.items[1].state)
        // Nothing for this conversation, or not about its messages: no reload.
        await m.handle(.delivery(contact: "z", ids: [7]))
        await m.handle(.network)
        await m.handle(.contacts)
        await m.handle(.messages(contact: "z"))
        XCTAssertEqual(d.messagesCalls, calls)
        XCTAssertEqual(m.items[0].state, .received)
        // A new message or a deletion here reloads whole.
        await m.handle(.messages(contact: "b"))
        XCTAssertEqual(d.messagesCalls, calls + 1)
    }

    /// A retry is the same row, patched in place: back to pending.
    func testRetryCallsTheCoreAndKeepsThePlace() async {
        let d = FakeDevice()
        d.messageList = ["b": [sent(7, .notDelivered), Message(id: 8, outgoing: false, body: "later", at: 2)]]
        let m = make(d)
        await m.onAppear()
        let calls = d.messagesCalls
        d.deliveryUpdates[7] = update(7, .pending)
        await m.retry(7)
        XCTAssertEqual(d.retried, [7])
        XCTAssertTrue(d.sent.isEmpty, "a retry is not a new message")
        XCTAssertEqual(m.items.map(\.id), [7, 8], "same row, same place")
        XCTAssertEqual(m.items[0].state, .pending)
        XCTAssertEqual(d.messagesCalls, calls, "the row is patched, not reloaded")
        XCTAssertNil(m.notice)
    }

    /// The core says it already left: the row is refreshed, nothing is said.
    func testRetryWithNothingToRetryRefreshesTheRow() async {
        let d = FakeDevice()
        d.messageList = ["b": [sent(7, .notDelivered)]]
        let m = make(d)
        await m.onAppear()
        d.retryError = BarkingError.NothingToRetry
        d.deliveryUpdates[7] = update(7, .received)
        await m.retry(7)
        XCTAssertEqual(m.items.first?.state, .received)
        XCTAssertNil(m.notice)
    }

    /// Spec §9: no device of the contact left to seal for.
    func testRetryWithoutAReachableDeviceSaysSo() async {
        let d = FakeDevice()
        d.messageList = ["b": [sent(7, .notDelivered)]]
        let m = make(d)
        var said: [String] = []
        m.announce = { said.append($0) }
        await m.onAppear()
        d.retryError = BarkingError.NoSession
        d.deliveryUpdates[7] = update(7, .notDelivered)
        await m.retry(7)
        XCTAssertEqual(m.notice, .noReachableDevice(name: "bob"))
        XCTAssertEqual(m.items.first?.state, .notDelivered)
        // The banner is said once, without moving the focus.
        XCTAssertEqual(said, ["bob has no reachable device left. The message can’t be sent again."])
    }

    /// A retry running on one row does not drop a retry on another.
    func testRetriesOfTwoRowsBothRun() async {
        let d = FakeDevice()
        d.syncDelay = 0.1
        d.messageList = ["b": [sent(7, .notDelivered), sent(8, .notDelivered)]]
        let m = make(d)
        await m.onAppear()
        async let a: Void = m.retry(7)
        async let b: Void = m.retry(8)
        async let again: Void = m.retry(7)
        _ = await (a, b, again)
        XCTAssertEqual(d.retried.sorted(), [7, 8])
    }

    /// Spec §6.7: the bubble goes at once; the banner says what really happened.
    func testDeleteRemovesTheBubbleAndSaysWhatHappened() async {
        let d = FakeDevice()
        d.messageList = ["b": [sent(7, .pending), sent(8, .pending)]]
        let m = make(d)
        await m.onAppear()
        d.deleteResult = DeleteOutcome(deleted: 1, cancelled: 0, partlyCancelled: 0, alreadyLeft: 1,
                                       stillReceiving: ["bob"], ownCopiesKept: false, devicesLeft: 0, devicesTotal: 0, changes: [])
        let outcome = await m.delete(7)
        XCTAssertEqual(outcome?.alreadyLeft, 1)
        XCTAssertEqual(d.deleted, [[7]])
        XCTAssertEqual(m.items.map(\.id), [8])
        XCTAssertEqual(m.notice, .deleted(.alreadyLeft(name: "bob")))
        XCTAssertEqual(m.notice?.text(), "It had already left: bob will still receive it.")
        // Cancelled: nothing to say.
        d.deleteResult = DeleteOutcome(deleted: 1, cancelled: 1, partlyCancelled: 0, alreadyLeft: 0,
                                       stillReceiving: [], ownCopiesKept: false, devicesLeft: 0, devicesTotal: 0, changes: [])
        _ = await m.delete(8)
        XCTAssertTrue(m.items.isEmpty)
        XCTAssertNil(m.notice)
    }

    /// Spec §6.7 "Une partie était déjà partie : Alice le recevra sur 1 de
    /// ses 2 appareils": the counts come from the core's deletion, read in
    /// its transaction; a bubble shown Pending has no device left.
    func testPartlyLeftCountsComeFromTheOutcome() async {
        let d = FakeDevice()
        let two = Delivery(state: .pending, sealedAt: 1, depositedAt: nil, receivedAt: nil, expiredAt: nil,
                           devices: 2, devicesReceived: 0, devicesLeft: 0, devicesPending: 2)
        d.messageList = ["b": [Message(id: 7, outgoing: true, body: "m7", at: 1, delivery: two)]]
        let m = make(d)
        await m.onAppear()
        d.deleteResult = DeleteOutcome(deleted: 1, cancelled: 0, partlyCancelled: 1, alreadyLeft: 0,
                                       stillReceiving: ["bob"], ownCopiesKept: false, devicesLeft: 1, devicesTotal: 2,
                                       changes: [])
        _ = await m.delete(7)
        XCTAssertEqual(m.notice, .deleted(.partlyLeft(name: "bob", left: 1, total: 2)))
    }

    /// Spec "Suppression sur tous mes appareils": the long-press confirmation
    /// counts my linked devices for its title, whatever the message; and a
    /// deletion made in the sheet shows its banner here (§6.7).
    func testConfirmationKnowsMyDevicesAndTheSheetsBanner() async {
        let d = FakeDevice()
        d.messageList = ["b": [sent(7, .onNetwork), Message(id: 8, outgoing: false, body: "x", at: 2)]]
        let m = make(d)
        await m.onAppear()
        let alone = await m.otherDevices()
        XCTAssertEqual(alone, 0)
        d.devicesList = [MyDeviceInfo(id: "aa", name: "iPhone", issuedAt: 1, thisDevice: true, admin: true),
                         MyDeviceInfo(id: "bb", name: "iPad", issuedAt: 1, thisDevice: false, admin: false)]
        let linked = await m.otherDevices()
        XCTAssertEqual(linked, 1, "the deletion goes to my linked devices")

        m.showDeleted(.alreadyLeft(name: "bob"))
        XCTAssertEqual(m.notice, .deleted(.alreadyLeft(name: "bob")))
        m.showDeleted(nil)
        XCTAssertNil(m.notice)
    }

    func testFailedDeleteKeepsTheBubble() async {
        let d = FakeDevice()
        d.messageList = ["b": [sent(7, .pending)]]
        let m = make(d)
        await m.onAppear()
        d.deliveryError = BarkingError.Storage(detail: "full")
        let outcome = await m.delete(7)
        XCTAssertNil(outcome)
        XCTAssertEqual(m.items.map(\.id), [7])
        XCTAssertEqual(m.notice, .deleteFailed)
    }

    /// Spec §6.3: two sent messages in the same minute and the same state
    /// show the line under the last only; never at accessibility sizes.
    func testBurstShowsMetaUnderTheLastOnly() {
        let at = { (s: TimeInterval) in Date(timeIntervalSince1970: 6_000 + s) }
        let delivery = { (s: DeliveryState) in Delivery.state(s) }
        let items: [ConversationModel.Item] = [
            .init(id: 1, outgoing: true, text: "a", at: at(0), delivery: delivery(.pending)),
            .init(id: 2, outgoing: true, text: "b", at: at(10), delivery: delivery(.pending)),
            .init(id: 3, outgoing: true, text: "c", at: at(20), delivery: delivery(.onNetwork)),
            .init(id: 4, outgoing: true, text: "d", at: at(70), delivery: delivery(.onNetwork)),
            .init(id: 5, outgoing: false, text: "e", at: at(71), delivery: nil),
            .init(id: 6, outgoing: false, text: "f", at: at(72), delivery: nil),
            .init(id: 7, outgoing: true, text: "g", at: at(80), delivery: delivery(.notDelivered)),
            .init(id: 8, outgoing: true, text: "h", at: at(81), delivery: delivery(.notDelivered)),
            .init(id: 9, outgoing: true, text: "i", at: at(90), delivery: nil),
            .init(id: 10, outgoing: true, text: "j", at: at(91), delivery: nil),
        ]
        let shown = ConversationModel.metaShown(items, accessibilitySize: false)
        // 1 hides under 2 (same minute and state); 3 stays (next minute
        // differs); received messages always show their time; each not
        // delivered keeps its Retry; time-only messages burst too.
        XCTAssertEqual(shown, [2, 3, 4, 5, 6, 7, 8, 10])
        XCTAssertEqual(ConversationModel.metaShown(items, accessibilitySize: true), Set(items.map(\.id)))
    }

    /// Spec §8: a receipt of my disappearing message is announced like any
    /// other, alone or with a plain one in the same batch (the reload an
    /// ephemeral row brings must not swallow it).
    func testReceiptsOfMyEphemeralsAreAnnounced() async {
        func eph(_ id: Int64, _ state: DeliveryState) -> Message {
            Message(id: id, outgoing: true, body: "e\(id)", at: 1, delivery: .state(state),
                    ttlSecs: 300, seenAt: 1, expireAt: 301)
        }
        let d = FakeDevice()
        d.messageList = ["b": [eph(7, .onNetwork), sent(8, .onNetwork)]]
        let m = make(d)
        var said: [String] = []
        var clock = Date(timeIntervalSince1970: 1_000)
        m.announce = { said.append($0) }
        m.now = { clock }
        await m.onAppear()
        for id: Int64 in [7, 8] { m.bubbleAppeared(id) }
        d.messageList = ["b": [eph(7, .received), sent(8, .onNetwork)]]
        d.deliveryUpdates[7] = update(7, .received)
        await m.refresh([7])
        XCTAssertEqual(said.count, 1, "my ephemeral received: \(said)")
        XCTAssertEqual(m.items.first { $0.id == 7 }?.state, .received)

        clock += 10
        d.messageList = ["b": [eph(7, .received), sent(8, .received)]]
        d.deliveryUpdates[8] = update(8, .received)
        d.deliveryUpdates[7] = update(7, .received)
        await m.refresh([7, 8])
        XCTAssertEqual(said.count, 2, "the plain one of a mixed batch: \(said)")
    }

    /// Spec §8: only Received and Not delivered, only for a bubble on
    /// screen, at most one every 3 s, grouped.
    func testAnnouncementsOnlyForVisibleReceivedOrNotDelivered() async {
        let d = FakeDevice()
        d.messageList = ["b": [sent(7, .pending), sent(8, .pending), sent(9, .pending), sent(10, .onNetwork)]]
        let m = make(d)
        var said: [String] = []
        var clock = Date(timeIntervalSince1970: 1_000)
        m.announce = { said.append($0) }
        m.now = { clock }
        await m.onAppear()
        for id: Int64 in [7, 8, 10] { m.bubbleAppeared(id) }
        m.apply([update(9, .received)])
        XCTAssertEqual(said, [], "9 is off screen")
        m.apply([update(7, .onNetwork)])
        XCTAssertEqual(said, [], "only Received and Not delivered are announced")
        m.apply([update(7, .received), update(8, .received)])
        XCTAssertEqual(said, ["2 messages received by bob."], "grouped")
        m.apply([update(7, .received)])
        XCTAssertEqual(said.count, 1, "no change, nothing said")
        clock += 1
        m.bubbleDisappeared(8)
        m.apply([update(10, .notDelivered)])
        XCTAssertEqual(said.count, 1, "within 3 s of the last one: it waits")
        clock += 1
        m.flushAnnouncements()
        XCTAssertEqual(said.count, 1)
        clock += 1
        m.flushAnnouncements()
        XCTAssertEqual(said.last, "Message not delivered. Retry is in the actions.")
        clock += 10
        m.apply([update(8, .notDelivered)])
        XCTAssertEqual(said.count, 2, "8 left the screen")
        m.bubbleAppeared(8)
        m.apply([update(8, .received)])
        XCTAssertEqual(said.last, "Message received by bob.")
        m.onDisappear()
        clock += 10
        m.apply([update(7, .notDelivered)])
        XCTAssertEqual(said.count, 3, "the conversation is closed")
    }

    /// Spec §7.4 "Choix du cas", and its texts in both languages.
    func testDeleteConfirmationCaseAndText() throws {
        func d(_ s: DeliveryState, left: UInt32, pending: UInt32, devices: UInt32 = 2) -> Delivery {
            Delivery(state: s, sealedAt: 1, depositedAt: nil, receivedAt: nil, expiredAt: nil,
                     devices: devices, devicesReceived: 0, devicesLeft: left, devicesPending: pending)
        }
        XCTAssertEqual(DeleteConfirmation(outgoing: true, delivery: d(.pending, left: 0, pending: 2)), .pending)
        XCTAssertEqual(DeleteConfirmation(outgoing: true, delivery: d(.received, left: 1, pending: 1)), .mixed(left: 1, total: 2))
        XCTAssertEqual(DeleteConfirmation(outgoing: true, delivery: d(.onNetwork, left: 2, pending: 0)), .onNetwork)
        XCTAssertEqual(DeleteConfirmation(outgoing: true, delivery: d(.received, left: 2, pending: 0)), .received)
        XCTAssertEqual(DeleteConfirmation(outgoing: true, delivery: d(.notDelivered, left: 0, pending: 0)), .notDelivered)
        XCTAssertEqual(DeleteConfirmation(outgoing: false, delivery: nil), .receivedMessage)
        XCTAssertEqual(DeleteConfirmation(outgoing: true, delivery: nil), .sentElsewhere,
                       "no receipt is known for a message sent from another device")
        let path = try XCTUnwrap(Bundle.main.path(forResource: "fr", ofType: "lproj"))
        let fr = (bundle: try XCTUnwrap(Bundle(path: path)), locale: Locale(identifier: "fr"))
        let enPath = try XCTUnwrap(Bundle.main.path(forResource: "en", ofType: "lproj"))
        let en = (bundle: try XCTUnwrap(Bundle(path: enPath)), locale: Locale(identifier: "en"))
        XCTAssertEqual(DeleteConfirmation.mixed(left: 1, total: 2).message(name: "Alice", bundle: en.bundle, locale: en.locale),
                       "It already left for 1 of Alice’s 2 devices: that one keeps it. The rest is cancelled.")
        XCTAssertEqual(DeleteConfirmation.mixed(left: 2, total: 3).message(name: "Alice", bundle: en.bundle, locale: en.locale),
                       "It already left for 2 of Alice’s 3 devices: those keep it. The rest is cancelled.")
        XCTAssertEqual(DeleteConfirmation.mixed(left: 1, total: 2).message(name: "Alice", bundle: fr.bundle, locale: fr.locale),
                       "Il est déjà parti vers 1 de ses 2 appareils\u{00A0}: Alice le garde sur celui-ci. Le reste est annulé.")
        XCTAssertEqual(DeleteConfirmation.sentElsewhere.message(name: "Alice", bundle: en.bundle, locale: en.locale),
                       "Alice keeps their copy.")
        XCTAssertEqual(DeleteConfirmation.sentElsewhere.message(name: "Alice", bundle: fr.bundle, locale: fr.locale),
                       "Alice garde sa copie")
        XCTAssertEqual(DeleteConfirmation.pending.message(name: "Alice", bundle: fr.bundle, locale: fr.locale),
                       "Il n’a pas quitté cet iPhone. Alice ne le recevra pas.")
        var a = DeliveryAnnouncements()
        a.add(received: 3, notDelivered: 0)
        XCTAssertEqual(a.take(now: .now, name: "Sam", bundle: fr.bundle, locale: fr.locale), "3 messages reçus par Sam.")
        a.add(received: 1, notDelivered: 1)
        XCTAssertNil(a.take(now: .now, name: "Sam", bundle: fr.bundle, locale: fr.locale), "3 s apart")
        XCTAssertEqual(a.take(now: .now + 3, name: "Sam", bundle: fr.bundle, locale: fr.locale),
                       "Message reçu par Sam. Message non distribué. Réessayer est dans les actions.")
    }

    func testOpeningMarksRead() async {
        let d = FakeDevice()
        d.messageList = ["b": [
            Message(id: 3, outgoing: false, body: "a", at: 1),
            Message(id: 5, outgoing: false, body: "b", at: 2),
            Message(id: 6, outgoing: true, body: "c", at: 3, delivery: .state(.onNetwork)),
        ]]
        let m = make(d)
        await m.onAppear()
        XCTAssertEqual(d.reads.last?.0, "b")
        XCTAssertEqual(d.reads.last?.1, 5)
    }

    /// The changed-device line (design decision 7): the latest change of
    /// this contact, for 7 days.
    func testDeviceChangeShownWithinWeek() async throws {
        let now = Date(timeIntervalSince1970: 100 * 86_400)
        let day: UInt64 = 86_400
        let today = UInt64(now.timeIntervalSince1970)
        func shown(_ changes: [DeviceChange]) async -> ConversationModel {
            let d = FakeDevice()
            d.deviceChangeList = changes
            let m = make(d)
            m.now = { now }
            await m.onAppear()
            return m
        }
        var m = await shown([DeviceChange(contact: "b", at: today - 2 * day)])
        XCTAssertEqual(m.deviceChangedAt, Date(timeIntervalSince1970: TimeInterval(today - 2 * day)))
        m = await shown([DeviceChange(contact: "b", at: today - 8 * day)])
        XCTAssertNil(m.deviceChangedAt, "older than 7 days")
        m = await shown([DeviceChange(contact: "c", at: today - 2 * day)])
        XCTAssertNil(m.deviceChangedAt, "another contact's change")
        m = await shown([DeviceChange(contact: "b", at: today - 3 * day), DeviceChange(contact: "b", at: today - day),
                         DeviceChange(contact: "b", at: today - 2 * day)])
        XCTAssertEqual(m.deviceChangedAt, Date(timeIntervalSince1970: TimeInterval(today - day)), "the latest only")

        let french = try XCTUnwrap(Bundle.main.path(forResource: "fr", ofType: "lproj").flatMap(Bundle.init(path:)))
        let fr = Locale(identifier: "fr")
        let ago = RequestHistory.relative(try XCTUnwrap(m.deviceChangedAt), now: now, locale: fr)
        XCTAssertEqual(m.deviceChangedLine(bundle: french, locale: fr), "bob a changé d’appareil · \(ago)",
                       "the alias, else the name")
        // Built once, at load and when the language changes, for the view.
        m.language = (french, fr)
        XCTAssertEqual(m.deviceChangedText, "bob a changé d’appareil · \(ago)")
        // A rename (the alias field is one tap away) reaches the line.
        let d = FakeDevice()
        d.deviceChangeList = [DeviceChange(contact: "b", at: today - 2 * day)]
        m = make(d)
        m.now = { now }
        await m.onAppear()
        d.contactList = [Contact(fingerprint: "b", alias: "Bobby", displayName: "Bob", verified: false, inviteLine: .none)]
        await m.handle(.contacts)
        XCTAssertTrue(m.deviceChangedText?.hasPrefix("Bobby changed device · ") == true,
                      String(describing: m.deviceChangedText))
        m = await shown([])
        XCTAssertNil(m.deviceChangedLine())
        XCTAssertNil(m.deviceChangedText)
    }

    func testKeyChangeBanner() async {
        let d = FakeDevice()
        d.keyChangeList = [KeyChange(contact: "b", at: 10)]
        let m = make(d)
        await m.onAppear()
        XCTAssertTrue(m.keyChanged)
        // The key-changed banner says more: the unverified one stays away.
        XCTAssertFalse(m.showsUnverified)
    }

    /// Writing to an unverified contact warns, once the contact is read;
    /// the warning goes when the contact is marked verified.
    func testUnverifiedBanner() async {
        let d = FakeDevice()
        let m = make(d)
        XCTAssertFalse(m.showsUnverified, "nothing is said before the contact is read")
        await m.onAppear()
        XCTAssertTrue(m.showsUnverified)
        d.contactList = [Contact(fingerprint: "b", alias: "bob", displayName: "Bob", verified: true, inviteLine: .none)]
        await m.handle(.contacts)
        XCTAssertFalse(m.showsUnverified)
    }

    /// UI review U-20: the header says the trust, read from the contact.
    func testHeaderTrust() async {
        let d = FakeDevice()
        let m = make(d)
        await m.onAppear()
        XCTAssertEqual(m.trust, .notVerified)
        d.contactList = [Contact(fingerprint: "b", alias: "bob", displayName: "Bob", verified: true, inviteLine: .none)]
        await m.reload()
        XCTAssertEqual(m.trust, .verified)
    }

    // MARK: Replies and reactions

    private func chips(_ emojis: [String], mine: Bool = true) -> [ReactionChip] {
        emojis.map { ReactionChip(emoji: $0, count: 1, mine: mine) }
    }

    private func loaded(_ messages: [Message]) async -> (FakeDevice, ConversationModel) {
        let d = FakeDevice()
        d.messageList = ["b": messages]
        let m = make(d)
        await m.onAppear()
        return (d, m)
    }

    func testQuoteAndChipsLoaded() async {
        let quote = Quote(id: 3, authorIsMe: false, excerpt: "salut")
        let chip = ReactionChip(emoji: "👍", count: 2, mine: true)
        let (_, m) = await loaded([
            Message(id: 5, outgoing: true, body: "oui", at: 1, replyTo: quote, reactions: [chip]),
            Message(id: 6, outgoing: false, body: "", at: 2, needsUpdate: true),
        ])
        XCTAssertEqual(m.items[0].quote, quote)
        XCTAssertEqual(m.items[0].reactions, [chip])
        XCTAssertFalse(m.items[0].needsUpdate)
        XCTAssertTrue(m.items[1].needsUpdate)
        XCTAssertNil(m.items[1].quote)
    }

    /// The banner's "You" and the quote's author follow the language asked
    /// for (the app's override), not the device's.
    func testReplyBannerAndQuoteFollowTheLanguage() async {
        let fr = (bundle: Bundle.strings(for: Locale(identifier: "fr")), locale: Locale(identifier: "fr"))
        let quote = Quote(id: 5, authorIsMe: true, excerpt: "oui")
        let (_, m) = await loaded([
            Message(id: 5, outgoing: true, body: "oui\nsuite", at: 1),
            Message(id: 6, outgoing: false, body: "ok", at: 2, replyTo: quote),
        ])
        m.startReply(5)
        XCTAssertEqual(m.replyBanner(bundle: fr.bundle, locale: fr.locale)?.name, "Toi")
        XCTAssertEqual(m.replyBanner(bundle: fr.bundle, locale: fr.locale)?.excerpt, "oui")
        m.startReply(6)
        XCTAssertEqual(m.replyBanner(bundle: fr.bundle, locale: fr.locale)?.name, "bob")
        XCTAssertEqual(m.quoteLine(for: m.items[1], bundle: fr.bundle, locale: fr.locale)?.author, "Toi")
        XCTAssertNil(m.quoteLine(for: m.items[0]), "not a reply")
    }

    /// A media reads as its kind in the app's language, never as the
    /// core's English word: the banner and the quote of a meme say "Mème"
    /// in French; a kind this version does not know says "Média".
    func testMediaQuoteAndBannerFollowTheLanguage() async {
        let fr = (bundle: Bundle.strings(for: Locale(identifier: "fr")), locale: Locale(identifier: "fr"))
        let meme = MediaInfo(kind: 4, provider: 1, id: "m", width: 10, height: 10)
        let (_, m) = await loaded([
            Message(id: 5, outgoing: false, body: "Meme", at: 1, media: meme),
            Message(id: 6, outgoing: true, body: "ha", at: 2, replyTo: Quote(id: 5, authorIsMe: false, excerpt: "Meme")),
            Message(id: 7, outgoing: false, body: "Media", at: 3,
                    mediaUnavailable: MediaUnavailableInfo(kind: 9, width: 10, height: 10)),
            Message(id: 8, outgoing: true, body: "?", at: 4, replyTo: Quote(id: 7, authorIsMe: false, excerpt: "Media")),
        ])
        XCTAssertEqual(m.quoteLine(for: m.items[1], bundle: fr.bundle, locale: fr.locale)?.excerpt, "Mème")
        XCTAssertEqual(m.quoteLine(for: m.items[3], bundle: fr.bundle, locale: fr.locale)?.excerpt, "Média")
        m.startReply(5)
        XCTAssertEqual(m.replyBanner(bundle: fr.bundle, locale: fr.locale)?.excerpt, "Mème")
        m.startReply(7)
        XCTAssertEqual(m.replyBanner(bundle: fr.bundle, locale: fr.locale)?.excerpt, "Média")
    }

    func testReplySendsTheTarget() async {
        let (d, m) = await loaded([Message(id: 5, outgoing: false, body: "salut", at: 1)])
        m.startReply(5)
        XCTAssertEqual(m.replyingTo?.id, 5)
        m.draft = "oui"
        await m.send()
        XCTAssertEqual(d.sent.count, 1)
        XCTAssertEqual(d.sent.first?.contact, "b")
        XCTAssertEqual(d.sent.first?.text, "oui")
        XCTAssertEqual(d.sent.first?.replyTo, 5)
        XCTAssertNil(m.replyingTo)
    }

    func testFailedReplyKeepsTheTarget() async {
        let (d, m) = await loaded([Message(id: 5, outgoing: false, body: "salut", at: 1)])
        d.sendError = BarkingError.Locked
        m.startReply(5)
        m.draft = "oui"
        await m.send()
        XCTAssertEqual(m.replyingTo?.id, 5)
        XCTAssertEqual(m.draft, "oui")
    }

    func testPlainSendHasNoTarget() async {
        let (d, m) = await loaded([Message(id: 5, outgoing: false, body: "salut", at: 1)])
        m.draft = "oui"
        await m.send()
        XCTAssertNil(d.sent.first?.replyTo)
    }

    func testCancelReply() async {
        let (_, m) = await loaded([Message(id: 5, outgoing: false, body: "salut", at: 1)])
        m.startReply(5)
        m.cancelReply()
        XCTAssertNil(m.replyingTo)
        XCTAssertNil(m.replyBanner)
    }

    func testReplyBanner() async {
        let (_, m) = await loaded([
            Message(id: 5, outgoing: false, body: "first line\nsecond", at: 1),
            Message(id: 6, outgoing: true, body: String(repeating: "x", count: 100), at: 2),
        ])
        m.startReply(5)
        XCTAssertEqual(m.replyBanner?.name, "bob")
        XCTAssertEqual(m.replyBanner?.excerpt, "first line")
        m.startReply(6)
        XCTAssertEqual(m.replyBanner?.name, "You")
        XCTAssertEqual(m.replyBanner?.excerpt, String(repeating: "x", count: 60))
    }

    func testReplyTargetThatVanishesIsDropped() async {
        let (d, m) = await loaded([Message(id: 5, outgoing: false, body: "salut", at: 1)])
        m.startReply(5)
        d.messageList = ["b": []]
        await m.reload()
        XCTAssertNil(m.replyingTo)
    }

    /// A local row (negative id, not in the core yet) and a placeholder row
    /// can be neither replied to nor reacted to.
    func testNoReplyOrReactionOnLocalOrUpdateRows() async throws {
        let d = FakeDevice()
        d.syncDelay = 0.5
        d.messageList = ["b": [Message(id: 6, outgoing: false, body: "", at: 1, needsUpdate: true)]]
        let m = make(d)
        await m.onAppear()
        m.draft = "hello"
        let send = Task { await m.send() }
        for _ in 0..<100 where m.items.count < 2 { try await Task.sleep(for: .milliseconds(5)) }
        let local = try XCTUnwrap(m.items.last)
        XCTAssertLessThan(local.id, 0)
        XCTAssertTrue(local.local)
        XCTAssertFalse(local.canReplyOrReact)
        XCTAssertFalse(m.items[0].canReplyOrReact)
        m.startReply(local.id)
        XCTAssertNil(m.replyingTo)
        m.startReply(6)
        XCTAssertNil(m.replyingTo)
        m.startReply(99)
        XCTAssertNil(m.replyingTo, "an unknown row")
        await m.toggle("👍", on: local.id)
        await m.toggle("👍", on: 6)
        XCTAssertTrue(d.reactions.isEmpty)
        XCTAssertNil(m.notice)
        await send.value
    }

    func testCapabilityOfAnOrdinaryRow() async {
        let (_, m) = await loaded([Message(id: 5, outgoing: false, body: "salut", at: 1)])
        XCTAssertTrue(m.items[0].canReplyOrReact)
    }

    func testToggleAddsThenRemoves() async {
        let (d, m) = await loaded([Message(id: 5, outgoing: false, body: "salut", at: 1, reactions: chips(["👍"]))])
        await m.toggle("😂", on: 5)
        XCTAssertEqual(d.reactions[5], ["👍", "😂"])
        await m.toggle("👍", on: 5)
        XCTAssertEqual(d.reactions[5], [])
    }

    func testToggleKeepsOthersChipsOut() async {
        // Only my own chips are sent back.
        let (d, m) = await loaded([Message(id: 5, outgoing: false, body: "salut", at: 1,
                                           reactions: chips(["❤️"], mine: false) + chips(["👍"]))])
        await m.toggle("🙏", on: 5)
        XCTAssertEqual(d.reactions[5], ["👍", "🙏"])
    }

    func testToggleReloadsTheChips() async {
        let (d, m) = await loaded([Message(id: 5, outgoing: false, body: "salut", at: 1)])
        let before = d.messagesCalls
        await m.toggle("👍", on: 5)
        XCTAssertGreaterThan(d.messagesCalls, before)
    }

    func testTwentyMineBlocksAdding() async {
        let twenty = (0..<20).map { "\(UnicodeScalar(0x1F600 + $0)!)" }
        let (d, m) = await loaded([Message(id: 5, outgoing: false, body: "salut", at: 1, reactions: chips(twenty))])
        XCTAssertFalse(m.canAdd(on: 5))
        await m.toggle("🙏", on: 5)
        XCTAssertTrue(d.reactions.isEmpty)
        await m.toggle(twenty[0], on: 5)
        XCTAssertEqual(d.reactions[5]?.count, 19)
        XCTAssertNil(m.notice)
    }

    func testCanAddBelowTheLimit() async {
        let (_, m) = await loaded([Message(id: 5, outgoing: false, body: "salut", at: 1, reactions: chips(["👍"]))])
        XCTAssertTrue(m.canAdd(on: 5))
        XCTAssertFalse(m.canAdd(on: 99))
    }

    func testFrequentEmoji() {
        XCTAssertEqual(ConversationModel.frequentEmoji, ["👍", "❤️", "😂", "😮", "😢", "🙏"])
        XCTAssertEqual(ConversationModel.maxReactions, 20)
    }

    func testItemKeepsMyReactionState() async {
        let d = FakeDevice()
        d.messageList = ["b": [Message(id: 5, outgoing: false, body: "salut", at: 1, reactions: chips(["❤️"]),
                                       myReactionState: .pending)]]
        let m = make(d)
        await m.onAppear()
        XCTAssertEqual(m.items[0].myReactionState, .pending)
        m.apply([DeliveryUpdate(messageId: 5, delivery: nil, removed: false, myReactionState: .received)])
        XCTAssertEqual(m.items[0].myReactionState, .received)
        // A change of the set with no tracked send clears it.
        m.apply([DeliveryUpdate(messageId: 5, delivery: nil, removed: false, myReactionState: nil)])
        XCTAssertNil(m.items[0].myReactionState)
    }

    func testRetryReactionCallsTheCoreAndReloads() async {
        let d = FakeDevice()
        d.messageList = ["b": [Message(id: 7, outgoing: false, body: "salut", at: 1, reactions: chips(["❤️"]),
                                       myReactionState: .notDelivered)]]
        let m = make(d)
        await m.onAppear()
        d.deliveryUpdates[7] = DeliveryUpdate(messageId: 7, delivery: nil, removed: false, myReactionState: .pending)
        await m.retryReaction(7)
        XCTAssertEqual(d.retryReactionsCalls, [7])
        XCTAssertEqual(m.items[0].myReactionState, .pending)
        XCTAssertNil(m.notice)
    }

    func testRetryReactionFailureShowsNotice() async {
        let d = FakeDevice()
        d.messageList = ["b": [Message(id: 7, outgoing: false, body: "salut", at: 1, reactions: chips(["❤️"]),
                                       myReactionState: .notDelivered)]]
        let m = make(d)
        await m.onAppear()
        d.retryReactionsError = BarkingError.NoSession
        d.deliveryUpdates[7] = DeliveryUpdate(messageId: 7, delivery: nil, removed: false, myReactionState: .notDelivered)
        await m.retryReaction(7)
        XCTAssertEqual(m.notice, .reactionResendFailed)
        XCTAssertEqual(m.items[0].myReactionState, .notDelivered)
    }

    /// A reaction the core refused is said, never swallowed; the chips reload.
    func testReactionErrorsSurfaceAsNotices() async {
        let (d, m) = await loaded([Message(id: 5, outgoing: false, body: "salut", at: 1)])
        let before = d.messagesCalls
        for (error, expected) in [
            (BarkingError.TooManyEmoji, ConversationModel.Notice.reactionTooMany),
            (BarkingError.InvalidEmoji, .reactionFailed),
            (BarkingError.MessageNotFound, .reactionFailed),
            (BarkingError.NotFound, .contactRemoved),
            (BarkingError.Locked, .reactionFailed),
        ] {
            d.sendError = error
            await m.toggle("👍", on: 5)
            XCTAssertEqual(m.notice, expected, "\(error)")
            XCTAssertFalse(m.notice?.text().isEmpty ?? true)
            m.showDeleted(nil)
        }
        XCTAssertGreaterThan(d.messagesCalls, before, "reloaded after an error")
        XCTAssertTrue(d.reactions.isEmpty)
    }

    /// What VoiceOver says about a notice follows the app's language, as the banner does.
    func testNoticeIsSpokenInTheAppLanguage() async {
        let (d, m) = await loaded([Message(id: 5, outgoing: false, body: "salut", at: 1)])
        var said: [String] = []
        m.announce = { said.append($0) }
        let fr = Locale(identifier: "fr")
        m.language = (Bundle.strings(for: fr), fr)
        d.sendError = BarkingError.InvalidEmoji
        await m.toggle("👍", on: 5)
        XCTAssertEqual(said, ["Réaction non enregistrée. Réessaie."])
    }

    func testSuccessfulToggleClearsAnOldReactionNotice() async {
        let (d, m) = await loaded([Message(id: 5, outgoing: false, body: "salut", at: 1)])
        d.sendError = BarkingError.InvalidEmoji
        await m.toggle("👍", on: 5)
        XCTAssertNotNil(m.notice)
        d.sendError = nil
        await m.toggle("👍", on: 5)
        XCTAssertNil(m.notice)
    }

    func testJumpToOriginal() async throws {
        let (_, m) = await loaded([Message(id: 3, outgoing: false, body: "salut", at: 1)])
        m.highlightDuration = .milliseconds(50)
        XCTAssertEqual(m.jump(to: Quote(id: 3, authorIsMe: false, excerpt: "salut")), 3)
        XCTAssertEqual(m.highlighted, 3)
        XCTAssertNil(m.jump(to: Quote(id: nil, authorIsMe: false, excerpt: nil)))
        XCTAssertEqual(m.highlighted, 3, "an unavailable quote leaves it alone")
        XCTAssertNil(m.jump(to: Quote(id: 42, authorIsMe: true, excerpt: "gone from here")), "not in the rows")
        for _ in 0..<100 where m.highlighted != nil { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertNil(m.highlighted, "cleared after the delay")
    }

    func testHighlightDefaultsToOneAndAHalfSeconds() async {
        let (_, m) = await loaded([])
        XCTAssertEqual(m.highlightDuration, .milliseconds(1500))
    }

    /// With linked devices the deletion goes to all of them: the title says so.
    /// Alone, the "this iPhone" titles stay.
    func testDeleteTitlesSayAllDevicesWhenLinked() throws {
        let fr = try bundle("fr"), en = try bundle("en")
        let all: [DeleteConfirmation] = [.onNetwork, .received, .mixed(left: 1, total: 2)]
        let one: [DeleteConfirmation] = [.receivedMessage, .sentElsewhere]
        for c in all {
            XCTAssertEqual(c.title(otherDevices: 1, bundle: en.bundle, locale: en.locale), "Delete from all your devices?")
            XCTAssertEqual(c.title(otherDevices: 2, bundle: fr.bundle, locale: fr.locale), "Supprimer de tous tes appareils\u{202F}?")
            XCTAssertEqual(c.title(otherDevices: 0, bundle: en.bundle, locale: en.locale), "Delete from this iPhone?")
            XCTAssertEqual(c.title(otherDevices: 0, bundle: fr.bundle, locale: fr.locale), "Supprimer de cet iPhone\u{202F}?")
        }
        for c in one {
            XCTAssertEqual(c.title(otherDevices: 1, bundle: en.bundle, locale: en.locale),
                           "Delete this message from all your devices?")
            XCTAssertEqual(c.title(otherDevices: 1, bundle: fr.bundle, locale: fr.locale),
                           "Supprimer ce message de tous tes appareils\u{202F}?")
            XCTAssertEqual(c.title(otherDevices: 0, bundle: en.bundle, locale: en.locale),
                           "Delete this message from this iPhone?")
            XCTAssertEqual(c.title(otherDevices: 0, bundle: fr.bundle, locale: fr.locale),
                           "Supprimer ce message de cet iPhone\u{202F}?")
        }
        for c in [DeleteConfirmation.pending, .notDelivered] {
            XCTAssertEqual(c.title(otherDevices: 1, bundle: en.bundle, locale: en.locale), "Delete this message?")
        }
    }

    /// No case tells "Your other devices keep their copy.": the deletion
    /// reaches them. Only the contact's copy is mentioned.
    func testNoOtherDevicesKeepCopyLine() throws {
        let cases: [DeleteConfirmation] = [.pending, .onNetwork, .received, .notDelivered,
                                           .mixed(left: 1, total: 2), .receivedMessage, .sentElsewhere]
        for code in ["en", "fr"] {
            let l = try bundle(code)
            for c in cases {
                let text = c.message(name: "Alice", bundle: l.bundle, locale: l.locale)
                XCTAssertFalse(text.contains("other devices"), text)
                XCTAssertFalse(text.contains("autres appareils"), text)
            }
        }
        let en = try bundle("en")
        XCTAssertEqual(DeleteConfirmation.sentElsewhere.message(name: "Alice", bundle: en.bundle, locale: en.locale),
                       "Alice keeps their copy.")
    }

    // MARK: The pending invitation (invitations/rescue spec §11.1)

    private func pending(_ d: FakeDevice, _ line: InviteLine, missing: Bool = false) -> ConversationModel {
        d.contactList = [Contact(fingerprint: "b", alias: nil, displayName: "Léa", verified: false, inviteLine: line,
                                 invitationMissing: missing)]
        return ConversationModel(contact: "b", core: CoreService(device: d, runner: DirectRunner()))
    }

    private func detail(_ id: Int64, awaiting: Bool) -> MessageDelivery {
        MessageDelivery(messageId: id, delivery: .state(.onNetwork), devices: [], relays: [],
                        ownCopies: OwnCopies(total: 0, left: 0, waiting: 0), awaitingAcceptance: awaiting)
    }

    /// The banner shows while the core would say "awaiting acceptance": an
    /// invitation sent or unanswered, and nothing from the contact. The
    /// list's invitation line is the cheap gate; a receipt from the contact
    /// (read on my latest message's delivery) closes it, and so does an
    /// acceptance, read at the end of a sync.
    func testPendingBannerShownOnlyWhenAwaitingAcceptance() async throws {
        let t0: UInt64 = 1_800_000_000
        // No invitation: no banner, no core call for it.
        let none = FakeDevice()
        let m0 = pending(none, .none)
        await m0.onAppear()
        XCTAssertFalse(m0.showsPendingInvite)
        XCTAssertFalse(m0.awaitingAcceptance)

        // Sent, no message yet: the banner says it before the first one.
        let d = FakeDevice()
        let m = pending(d, .sent(at: t0))
        await m.onAppear()
        XCTAssertTrue(m.showsPendingInvite)
        XCTAssertTrue(m.awaitingAcceptance)

        // A message of mine: its delivery says what the core derives.
        d.messageList = ["b": [Message(id: 5, outgoing: true, body: "hi", at: t0, delivery: .state(.onNetwork))]]
        d.messageDeliveries[5] = detail(5, awaiting: true)
        await m.handle(.messages(contact: "b"))
        XCTAssertTrue(m.showsPendingInvite)

        // The contact acked (it has my card) but never wrote: no banner.
        d.messageDeliveries[5] = detail(5, awaiting: false)
        d.deliveryUpdates[5] = DeliveryUpdate(messageId: 5, delivery: .state(.received), removed: false)
        await m.handle(.delivery(contact: "b", ids: [5]))
        XCTAssertFalse(m.showsPendingInvite, "a receipt from the contact closes it")
        XCTAssertFalse(m.awaitingAcceptance)

        // Unanswered and nothing came: the banner again.
        d.contactList = [Contact(fingerprint: "b", alias: nil, displayName: "Léa", verified: false,
                                 inviteLine: .unanswered(at: t0))]
        d.messageDeliveries[5] = detail(5, awaiting: true)
        await m.handle(.contacts)
        XCTAssertTrue(m.showsPendingInvite)

        // Accepted: only a sync's end says so (no message comes with it).
        d.contactList = [Contact(fingerprint: "b", alias: nil, displayName: "Léa", verified: false,
                                 inviteLine: .accepted(at: t0 + 60))]
        await m.handle(.network)
        XCTAssertFalse(m.showsPendingInvite, "an acceptance read at the end of a sync")

        // The title and its message, in French.
        let fr = try bundle("fr")
        XCTAssertEqual(m.pendingInviteTitle(bundle: fr.bundle, locale: fr.locale),
                       "Léa n’a pas encore accepté ton invitation")
    }

    /// Before the 24 h between two invitations, "Resend" is off and says
    /// when it opens, in words; then it sends. A "too soon" from the core
    /// keeps its own later date.
    func testResendDisabledBefore24hWithCountdownHint() async throws {
        let t0: UInt64 = 1_800_000_000
        let en = try bundle("en"), fr = try bundle("fr")
        let d = FakeDevice()
        let m = pending(d, .sent(at: t0))
        var clock = Date(timeIntervalSince1970: TimeInterval(t0 + 18 * 3600))
        m.now = { clock }
        await m.onAppear()
        XCTAssertFalse(m.resendAllowed)
        XCTAssertEqual(m.resendWait(bundle: en.bundle, locale: en.locale), "Resend possible in 6 h")
        XCTAssertEqual(m.resendWait(bundle: fr.bundle, locale: fr.locale), "Renvoi possible dans 6\u{00A0}h")
        // Under an hour left: "1 h", never "0 h".
        clock = Date(timeIntervalSince1970: TimeInterval(t0 + 86_400 - 60))
        XCTAssertEqual(m.resendWait(bundle: en.bundle, locale: en.locale), "Resend possible in 1 h")
        await m.resendInvite()
        XCTAssertTrue(d.invited.isEmpty, "a disabled resend sends nothing")

        // The day is over: on, and it sends.
        clock = Date(timeIntervalSince1970: TimeInterval(t0 + 86_400))
        XCTAssertTrue(m.resendAllowed)
        XCTAssertNil(m.resendWait(bundle: en.bundle, locale: en.locale))
        await m.resendInvite()
        XCTAssertEqual(d.invited, ["b"])
        XCTAssertFalse(m.resendAllowed, "the next one waits a day again")
        XCTAssertEqual(m.resendWait(bundle: en.bundle, locale: en.locale), "Resend possible in 24 h")

        // The core refuses with its own date (sent from another device).
        let other = FakeDevice()
        let m2 = pending(other, .sent(at: t0))
        m2.now = { Date(timeIntervalSince1970: TimeInterval(t0 + 86_400)) }
        await m2.onAppear()
        other.inviteError = .TooSoon(retryAt: t0 + 86_400 + 2 * 3600)
        await m2.resendInvite()
        XCTAssertEqual(m2.resendWait(bundle: en.bundle, locale: en.locale), "Resend possible in 2 h")
        XCTAssertNil(m2.notice)

        // Any other failure is said, never silent.
        other.inviteError = .Internal(detail: "x")
        m2.now = { Date(timeIntervalSince1970: TimeInterval(t0 + 2 * 86_400)) }
        await m2.resendInvite()
        XCTAssertEqual(m2.notice, .inviteFailed)
    }

    /// R37: my card no longer fits in an invitation. The notice offers "Show
    /// my code" (as the contact page), and Resend is not offered any more:
    /// every tap would meet the same refusal.
    func testCardTooLargeOffersCodeNotResend() async throws {
        let t0: UInt64 = 1_800_000_000
        let d = FakeDevice()
        let m = pending(d, .sent(at: t0))
        m.now = { Date(timeIntervalSince1970: TimeInterval(t0 + 86_400)) }
        await m.onAppear()
        XCTAssertTrue(m.offersResend)
        d.inviteError = .InvalidInput(detail: "data too large")
        await m.resendInvite()
        XCTAssertEqual(m.notice, .inviteTooLarge)
        XCTAssertTrue(ConversationModel.Notice.inviteTooLarge.offersMyCode)
        XCTAssertFalse(ConversationModel.Notice.inviteFailed.offersMyCode)
        XCTAssertFalse(m.offersResend, "Resend is not offered for a card too large")
        XCTAssertTrue(m.showsPendingInvite, "the banner still says why messages wait")
        d.inviteError = nil
        await m.resendInvite()
        XCTAssertTrue(d.invited.isEmpty, "no resend once the card is too large")
    }

    /// R39, R55: the core says my invitation to a contact I added never
    /// went. While nothing came from the contact either (no message, no
    /// receipt), the conversation says it and offers "Resend"; never with
    /// an invitation recorded, nor once the contact showed it has me.
    func testNoInvitationBannerShownOnlyWithoutInvitationOrNews() async throws {
        let t0: UInt64 = 1_800_000_000
        let fr = try bundle("fr")
        let d = FakeDevice()
        let m = pending(d, .none, missing: true)
        await m.onAppear()
        XCTAssertTrue(m.showsNoInvitation)
        XCTAssertFalse(m.showsPendingInvite)
        XCTAssertTrue(m.offersResend)
        XCTAssertEqual(m.noInvitationTitle(bundle: fr.bundle, locale: fr.locale), "Léa n’a pas reçu ton invitation")

        // My message still on the network: nothing from the contact yet.
        d.messageList = ["b": [Message(id: 5, outgoing: true, body: "hi", at: t0, delivery: .state(.onNetwork))]]
        await m.handle(.messages(contact: "b"))
        XCTAssertTrue(m.showsNoInvitation)

        // A receipt: the contact has my card.
        d.messageList = ["b": [Message(id: 5, outgoing: true, body: "hi", at: t0, delivery: .state(.received))]]
        await m.handle(.messages(contact: "b"))
        XCTAssertFalse(m.showsNoInvitation, "a receipt shows the contact has me")

        // A message from the contact.
        d.messageList = ["b": [Message(id: 6, outgoing: false, body: "yo", at: t0, delivery: nil)]]
        await m.handle(.messages(contact: "b"))
        XCTAssertFalse(m.showsNoInvitation, "a message shows the contact has me")

        // An invitation recorded (here accepted): never this banner.
        let accepted = FakeDevice()
        let m2 = pending(accepted, .accepted(at: t0))
        await m2.onAppear()
        XCTAssertFalse(m2.showsNoInvitation)
        XCTAssertFalse(m2.showsPendingInvite)
    }

    /// R55: no line and nothing from the contact, but the core says no
    /// invitation of mine was needed (I accepted theirs, or an established
    /// contact whose line went after 7 days): never the banner.
    func testNoInvitationBannerNeverWhenTheCoreSaysNoneWasNeeded() async {
        let d = FakeDevice()
        let m = pending(d, .none)
        await m.onAppear()
        XCTAssertFalse(m.showsNoInvitation)
        XCTAssertFalse(m.showsPendingInvite)
    }

    /// R39: "Resend" from the no-invitation banner sends the invitation;
    /// once the core records it, the awaiting banner takes over.
    func testResendFromNoInvitationSwitchesToAwaitingBanner() async throws {
        let t0: UInt64 = 1_800_000_000
        let d = FakeDevice()
        let m = pending(d, .none, missing: true)
        m.now = { Date(timeIntervalSince1970: TimeInterval(t0)) }
        await m.onAppear()
        XCTAssertTrue(m.showsNoInvitation)
        d.onInvite = { fp in
            d.contactList = [Contact(fingerprint: fp, alias: nil, displayName: "Léa", verified: false,
                                     inviteLine: .sent(at: t0))]
        }
        await m.resendInvite()
        XCTAssertEqual(d.invited, ["b"])
        XCTAssertFalse(m.showsNoInvitation)
        XCTAssertTrue(m.showsPendingInvite)
        XCTAssertFalse(m.resendAllowed, "the next one waits a day")

        // A failure is said, and the banner stays with its Resend.
        let failing = FakeDevice()
        let m2 = pending(failing, .none, missing: true)
        await m2.onAppear()
        failing.inviteError = .Internal(detail: "x")
        await m2.resendInvite()
        XCTAssertEqual(m2.notice, .inviteFailed)
        XCTAssertTrue(m2.showsNoInvitation)
        XCTAssertTrue(m2.offersResend)
    }

    // MARK: Attachments (partie C)

    private func photo(_ phase: AttachmentPhase, index: UInt8 = 0, size: UInt64 = 1_000,
                       done: UInt64 = 0) -> AttachmentInfo {
        AttachmentInfo(index: index, kind: .photo, rawKind: 1, phase: phase, size: size, doneBytes: done,
                       mime: "image/jpeg", width: 400, height: 300, durationMs: nil, waveform: nil,
                       fileName: nil, blurhash: nil, path: nil, holders: 3, expiresAt: 0, erasedAt: nil,
                       originalBytes: nil, stripped: 0, auto: false, asksLeft: 3)
    }

    private func album(_ id: Int64, outgoing: Bool = false, caption: String = "",
                       _ items: [AttachmentInfo]) -> Message {
        Message(id: id, outgoing: outgoing, body: caption, at: UInt64(id), attachments: items)
    }

    /// The bubble's size and state come with the row, before anything is
    /// downloaded; the caption is the row's text.
    func testAttachmentsShownWithReservedPhase() async {
        let items = (0..<3).map { photo(.toDownload, index: UInt8($0)) }
        let (_, m) = await loaded([album(5, caption: "Plage", items)])
        XCTAssertEqual(m.items[0].attachments, items)
        XCTAssertEqual(m.items[0].phase, .toDownload(total: 3_000))
        XCTAssertEqual(m.items[0].text, "Plage")
        XCTAssertNil(m.items[0].preparing)
        let (_, plain) = await loaded([Message(id: 6, outgoing: false, body: "hi", at: 1)])
        XCTAssertNil(plain.items[0].phase, "a text has no album state")
    }

    /// A transfers change reads the attachments of the rows on screen that
    /// can still move, nothing else, and no full reload.
    func testTransfersRefreshesMovingRowsOnly() async {
        let uploading = [photo(.uploading, size: 100, done: 10)]
        let (d, m) = await loaded([album(5, outgoing: true, uploading), album(6, [photo(.ready)])])
        d.attachmentList[5] = uploading
        m.bubbleAppeared(5)
        m.bubbleAppeared(6)
        await m.appearRefresh?.value
        XCTAssertEqual(d.attachmentReads, [5], "the ready album is not read on appearing")
        let reloads = d.messagesCalls
        XCTAssertEqual(m.items[0].phase, .uploading(done: 10, total: 100))
        d.attachmentList[5] = [photo(.ready, size: 100, done: 100)]
        // Sealed: the core recorded its delivery.
        d.deliveryUpdates[5] = DeliveryUpdate(messageId: 5, delivery: .state(.pending), removed: false)
        await m.handle(.transfers)
        XCTAssertEqual(d.attachmentReads, [5, 5])
        XCTAssertEqual(m.items[0].phase, .ready)
        XCTAssertEqual(m.items[1].phase, .ready)
        XCTAssertEqual(d.messagesCalls, reloads, "patched in place")
        await m.handle(.transfers)
        XCTAssertEqual(d.attachmentReads, [5, 5], "nothing moves any more")
    }

    /// My album sealed by the run stops waiting for its upload: its
    /// delivery is read at once, not at the next `.delivery`, so that the
    /// bubble never reads as sent from another device (final review M3).
    func testSealedAlbumReadsItsDelivery() async {
        let uploading = [photo(.uploading, size: 100, done: 10)]
        let (d, m) = await loaded([album(5, outgoing: true, uploading)])
        d.attachmentList[5] = uploading
        m.bubbleAppeared(5)
        await m.appearRefresh?.value
        XCTAssertTrue(m.items[0].awaitsUpload)
        d.attachmentList[5] = [photo(.sent, size: 100, done: 100)]
        d.deliveryUpdates[5] = DeliveryUpdate(messageId: 5, delivery: .state(.pending), removed: false)
        await m.handle(.transfers)
        XCTAssertEqual(m.items[0].delivery, .state(.pending), "the sealed album's delivery is read")
        XCTAssertFalse(m.items[0].awaitsUpload)
    }

    /// Ticks that come while a read runs do not queue a read each: one
    /// more follows it, which reads the last state (final review M4).
    func testTransferTicksDoNotPileUp() async {
        let uploading = [photo(.uploading, size: 100, done: 10)]
        let (d, m) = await loaded([album(5, outgoing: true, uploading)])
        d.attachmentList[5] = uploading
        m.bubbleAppeared(5)
        await m.appearRefresh?.value
        let before = d.attachmentReads.count
        await withTaskGroup(of: Void.self) { group in
            for _ in 0..<6 { group.addTask { await m.handle(.transfers) } }
        }
        let reads = d.attachmentReads.count - before
        XCTAssertGreaterThanOrEqual(reads, 1)
        XCTAssertLessThanOrEqual(reads, 2, "one read for the ticks, and one after them")
    }

    /// Albums off screen are not read at each tick: one is read when it
    /// appears. An unchanged read changes no row.
    func testTransfersPollOnlyRowsOnScreen() async {
        let waiting = [photo(.toDownload)]
        let (d, m) = await loaded([album(5, waiting), album(6, waiting), album(7, waiting)])
        for id: Int64 in [5, 6, 7] { d.attachmentList[id] = waiting }
        m.bubbleAppeared(5)
        await m.appearRefresh?.value
        await m.handle(.transfers)
        XCTAssertEqual(d.attachmentReads, [5, 5], "6 and 7 are off screen")
        m.bubbleAppeared(6)
        await m.appearRefresh?.value
        XCTAssertEqual(d.attachmentReads, [5, 5, 6], "read as it appears")
        m.bubbleDisappeared(5)
        let changed = LockedFlag()
        withObservationTracking { _ = m.items } onChange: { changed.set() }
        await m.handle(.transfers)
        XCTAssertEqual(d.attachmentReads, [5, 5, 6, 6])
        XCTAssertFalse(changed.value, "the same attachments: the rows are left alone")
    }

    /// Cancel during an upload not sealed yet: the core erases the message
    /// (nothing was sent), so the conversation reloads without it.
    func testCancelUnsealedUploadReloads() async {
        let (d, m) = await loaded([album(5, outgoing: true, [photo(.sent), photo(.uploading, index: 1),
                                                             photo(.uploading, index: 2)])])
        d.messageList["b"] = []
        await m.cancelTransfer(5)
        XCTAssertEqual(d.attachmentCalls, ["cancel:5:1"], "the first uploading index only")
        XCTAssertTrue(m.items.isEmpty)
    }

    /// Cancel during a download stops each downloading item.
    func testCancelDownloadStopsEachDownloadingItem() async {
        let (d, m) = await loaded([album(5, [photo(.downloading, index: 0), photo(.ready, index: 1),
                                             photo(.downloading, index: 2)])])
        d.attachmentList[5] = [photo(.toDownload, index: 0), photo(.ready, index: 1), photo(.toDownload, index: 2)]
        await m.cancelTransfer(5)
        XCTAssertEqual(d.attachmentCalls, ["cancel:5:0", "cancel:5:2"])
        XCTAssertEqual(m.items[0].phase, .toDownload(total: 2_000))
    }

    /// "Tap to download" asks the core for every item still to download,
    /// then shows what it answers.
    func testDownloadCallsCore() async {
        let (d, m) = await loaded([album(5, [photo(.toDownload, index: 0), photo(.ready, index: 1),
                                             photo(.toDownload, index: 2)])])
        d.attachmentList[5] = [photo(.downloading, index: 0), photo(.ready, index: 1),
                               photo(.downloading, index: 2)]
        await m.download(5)
        XCTAssertEqual(d.attachmentCalls, ["download:5:0", "download:5:2"])
        XCTAssertEqual(m.items[0].phase, .downloading(done: 0, total: 2_000))
    }

    func testRetryCallsCore() async {
        let (d, m) = await loaded([album(5, outgoing: true, [photo(.failed)])])
        d.attachmentList[5] = [photo(.uploading)]
        await m.retryTransfer(5)
        XCTAssertEqual(d.attachmentCalls, ["retry:5"])
        XCTAssertEqual(m.items[0].phase, .uploading(done: 0, total: 1_000))
    }

    /// An erased row takes the pictures decoded from its file out of the
    /// cache; a row that stays keeps them.
    func testExpiredEvictsTheRowsFiles() async {
        var gone = photo(.ready, index: 0)
        gone.path = "/files/gone"
        var head = photo(.downloading, index: 1)
        head.headPath = "/files/head"
        var kept = photo(.ready, index: 0)
        kept.path = "/files/kept"
        let (d, m) = await loaded([album(5, [gone, head]), album(6, [kept])])
        let evicted = Evicted()
        m.evictImages = { await evicted.add($0) }
        d.messageList = ["b": [album(6, [kept])]]
        await m.handle(.expired(ids: [5]))
        let paths = await evicted.paths
        XCTAssertEqual(paths, ["/files/gone", "/files/head"])
    }

    /// "Ask again" on each expired item; "too soon" is kept for the bubble.
    func testAskAgainTooSoonSurfaces() async {
        let (d, m) = await loaded([album(5, [photo(.expired, index: 0), photo(.ready, index: 1),
                                             photo(.expired, index: 2)])])
        d.askOutcome = .tooSoon
        let outcome = await m.askAgain(5)
        XCTAssertEqual(outcome, .tooSoon)
        XCTAssertEqual(m.askOutcome(5), .tooSoon)
        XCTAssertEqual(d.attachmentCalls, ["ask:5:0", "ask:5:2"])
    }

    /// The quote and the reply banner of a photo message say what it is,
    /// and its caption, in the language asked for.
    func testQuoteOfPhotoMessage() async {
        let en = (bundle: Bundle.strings(for: Locale(identifier: "en")), locale: Locale(identifier: "en"))
        let fr = (bundle: Bundle.strings(for: Locale(identifier: "fr")), locale: Locale(identifier: "fr"))
        let three = (0..<3).map { photo(.ready, index: UInt8($0)) }
        let (_, m) = await loaded([
            album(5, three),
            album(6, caption: "Plage", three),
            Message(id: 7, outgoing: true, body: "ok", at: 7, replyTo: Quote(id: 6, authorIsMe: false, excerpt: "Plage")),
        ])
        m.startReply(5)
        XCTAssertEqual(m.replyBanner(bundle: en.bundle, locale: en.locale)?.excerpt, "3 photos")
        m.startReply(6)
        XCTAssertEqual(m.replyBanner(bundle: en.bundle, locale: en.locale)?.excerpt, "3 photos · Plage")
        XCTAssertEqual(m.replyBanner(bundle: fr.bundle, locale: fr.locale)?.excerpt, "3 photos · Plage")
        XCTAssertEqual(m.quoteLine(for: m.items[2], bundle: en.bundle, locale: en.locale)?.excerpt, "3 photos · Plage")
    }

    /// Copy copies the caption; an album without one has nothing to copy.
    func testCopyOfAnAlbumIsItsCaption() async {
        let (_, m) = await loaded([album(5, [photo(.ready)]), album(6, caption: "Plage", [photo(.ready)])])
        XCTAssertFalse(m.items[0].canCopy)
        XCTAssertTrue(m.items[1].canCopy)
    }

    // MARK: Voice messages (Task 7)

    /// A folder of its own for one test's voice drafts, removed after it.
    private func voiceDir() throws -> URL {
        let dir = FileManager.default.temporaryDirectory.appending(path: "voice-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: dir) }
        return dir
    }

    /// The files in `SharedPaths.preparing`.
    private nonisolated static func preparingFiles() -> Set<String> {
        guard let dir = try? SharedPaths.preparing else { return [] }
        return Set((try? FileManager.default.contentsOfDirectory(atPath: dir.path)) ?? [])
    }

    /// A conversation with "b" whose sender is wired, appeared. The voices
    /// it prepares leave `SharedPaths.preparing` at teardown (T7).
    private func voiceConversation(_ d: FakeDevice, drafts: VoiceDraftStore? = nil) async
        -> (ConversationModel, AttachmentSender) {
        let before = Self.preparingFiles()
        addTeardownBlock {
            guard let dir = try? SharedPaths.preparing else { return }
            for name in Self.preparingFiles().subtracting(before) where name.hasSuffix(".m4a") {
                try? FileManager.default.removeItem(at: dir.appending(path: name))
            }
        }
        let core = CoreService(device: d, runner: DirectRunner())
        let sender = AttachmentSender(core: core, preparePhoto: FakePreparations().prepare, background: { _, _ in {} })
        d.contactList = [Contact(fingerprint: "b", alias: "bob", displayName: "Bob", verified: false, inviteLine: .none)]
        let m = ConversationModel(contact: "b", core: core, sender: sender, voiceDrafts: drafts)
        await m.onAppear()
        return (m, sender)
    }

    /// A 3 s recording as the contact's draft.
    private func voiceDraft(in dir: URL, seconds: Double = 3) throws -> VoiceDraft {
        let file = try VoiceFixture.write(seconds: seconds, to: dir)
        return VoiceDraft(id: UUID(), contact: "b", durationMs: UInt32(seconds * 1000), file: file)
    }

    /// The voice answers the message being answered and takes the delay
    /// set, both then dropped as after a text.
    func testVoiceAnswersReplyAndTakesDelay() async throws {
        let d = FakeDevice()
        d.messageList = ["b": [Message(id: 4, outgoing: false, body: "hi", at: 1)]]
        let (m, sender) = await voiceConversation(d)
        m.startReply(4)
        m.ttl = 3600
        let sent = await m.sendVoice(try voiceDraft(in: try voiceDir()))
        XCTAssertTrue(sent)
        XCTAssertNil(m.replyingTo)
        XCTAssertNil(m.ttl)
        await sender.settle()
        XCTAssertEqual(d.attachmentSends.count, 1)
        XCTAssertEqual(d.attachmentSends.first?.replyTo, 4)
        XCTAssertEqual(d.attachmentSends.first?.ttlSecs, 3600)
        XCTAssertEqual(d.attachmentSends.first?.items.first?.kind, .voice)
    }

    /// Until the core answers, my voice is a local row in "Preparing" with
    /// its duration and its waveform.
    func testLocalVoiceRow() async throws {
        let d = FakeDevice()
        d.holdSends = true
        let (m, sender) = await voiceConversation(d)
        let draft = try voiceDraft(in: try voiceDir())
        let sent = await m.sendVoice(draft)
        XCTAssertTrue(sent)
        await poll { m.items.contains { $0.preparing != nil } }
        let row = m.items.first { $0.preparing != nil }
        let item = row?.preparing?.first
        XCTAssertEqual(row?.preparing?.count, 1)
        XCTAssertEqual(item?.kind, .voice)
        XCTAssertEqual(Double(item?.durationMs ?? 0), 3000, accuracy: 100)
        XCTAssertEqual(item?.waveform?.count, 32)
        XCTAssertNil(item?.progress)
        XCTAssertEqual(row?.phase, .preparing(progress: nil))
        XCTAssertEqual(row?.local, true)
        XCTAssertTrue(FileManager.default.fileExists(atPath: draft.file.path), "the draft's file is cloned, not moved")
        d.holdSends = false
        await sender.settle()
        XCTAssertEqual(d.attachmentSends.count, 1)
    }

    /// A draft that is not audio: nothing goes, the draft stays, and the
    /// banner says the voice could not be recorded.
    func testVoicePreparationFailureKeepsDraft() async throws {
        let d = FakeDevice()
        let (m, sender) = await voiceConversation(d)
        let dir = try voiceDir()
        let file = dir.appending(path: "\(UUID().uuidString).m4a")
        try Data("not audio".utf8).write(to: file)
        let preparing = Self.preparingFiles()
        let sent = await m.sendVoice(VoiceDraft(id: UUID(), contact: "b", durationMs: 3000, file: file))
        XCTAssertFalse(sent)
        XCTAssertEqual(m.notice, .notPrepared(.unreadable(.voice)))
        XCTAssertEqual(m.notice?.text(bundle: .strings(for: Locale(identifier: "en")), locale: Locale(identifier: "en")),
                       "Couldn’t record the voice message")
        await sender.settle()
        XCTAssertTrue(d.attachmentSends.isEmpty)
        XCTAssertTrue(sender.pending(for: "b").isEmpty)
        XCTAssertTrue(FileManager.default.fileExists(atPath: file.path), "the draft stays")
        XCTAssertEqual(Self.preparingFiles(), preparing, "nothing left in preparing (T7)")
    }

    /// The drafts of contacts that are gone go when the conversation loads
    /// (plan Decisions "drafts": removed for an unknown contact).
    func testUnknownContactsDraftsPrunedOnAppear() async throws {
        let dir = try voiceDir()
        let store = VoiceDraftStore(dir: { dir })
        let mine = try store.save(recording: try VoiceFixture.write(seconds: 1, to: dir), contact: "b", durationMs: 1000)
        let gone = try store.save(recording: try VoiceFixture.write(seconds: 1, to: dir), contact: "z", durationMs: 1000)
        _ = await voiceConversation(FakeDevice(), drafts: store)
        XCTAssertEqual(store.draft(for: "b"), mine)
        XCTAssertNil(store.draft(for: "z"))
        XCTAssertFalse(FileManager.default.fileExists(atPath: gone.file.path))
    }

    /// T7: a contact list that cannot be read prunes nothing, at the
    /// conversation's appearance as at the app's `.contacts` change.
    func testFailedContactsPrunesNothing() async throws {
        let dir = try voiceDir()
        let store = VoiceDraftStore(dir: { dir })
        let gone = try store.save(recording: try VoiceFixture.write(seconds: 1, to: dir), contact: "z", durationMs: 1000)
        let d = FakeDevice()
        d.contactsError = BarkingError.Storage(detail: "x")
        let core = CoreService(device: d, runner: DirectRunner())
        let m = ConversationModel(contact: "b", core: core, voiceDrafts: store)
        await m.onAppear()
        await store.prune(using: core)
        XCTAssertEqual(store.draft(for: "z"), gone)
        XCTAssertTrue(FileManager.default.fileExists(atPath: gone.file.path))
    }

    /// Final review R2: the app's `.contacts` change prunes a removed
    /// contact's draft, with no conversation open.
    func testRemovedContactsDraftPrunedByStore() async throws {
        let dir = try voiceDir()
        let store = VoiceDraftStore(dir: { dir })
        let kept = try store.save(recording: try VoiceFixture.write(seconds: 1, to: dir), contact: "b", durationMs: 1000)
        let gone = try store.save(recording: try VoiceFixture.write(seconds: 1, to: dir), contact: "z", durationMs: 1000)
        let d = FakeDevice()
        d.contactList = [Contact(fingerprint: "b", alias: "bob", displayName: "Bob", verified: false, inviteLine: .none)]
        await store.prune(using: CoreService(device: d, runner: DirectRunner()))
        XCTAssertEqual(store.draft(for: "b"), kept)
        XCTAssertNil(store.draft(for: "z"))
        XCTAssertFalse(FileManager.default.fileExists(atPath: gone.file.path))
    }

    private func bundle(_ code: String) throws -> (bundle: Bundle, locale: Locale) {
        let path = try XCTUnwrap(Bundle.main.path(forResource: code, ofType: "lproj"))
        return (try XCTUnwrap(Bundle(path: path)), Locale(identifier: code))
    }
}

/// A flag set from an observation's change callback.
private final class LockedFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var on = false
    func set() { lock.withLock { on = true } }
    var value: Bool { lock.withLock { on } }
}

private actor Evicted {
    private(set) var paths: [String] = []
    func add(_ more: [String]) { paths += more }
}

/// A contact, or my identity, excluded by the moderation bulletin
/// (anti-abuse spec §6.6).
@MainActor
final class ConversationExclusionTests: XCTestCase {
    func make(_ d: FakeDevice) -> ConversationModel {
        d.contactList = [Contact(fingerprint: "b", alias: "bob", displayName: "Bob", verified: false, inviteLine: .none)]
        return ConversationModel(contact: "b", core: CoreService(device: d, runner: DirectRunner()))
    }


    /// A contact the bulletin excludes: the date in words, in both
    /// languages, and nothing can be sent; lifted at the next sync.
    func testExcludedContactClosesSending() async throws {
        let d = FakeDevice()
        d.excludedContacts = ["b": "2026-12-11"]
        let m = make(d)
        await m.onAppear()
        XCTAssertEqual(m.excludedSince, "2026-12-11")
        m.draft = "hello"
        XCTAssertFalse(m.canSend)
        await m.send()
        XCTAssertTrue(d.sent.isEmpty)
        let en = try XCTUnwrap(Bundle.main.path(forResource: "en", ofType: "lproj").flatMap(Bundle.init(path:)))
        let fr = try XCTUnwrap(Bundle.main.path(forResource: "fr", ofType: "lproj").flatMap(Bundle.init(path:)))
        XCTAssertEqual(m.excludedTitle(bundle: en, locale: Locale(identifier: "en_US")),
                       "NakoCorp excluded this identity from Barking on December 11, 2026.")
        XCTAssertEqual(m.excludedTitle(bundle: fr, locale: Locale(identifier: "fr_FR")),
                       "NakoCorp a exclu cette identité de Barking le 11 décembre 2026.")
        d.excludedContacts = [:]
        await m.handle(.network)
        XCTAssertNil(m.excludedSince)
        XCTAssertTrue(m.canSend, "lifting restores sending")
    }

    /// My own identity excluded: the composer gives way for every contact.
    func testOwnExclusionClosesSending() async {
        let d = FakeDevice()
        d.moderation = ModerationStatus(issuedAt: 1, expiresAt: 2, exclusions: 1, stale: false, identityExcluded: true, identityExcludedSince: "2026-12-11")
        let m = make(d)
        await m.onAppear()
        XCTAssertTrue(m.identityExcluded)
        XCTAssertTrue(m.sendingClosed)
        XCTAssertNil(m.excludedSince)
        m.draft = "hello"
        XCTAssertFalse(m.canSend)
    }

    /// A date the bulletin wrote oddly is shown as it is, never dropped.
    func testExcludedDayFallsBackToTheRawText() {
        XCTAssertEqual(ConversationModel.excludedDay("bientôt", locale: Locale(identifier: "fr_FR")), "bientôt")
    }
}
