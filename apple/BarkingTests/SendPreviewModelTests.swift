import ImageIO
import PhotosUI
import SwiftUI
import UniformTypeIdentifiers
import XCTest
@testable import Barking
@testable import BarkingKit

/// The preview sheet's model (spec partie H "Écran d'aperçu avant envoi"):
/// up to 10 photos, the one shown, the caption; the states come from the
/// sender, which prepares.
@MainActor
final class SendPreviewModelTests: XCTestCase {
    private func make(_ preparations: FakePreparations = FakePreparations(),
                      videos: FakeVideos = FakeVideos()) -> (SendPreviewModel, AttachmentSender) {
        make(preparations, probe: videos.probe, prepare: videos.prepare)
    }

    private func make(_ preparations: FakePreparations = FakePreparations(),
                      probe: @escaping @Sendable (URL) async throws -> VideoProbe,
                      prepare: @escaping AttachmentSender.VideoPreparation) -> (SendPreviewModel, AttachmentSender) {
        let sender = AttachmentSender(core: CoreService(device: FakeDevice(), runner: DirectRunner()),
                                      preparePhoto: preparations.prepare, probeVideo: probe, prepareVideo: prepare,
                                      isActive: { true }, background: { _, _ in {} })
        return (SendPreviewModel(sender: sender), sender)
    }

    /// A preview whose files peek as `peek` and are prepared by `files`.
    private func make(files: FakeFiles, peek: FilePeek) -> (SendPreviewModel, AttachmentSender) {
        let videos = FakeVideos()
        let sender = AttachmentSender(core: CoreService(device: FakeDevice(), runner: DirectRunner()),
                                      preparePhoto: FakePreparations().prepare, probeVideo: videos.probe,
                                      prepareVideo: videos.prepare, prepareFile: files.prepare,
                                      isActive: { true }, background: { _, _ in {} })
        return (SendPreviewModel(sender: sender, peek: { _ in peek }), sender)
    }

    private func files(_ count: Int) -> [PickedFile] {
        (0..<count).map {
            .image(FileManager.default.temporaryDirectory.appending(path: "src-\($0)-\(UUID().uuidString).jpg"))
        }
    }

    /// `count` picked movie copies in `SharedPaths.preparing`, as the
    /// picker hands them over.
    private func movies(_ count: Int) throws -> [URL] {
        let original = FileManager.default.temporaryDirectory.appending(path: "orig-\(UUID().uuidString).mov")
        try Data([1, 2, 3]).write(to: original)
        addTeardownBlock { try? FileManager.default.removeItem(at: original) }
        return try (0..<count).map { _ in
            let copy = try PickedImage.copy(original, into: try SharedPaths.preparing)
            addTeardownBlock { try? FileManager.default.removeItem(at: copy) }
            return copy
        }
    }

    private func bundle(_ lang: String) throws -> Bundle {
        let path = try XCTUnwrap(Bundle.main.path(forResource: lang, ofType: "lproj"))
        return try XCTUnwrap(Bundle(path: path))
    }

    /// The meta line in French, its no-break spaces read as spaces.
    private func frenchMeta(_ preview: SendPreviewModel, _ item: PreviewItem) throws -> String? {
        try preview.meta(of: item, bundle: bundle("fr"), locale: Locale(identifier: "fr"))?
            .replacingOccurrences(of: "\u{00A0}", with: " ").replacingOccurrences(of: "\u{202F}", with: " ")
    }

    /// A probe of 1:42 whose estimate is `estimated`, and a compression
    /// that writes a file of `bytes` (sparse) once `release` is set.
    private func video(estimated: UInt64, bytes: UInt64, release: FakeActive) -> (
        probe: @Sendable (URL) async throws -> VideoProbe, prepare: AttachmentSender.VideoPreparation
    ) {
        let output = FileManager.default.temporaryDirectory.appending(path: "meta-\(UUID().uuidString).mp4")
        addTeardownBlock { try? FileManager.default.removeItem(at: output) }
        let probe: @Sendable (URL) async throws -> VideoProbe = { _ in
            VideoProbe(durationMs: 102_000, width: 1280, height: 720, estimatedBytes: estimated,
                       blurhash: "LEHV6nWB2yk8pyo0adR*.7kCMdnj", stripped: 0, videoBitRate: 1_200_000,
                       audioBitRate: 96_000)
        }
        let prepare: AttachmentSender.VideoPreparation = { _, probed, _, _ in
            while !release.value { try await Task.sleep(for: .milliseconds(2)) }
            FileManager.default.createFile(atPath: output.path, contents: nil)
            let handle = try FileHandle(forWritingTo: output)
            try handle.truncate(atOffset: bytes)
            try handle.close()
            return PreparedVideo(url: output, mime: "video/mp4", width: probed.width, height: probed.height,
                                 durationMs: probed.durationMs, blurhash: probed.blurhash, originalBytes: 1000,
                                 stripped: 0)
        }
        return (probe, prepare)
    }

    /// Photos and videos together keep the order picked and the limit of
    /// 10 (Review Focus 5); the movies past it are given up at once.
    func testMixedKeepsOrderAndLimit() async throws {
        let (preview, sender) = make()
        let copies = try movies(4)
        preview.add(files(8) + copies.map(PickedFile.movie))
        XCTAssertEqual(preview.items.count, 10)
        XCTAssertEqual(preview.items.map(\.kind), Array(repeating: .photo, count: 8) + [.video, .video])
        XCTAssertEqual(preview.items.suffix(2).map(\.source), Array(copies.prefix(2)))
        XCTAssertEqual(preview.remaining, 0)
        XCTAssertFalse(FileManager.default.fileExists(atPath: copies[2].path), "past the limit: removed")
        XCTAssertFalse(FileManager.default.fileExists(atPath: copies[3].path), "past the limit: removed")
        await sender.settle()
    }

    /// Under the large video: its duration and size, estimated until it is
    /// compressed, then the file's in C's units (F5).
    func testVideoMeta() async throws {
        for (bytes, ready) in [(UInt64(12_163_481), "1:42 · 12 Mo"), (10_276_045, "1:42 · 9,8 Mo")] {
            let release = FakeActive()
            release.value = false
            let fake = video(estimated: 12 << 20, bytes: bytes, release: release)
            let (preview, sender) = make(probe: fake.probe, prepare: fake.prepare)
            preview.add(movie: try movies(1)[0])
            await poll { preview.items.first?.probe != nil }
            let item = try XCTUnwrap(preview.items.first)
            XCTAssertEqual(item.size, CGSize(width: 1280, height: 720), "the probe's output size")
            XCTAssertEqual(try frenchMeta(preview, item), "1:42 · environ 12 Mo une fois compressée")
            release.value = true
            await sender.settle()
            let done = try XCTUnwrap(preview.items.first)
            guard case .ready = done.state else { return XCTFail("not ready") }
            XCTAssertEqual(try frenchMeta(preview, done), ready)
        }
    }

    /// The compressed size is read once, when first shown, and kept: no
    /// file read on every pass of the sheet (review M1).
    func testReadySizeReadOnce() async throws {
        let release = FakeActive()
        let fake = video(estimated: 12 << 20, bytes: 12_163_481, release: release)
        let (preview, sender) = make(probe: fake.probe, prepare: fake.prepare)
        preview.add(movie: try movies(1)[0])
        await sender.settle()
        let item = try XCTUnwrap(preview.items.first)
        guard case .ready(.video(let video)) = item.state else { return XCTFail("not ready") }
        XCTAssertEqual(try frenchMeta(preview, item), "1:42 · 12 Mo")
        try FileManager.default.removeItem(at: video.url)
        XCTAssertEqual(try frenchMeta(preview, item), "1:42 · 12 Mo", "kept, not read again")
    }

    /// The figures of the meta line are data, in Fira; its words are in
    /// the sans role (C-D-T8).
    func testMetaSetsOnlyItsFiguresInFira() throws {
        let meta = VideoMeta(text: "1:42 · environ 12 Mo une fois compressée", figures: ["1:42", "12 Mo"])
        let styled = meta.styled
        let fira = styled.runs.filter { $0.font == .bMeta }.map { String(styled[$0.range].characters) }
        XCTAssertEqual(fira, ["1:42", "12 Mo"])
        let words = styled.runs.filter { $0.font == .attachmentWords }.map { String(styled[$0.range].characters) }
        XCTAssertEqual(words, [" · environ ", " une fois compressée"])
    }

    func testPhotoHasNoMeta() async throws {
        let (preview, sender) = make()
        preview.add(files(1))
        await sender.settle()
        XCTAssertNil(try frenchMeta(preview, try XCTUnwrap(preview.items.first)))
    }

    /// Too large even compressed: shown failed, left out of the album; the
    /// others can still go.
    func testTooLargeVideoExcluded() async throws {
        let videos = FakeVideos()
        let (preview, sender) = make(videos: videos)
        let copy = try movies(1)[0]
        videos.tooLarge = [copy.lastPathComponent]
        preview.add(files(1) + [.movie(copy)])
        await sender.settle()
        let item = preview.items[1]
        XCTAssertTrue(item.state.isFailed)
        XCTAssertEqual(item.state, .failed(.tooLarge(.video)))
        XCTAssertNotNil(item.probe?.blurhash, "what its tile draws, its copy removed")
        XCTAssertTrue(preview.canSend)
        XCTAssertEqual(preview.album(contact: "b", replyTo: nil, ttlSecs: nil).items.map(\.kind), [.photo])
    }

    /// A video's bubble takes its size from the probe: nothing goes before.
    func testCannotSendBeforeProbe() async throws {
        let videos = FakeVideos(held: true)
        videos.probesHeld = true
        let (preview, sender) = make(videos: videos)
        preview.add(files(1) + [.movie(try movies(1)[0])])
        await poll { if case .ready = preview.items[0].state { true } else { false } }
        XCTAssertNil(preview.items[1].probe)
        XCTAssertEqual(preview.items[1].size, .zero)
        XCTAssertFalse(preview.canSend, "the video is not probed yet")
        videos.probesHeld = false
        await poll { preview.items[1].probe != nil }
        XCTAssertTrue(preview.canSend, "probed: it can go while it compresses")
        videos.releaseAll()
        await sender.settle()
    }

    /// What a tile draws (F12): the source while it compresses, the output
    /// once ready, the probe's BlurHash alone once failed (its copy is
    /// removed then).
    func testPictureSources() {
        let source = URL(fileURLWithPath: "/tmp/picked-x.mov")
        let probe = VideoProbe(durationMs: 3000, width: 1280, height: 720, estimatedBytes: 1,
                               blurhash: "LEHV6nWB2yk8pyo0adR*.7kCMdnj", stripped: 0, videoBitRate: 1, audioBitRate: nil)
        var item = PreviewItem(id: UUID(), kind: .video, size: .zero, source: source,
                               state: .preparing(progress: 0.4), probe: probe)
        XCTAssertEqual(PreviewPicture(item), PreviewPicture(item), "the progress is not in it")
        XCTAssertEqual(PreviewPicture(item).url, source)
        XCTAssertEqual(PreviewPicture(item).mime, "video/quicktime")
        let compressing = PreviewPicture(item)
        item.state = .preparing(progress: 0.8)
        XCTAssertEqual(PreviewPicture(item), compressing, "a tick does not restart the load")
        item.state = .failed(.tooLarge(.video))
        XCTAssertNil(PreviewPicture(item).url)
        XCTAssertEqual(PreviewPicture(item).blurhash, probe.blurhash, "the failed tile still draws")
        let output = URL(fileURLWithPath: "/tmp/out.mp4")
        item.state = .ready(.video(PreparedVideo(url: output, mime: "video/mp4", width: 1280, height: 720,
                                                 durationMs: 3000, blurhash: probe.blurhash, originalBytes: 1,
                                                 stripped: 0)))
        XCTAssertEqual(PreviewPicture(item).url, output)
        XCTAssertEqual(PreviewPicture(item).mime, "video/mp4")
    }

    /// VoiceOver says the state by kind (C-D-T7): a failed video is a video.
    func testSpokenState() throws {
        let fr = try bundle("fr")
        let locale = Locale(identifier: "fr")
        var video = PreviewItem(id: UUID(), kind: .video, size: .zero, source: nil,
                                state: .failed(.unreadable(.video)))
        XCTAssertEqual(video.spokenState(bundle: fr, locale: locale), "Impossible de préparer cette vidéo")
        video.state = .failed(.tooLarge(.video))
        XCTAssertEqual(video.spokenState(bundle: fr, locale: locale), "Cette vidéo dépasse 200 Mo, même compressée")
        video.state = .preparing(progress: 0.42)
        XCTAssertEqual(video.spokenState(bundle: fr, locale: locale)?
            .replacingOccurrences(of: "\u{202F}", with: " ").replacingOccurrences(of: "\u{00A0}", with: " "),
                       "préparation, 42 %")
        let photo = PreviewItem(id: UUID(), kind: .photo, size: .zero, source: nil, state: .preparing(progress: nil))
        XCTAssertNil(photo.spokenState(bundle: fr, locale: locale))
        XCTAssertEqual(PreviewItem(id: UUID(), kind: .photo, size: .zero, source: nil,
                                   state: .failed(.unreadable(.photo))).spokenState(bundle: fr, locale: locale),
                       "Impossible de préparer cette photo")
    }

    // MARK: Files

    /// A file is alone in its sheet: nothing more is added, its card says
    /// its type and size (binary, P8), and it can go once prepared.
    func testFileMode() async throws {
        let fake = FakeFiles(held: true)
        let (preview, sender) = make(files: fake, peek: FilePeek(name: "Rapport.pdf", bytes: 2_411_725))
        preview.add(document: URL(fileURLWithPath: "/tmp/Rapport.pdf"))
        XCTAssertTrue(preview.holdsFile)
        XCTAssertFalse(preview.canAdd)
        XCTAssertEqual(preview.remaining, 9)
        let item = try XCTUnwrap(preview.items.first)
        XCTAssertEqual(item.kind, .file)
        XCTAssertEqual(item.file, FilePeek(name: "Rapport.pdf", bytes: 2_411_725))
        XCTAssertEqual(item.state, .preparing(progress: nil))
        XCTAssertTrue(preview.canSend, "sent while copied, it waits for its copy as a photo does")

        let english = Locale(identifier: "en")
        let french = Locale(identifier: "fr")
        let meta = preview.fileMeta(of: item, bundle: try bundle("en"), locale: english)
        XCTAssertEqual(meta?.text, "PDF · 2.3 MB")
        XCTAssertEqual(meta?.figures, ["PDF", "2.3 MB"])
        XCTAssertEqual(preview.fileMeta(of: item, bundle: try bundle("fr"), locale: french)?.text
            .replacingOccurrences(of: "\u{00A0}", with: " ").replacingOccurrences(of: "\u{202F}", with: " "),
                       "PDF · 2,3 Mo")
        XCTAssertNil(preview.meta(of: item), "not a video's line")

        preview.add(files(1))
        preview.add(document: URL(fileURLWithPath: "/tmp/Autre.pdf"))
        XCTAssertEqual(preview.items.count, 1, "nothing more goes with a file")

        fake.release()
        await sender.settle()
        guard case .ready(.file)? = preview.items.first?.state else { return XCTFail("not prepared") }
        XCTAssertTrue(preview.canSend)

        let failing = FakeFiles()
        failing.error = FilePreparationError.unreadable
        let (failed, failedSender) = make(files: failing, peek: FilePeek(name: "Rapport.pdf", bytes: 10))
        failed.add(document: URL(fileURLWithPath: "/tmp/Rapport.pdf"))
        await failedSender.settle()
        XCTAssertEqual(failed.items.first?.state, .failed(.unreadable(.file)))
        XCTAssertFalse(failed.canSend)
    }

    /// The meta line: the size alone without an extension, the extension
    /// alone without a size; nothing for a photo.
    func testFileMetaParts() throws {
        let en = try bundle("en")
        let english = Locale(identifier: "en")
        let (preview, _) = make(files: FakeFiles(held: true), peek: FilePeek(name: "notes", bytes: 2_411_725))
        var item = PreviewItem(id: UUID(), kind: .file, size: .zero, source: nil, state: .preparing(progress: nil),
                               file: FilePeek(name: "notes", bytes: 2_411_725))
        XCTAssertEqual(preview.fileMeta(of: item, bundle: en, locale: english), VideoMeta(text: "2.3 MB", figures: ["2.3 MB"]))
        item.file = FilePeek(name: "scan.heic", bytes: nil)
        XCTAssertEqual(preview.fileMeta(of: item, bundle: en, locale: english), VideoMeta(text: "HEIC", figures: ["HEIC"]))
        item.state = .ready(.file(PreparedFile(url: URL(fileURLWithPath: "/tmp/x"), fileName: "scan.heic",
                                               mime: "image/heic", bytes: 900)))
        XCTAssertEqual(preview.fileMeta(of: item, bundle: en, locale: english)?.text, "HEIC · 1 KB",
                       "once copied, the copy's size")
        let photo = PreviewItem(id: UUID(), kind: .photo, size: .zero, source: nil, state: .preparing(progress: nil))
        XCTAssertNil(preview.fileMeta(of: photo, bundle: en, locale: english))
    }

    /// Over 200 MB by its peek: failed at once, never prepared, and it
    /// cannot go (OQ5, P9).
    func testOverLimitFileCannotSend() async {
        let fake = FakeFiles()
        let (preview, sender) = make(files: fake, peek: FilePeek(name: "Film.mov", bytes: 209_715_201))
        preview.add(document: URL(fileURLWithPath: "/tmp/Film.mov"))
        XCTAssertFalse(preview.canSend)
        XCTAssertEqual(preview.items.first?.state, .failed(.tooLarge(.file)))
        XCTAssertTrue(preview.holdsFile)
        await sender.settle()
        XCTAssertEqual(fake.calls, 0, "never prepared")
        XCTAssertFalse(preview.canSend)
        preview.remove(preview.items[0].id)
        XCTAssertFalse(preview.holdsFile)
        XCTAssertTrue(preview.items.isEmpty)
    }

    /// Exactly 200 MB is prepared.
    func testFileAtTheLimitIsPrepared() async {
        let fake = FakeFiles()
        let (preview, sender) = make(files: fake, peek: FilePeek(name: "Film.mov", bytes: 209_715_200))
        preview.add(document: URL(fileURLWithPath: "/tmp/Film.mov"))
        await sender.settle()
        XCTAssertEqual(fake.calls, 1)
        XCTAssertTrue(preview.canSend)
    }

    /// The camera's movie is a video of the preview.
    func testCameraMovie() async throws {
        let (preview, sender) = make()
        let copy = try movies(1)[0]
        preview.add(movie: copy)
        XCTAssertEqual(preview.items.first?.kind, .video)
        XCTAssertEqual(preview.items.first?.source, copy)
        XCTAssertEqual(preview.current, 0)
        await sender.settle()
        guard case .ready(.video)? = preview.items.first?.state else { return XCTFail("not prepared as a video") }
    }

    /// The camera's movie arriving once the sheet is closed is given up.
    func testCameraMovieAfterCloseIsGivenUp() async throws {
        let (preview, sender) = make()
        preview.discardAll()
        let copy = try movies(1)[0]
        preview.add(movie: copy)
        XCTAssertTrue(preview.items.isEmpty)
        XCTAssertFalse(FileManager.default.fileExists(atPath: copy.path))
        await sender.settle()
    }

    func testAddingTwelveKeepsTen() async {
        let (preview, sender) = make()
        preview.add(files(12))
        XCTAssertEqual(preview.items.count, 10)
        XCTAssertEqual(preview.remaining, 0)
        XCTAssertFalse(preview.canAdd)
        await sender.settle()
    }

    func testRemovingTheCurrentShowsThePreviousOne() async {
        let (preview, sender) = make()
        preview.add(files(3))
        preview.current = 2
        let removed = preview.items[2].id
        preview.remove(removed)
        XCTAssertEqual(preview.current, 1)
        XCTAssertEqual(preview.items.count, 2)
        XCTAssertNil(sender.state(of: removed), "given up in the sender too")
        await sender.settle()
    }

    /// A preparation that throws marks its item failed, as the sender says;
    /// another ready item can still go.
    func testFailedPreparationShowsFromTheSender() async {
        let preparations = FakePreparations()
        let (preview, sender) = make(preparations)
        let sources = files(2)
        preparations.failing = [sources[0].url.lastPathComponent]
        preview.add(sources)
        await sender.settle()
        XCTAssertEqual(preview.items[0].state, .failed(.unreadable(.photo)))
        guard case .ready = preview.items[1].state else { return XCTFail("the other is ready") }
        XCTAssertTrue(preview.canSend)
        let ready = preview.items[1].id
        XCTAssertEqual(preview.album(contact: "b", replyTo: nil, ttlSecs: nil).items.map(\.id), [ready],
                       "the failed one is left out")
    }

    func testCaptionOverTheLimitCannotSend() async {
        let (preview, sender) = make()
        preview.add(files(1))
        await sender.settle()
        preview.caption = String(repeating: "a", count: 4000)
        XCTAssertTrue(preview.canSend)
        preview.caption = String(repeating: "a", count: 4001)
        XCTAssertEqual(preview.captionBytes, 4001)
        XCTAssertFalse(preview.canSend)
    }

    /// The bubble's reserved size: the source's pixels as shown, so a
    /// photo stored sideways (orientation 6) is taller than wide.
    func testAddRecordsTheUprightPixelSize() async throws {
        let context = try XCTUnwrap(CGContext(data: nil, width: 3000, height: 2000, bitsPerComponent: 8, bytesPerRow: 0,
                                              space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                              bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue))
        let image = try XCTUnwrap(context.makeImage())
        let url = FileManager.default.temporaryDirectory.appending(path: "oriented-\(UUID().uuidString).jpg")
        addTeardownBlock { try? FileManager.default.removeItem(at: url) }
        let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, UTType.jpeg.identifier as CFString,
                                                                         1, nil))
        CGImageDestinationAddImage(destination, image, [kCGImagePropertyOrientation: 6] as CFDictionary)
        XCTAssertTrue(CGImageDestinationFinalize(destination))

        let (preview, sender) = make()
        preview.add([.image(url)])
        XCTAssertEqual(preview.items.first?.size, CGSize(width: 2000, height: 3000))
        preview.add(camera: cameraShot(30, 20), metadata: nil)
        XCTAssertEqual(preview.items.last?.size, CGSize(width: 30, height: 20))
        XCTAssertEqual(preview.current, 1, "the photo just added is shown")
        await sender.settle()
    }

    /// A pick still loading when the sheet goes: its files are given up,
    /// nothing joins the closed model.
    func testAddAfterCloseGivesTheFilesUp() async throws {
        let (preview, sender) = make()
        preview.add(files(1))
        preview.discardAll()
        XCTAssertTrue(preview.closed)
        let original = FileManager.default.temporaryDirectory.appending(path: "late-\(UUID().uuidString).jpg")
        try Data([1]).write(to: original)
        addTeardownBlock { try? FileManager.default.removeItem(at: original) }
        let late = try PickedImage.copy(original, into: try SharedPaths.preparing)
        preview.add([.image(late)])
        preview.add(camera: cameraShot(), metadata: nil)
        XCTAssertTrue(preview.items.isEmpty)
        XCTAssertFalse(FileManager.default.fileExists(atPath: late.path))
        await sender.settle()
    }

    /// Sent: the model is closed, and the sheet going away gives nothing up.
    func testAlbumHandsOverAndCloses() async {
        let (preview, sender) = make()
        preview.add(files(2))
        await sender.settle()
        let album = preview.album(contact: "b", replyTo: nil, ttlSecs: nil)
        preview.discardAll()
        XCTAssertTrue(preview.closed)
        for photo in album.items {
            guard case .ready? = sender.state(of: photo.id) else { return XCTFail("given up") }
        }
    }

    /// H-V7: the count says it is a limit, not a page (« 1 sur 10 max »).
    func testSelectionCountReadsAsALimit() throws {
        func bundle(_ lang: String) throws -> Bundle {
            try XCTUnwrap(Bundle.main.path(forResource: lang, ofType: "lproj").flatMap(Bundle.init(path:)))
        }
        XCTAssertEqual(SelectionCount.text(1, of: SendPreviewModel.maxItems, bundle: try bundle("fr"),
                                           locale: Locale(identifier: "fr")), "1 sur 10 max")
        XCTAssertEqual(SelectionCount.text(3, of: 10, bundle: try bundle("en"), locale: Locale(identifier: "en")),
                       "3 of 10 max")
    }

    /// The remove control's 44 pt target sits on the tile's corner and
    /// reaches outward: a tap on the tile's centre selects it.
    func testRemoveTargetLeavesTheTileCentre() {
        let frame = RemoveTarget.frame(tile: 56)
        XCTAssertEqual(frame.size, CGSize(width: 44, height: 44))
        XCTAssertFalse(frame.contains(CGPoint(x: 28, y: 28)))
        XCTAssertTrue(frame.contains(CGPoint(x: 54, y: 2)), "the corner")
        XCTAssertGreaterThan(frame.maxX, 56, "reaches past the tile")
        XCTAssertLessThan(frame.minY, 0)
        // The 24 pt glyph, centred in the target, stays clear of the next
        // tile 8 pt on (#134).
        XCTAssertLessThanOrEqual(frame.midX + 12, 56 + 8)
    }

    /// The preview reads a photo's size through the shared
    /// `PhotoPreparer.shownPixelSize`: orientation applied, zero when
    /// unreadable (Task 3 fix).
    func testPixelSizeIsTheSharedReader() throws {
        let dir = FileManager.default.temporaryDirectory.appending(path: "px-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: dir) }
        let context = try XCTUnwrap(CGContext(data: nil, width: 300, height: 200, bitsPerComponent: 8, bytesPerRow: 0,
                                              space: CGColorSpaceCreateDeviceRGB(),
                                              bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        context.setFillColor(red: 0.2, green: 0.4, blue: 0.6, alpha: 1)
        context.fill(CGRect(x: 0, y: 0, width: 300, height: 200))
        let sideways = dir.appending(path: "a.jpg")
        let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(sideways as CFURL,
                                                                        UTType.jpeg.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(destination, try XCTUnwrap(context.makeImage()),
                                   [kCGImagePropertyOrientation: 6] as CFDictionary)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        let garbage = dir.appending(path: "b")
        try Data(repeating: 7, count: 64).write(to: garbage)

        XCTAssertEqual(SendPreviewModel.pixelSize(of: sideways), CGSize(width: 200, height: 300))
        XCTAssertEqual(SendPreviewModel.pixelSize(of: sideways), PhotoPreparer.shownPixelSize(of: sideways))
        XCTAssertEqual(SendPreviewModel.pixelSize(of: garbage), .zero)
    }
}

/// What the mixed picker and the camera hand over (spec partie D, plan
/// Decisions "sources"): an item is a movie when one of its types is one.
final class PickedMediaTests: XCTestCase {
    func testIsMovie() {
        XCTAssertTrue(PickedMedia.isMovie([.quickTimeMovie]))
        XCTAssertTrue(PickedMedia.isMovie([.mpeg4Movie]))
        XCTAssertTrue(PickedMedia.isMovie([.movie, .image]))
        XCTAssertFalse(PickedMedia.isMovie([.heic]))
        XCTAssertFalse(PickedMedia.isMovie([.livePhoto, .heic]))
    }

    /// The camera's movie is copied off the main thread and the camera's
    /// file removed; a copy that fails is said, not taken for a cancel
    /// (C-D-T6).
    func testCameraMovieKeptOrNot() async throws {
        let dir = FileManager.default.temporaryDirectory.appending(path: "keep-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: dir) }
        let movie = dir.appending(path: "camera.mov")
        try Data([1, 2, 3]).write(to: movie)
        let onMain = FakeActive()
        guard case .movie(let copy) = await CameraResult.keep(movie, into: {
            onMain.value = Thread.isMainThread
            return dir
        }) else {
            return XCTFail("not kept")
        }
        XCTAssertEqual(try Data(contentsOf: copy), Data([1, 2, 3]))
        XCTAssertNotEqual(copy, movie)
        XCTAssertFalse(onMain.value, "copied off the main thread")
        XCTAssertFalse(FileManager.default.fileExists(atPath: movie.path), "the camera's file, with its location, goes")
        guard case .movieNotKept = await CameraResult.keep(dir.appending(path: "gone.mov"), into: { dir }) else {
            return XCTFail("a failed copy is said")
        }
        // A copy that fails removes the camera's file all the same.
        struct NoDir: Error {}
        let other = dir.appending(path: "other.mov")
        try Data([4]).write(to: other)
        guard case .movieNotKept = await CameraResult.keep(other, into: { throw NoDir() }) else {
            return XCTFail("a failed copy is said")
        }
        XCTAssertFalse(FileManager.default.fileExists(atPath: other.path))
    }

    /// An erase while a photo or a movie is copied: the copy goes with the
    /// rest, and nothing is handed over.
    @MainActor func testAnEraseGivesUpWhatIsBeingPicked() async throws {
        let dir = FileManager.default.temporaryDirectory.appending(path: "pick-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: dir) }
        func names() throws -> [String] { try FileManager.default.contentsOfDirectory(atPath: dir.path).sorted() }
        let router = AppRouter(start: .onboarding)
        let items = [PhotosPickerItem(itemIdentifier: "a"), PhotosPickerItem(itemIdentifier: "b")]
        var copied = 0, late: URL?
        let kept = await PickedMedia.load(items) { _ in .image(dir.appending(path: "no-erase")) }
        XCTAssertEqual(kept.files.count, 2)

        let (files, failed) = await PickedMedia.load(items) { _ in
            copied += 1
            let url = try! SharedPaths.preparing.appending(path: "picked-\(copied)")
            late = url
            // The erase ends while this one is being made.
            if copied == 1 { try? await router.eraseAndRestart { _ in } }
            // The erase took the folder; the late copy makes it again.
            try! FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try! Data([1]).write(to: url)
            XCTAssertTrue(FileManager.default.fileExists(atPath: url.path))
            return .image(url)
        }
        XCTAssertEqual(files, [])
        XCTAssertEqual(failed, 0)
        XCTAssertEqual(copied, 1, "the next one is not copied")
        XCTAssertFalse(FileManager.default.fileExists(atPath: try XCTUnwrap(late).path), "the copy outlives the erase")

        let movie = dir.appending(path: "camera.mov")
        try Data([1, 2, 3]).write(to: movie)
        guard case .movieNotKept = await CameraResult.keep(movie, into: { PickedCopies.giveUp(); return dir }) else {
            return XCTFail("the movie outlives the erase")
        }
        XCTAssertEqual(try names(), [])
    }

    /// What was copied for a preview when the erase began goes too.
    @MainActor func testAnEraseEmptiesThePreparingFolder() async throws {
        let copy = try SharedPaths.preparing.appending(path: "picked-\(UUID().uuidString).jpg")
        try await AppRouter(start: .onboarding).eraseAndRestart { _ in try Data([1]).write(to: copy) }
        XCTAssertFalse(FileManager.default.fileExists(atPath: copy.path))
    }

    /// Restricted (parental controls, a managed device) is not refused:
    /// Settings cannot allow it (#134).
    func testCameraAccessRestricted() {
        XCTAssertEqual(CameraAccess.of(.restricted), .restricted)
        XCTAssertEqual(CameraAccess.of(.denied), .denied)
    }
}
