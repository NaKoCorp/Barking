import AVFoundation
import XCTest
@testable import Barking
@testable import BarkingKit

/// The poster frame of a video (plan Task 2, Decisions "poster frame" and
/// "faststart and the recipient's early thumbnail"): at min(1 s, half the
/// duration), upright, from a file without an extension whatever its MIME
/// says, and from a received head that is only half there.
final class VideoPosterTests: XCTestCase {
    private var dir: URL!

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory.appending(path: "poster-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: dir)
    }

    func testTimeRule() {
        func seconds(_ value: Double) -> Double {
            VideoPoster.time(duration: CMTime(seconds: value, preferredTimescale: 600)).seconds
        }
        XCTAssertEqual(seconds(10), 1, accuracy: 1e-9)
        XCTAssertEqual(seconds(1.2), 0.6, accuracy: 1e-9)
        XCTAssertEqual(seconds(0), 0, accuracy: 1e-9)
    }

    func testMimeOptions() {
        func mime(_ given: String) -> String? {
            VideoPoster.options(mime: given)[AVURLAssetOverrideMIMETypeKey] as? String
        }
        XCTAssertEqual(mime("text/html"), "video/mp4")
        XCTAssertEqual(mime("video/quicktime"), "video/quicktime")
        XCTAssertEqual(mime("video/mp4"), "video/mp4")
    }

    func testPosterUpright() async throws {
        var options = VideoFixture.Options()
        options.transform = CGAffineTransform(rotationAngle: .pi / 2)
        let url = try await VideoFixture.write(options, to: dir)
        let poster = try await VideoPoster.image(url: url, mime: "video/quicktime", maxPixel: 320)
        XCTAssertGreaterThan(poster.height, poster.width)
        XCTAssertLessThanOrEqual(max(poster.width, poster.height), 320)
    }

    /// The core stores a received file without an extension.
    func testPosterWithoutExtension() async throws {
        let source = try await VideoFixture.write(to: dir)
        let file = dir.appending(path: "file")
        try FileManager.default.copyItem(at: source, to: file)
        let poster = try await VideoPoster.image(url: file, mime: "video/mp4", maxPixel: 320)
        XCTAssertLessThanOrEqual(max(poster.width, poster.height), 320)
        _ = try await VideoPoster.image(url: file, mime: "text/html", maxPixel: 320)
    }

    /// A received video's head (F8): chunk 0 written, the rest zeros or not
    /// there at all. `moov` and the first second are at the start.
    func testPosterFromHead() async throws {
        var options = VideoFixture.Options()
        options.size = CGSize(width: 1280, height: 720)
        options.seconds = 12
        options.noise = true
        options.faststart = true
        let source = try await VideoFixture.write(options, to: dir)
        let data = try Data(contentsOf: source)
        XCTAssertEqual(try topLevelAtoms(data).filter { $0 == "moov" || $0 == "mdat" }, ["moov", "mdat"])
        let half = data.count / 2

        let zeroed = dir.appending(path: "zeroed")
        var tail = data
        tail.replaceSubrange(half..<data.count, with: Data(count: data.count - half))
        try tail.write(to: zeroed)
        let first = try await VideoPoster.image(url: zeroed, mime: "video/mp4", maxPixel: 320)
        XCTAssertEqual(max(first.width, first.height), 320)

        let truncated = dir.appending(path: "truncated")
        try data.prefix(half).write(to: truncated)
        let second = try await VideoPoster.image(url: truncated, mime: "video/mp4", maxPixel: 320)
        XCTAssertEqual(max(second.width, second.height), 320)
    }

    /// A poster that fails (the file is not there yet) is tried again.
    func testPosterCacheRetriesFailure() async throws {
        let images = AttachmentImages()
        let path = dir.appending(path: "later").path
        let missing = await images.poster(path: path, mime: "video/mp4", maxPixel: 200)
        XCTAssertNil(missing)
        let source = try await VideoFixture.write(to: dir)
        try FileManager.default.moveItem(at: source, to: URL(fileURLWithPath: path))
        let poster = await images.poster(path: path, mime: "video/mp4", maxPixel: 200)
        XCTAssertNotNil(poster)
    }

    /// What AVFoundation cannot read fails at once, with no poster.
    func testPosterOfGarbageAndEmptyFiles() async throws {
        let html = dir.appending(path: "page")
        try Data("<html><body>not a video</body></html>".utf8).write(to: html)
        let empty = dir.appending(path: "empty")
        try Data().write(to: empty)
        let images = AttachmentImages()
        for file in [html, empty] {
            do {
                _ = try await VideoPoster.image(url: file, mime: "video/mp4", maxPixel: 200)
                XCTFail("a file that is not a video has no poster")
            } catch {}
            let poster = await images.poster(path: file.path, mime: "video/mp4", maxPixel: 200)
            XCTAssertNil(poster)
        }
    }

    /// A poster is served from the cache the second time, and decoded
    /// again once its file's pictures are evicted.
    func testPosterServedFromCacheUntilEvicted() async throws {
        let images = AttachmentImages()
        let url = try await VideoFixture.write(to: dir)
        let first = await images.poster(path: url.path, mime: "video/mp4", maxPixel: 200)
        try FileManager.default.removeItem(at: url)
        let second = await images.poster(path: url.path, mime: "video/mp4", maxPixel: 200)
        XCTAssertNotNil(first)
        XCTAssertTrue(second === first, "served from the cache, the file is gone")
        await images.evict(paths: [url.path])
        let third = await images.poster(path: url.path, mime: "video/mp4", maxPixel: 200)
        XCTAssertNil(third, "evicted: decoded again, and the file is gone")
    }

    /// The types of the top-level atoms, walked from offset 0.
    private func topLevelAtoms(_ data: Data) throws -> [String] {
        var types: [String] = []
        var offset = 0
        while offset + 8 <= data.count {
            var size = data[offset..<offset + 4].reduce(0) { $0 << 8 | Int($1) }
            let type = String(decoding: data[offset + 4..<offset + 8], as: UTF8.self)
            if size == 1, offset + 16 <= data.count {
                size = data[offset + 8..<offset + 16].reduce(0) { $0 << 8 | Int($1) }
            }
            types.append(type)
            guard size >= 8 else { break }
            offset += size
        }
        return types
    }
}
