import Foundation
import XCTest
@testable import BarkingKit

/// File preparation (plan partie F, Decisions "picker", "MIME"; pre-flight
/// P6): a picked file is checked against 200 MB before any copy, then copied
/// as is, under a file coordinator, into the preparation directory. Sources
/// are plain file URLs, as in the seed and the UI-test pick: no security
/// scope is granted, and that is not an error.
final class FilePreparerTests: XCTestCase {
    private var dir: URL!
    private var sources: URL!

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory.appending(path: "prep-\(UUID().uuidString)")
        sources = FileManager.default.temporaryDirectory.appending(path: "picked-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: sources, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: dir)
        try? FileManager.default.removeItem(at: sources)
    }

    // MARK: Sources

    /// `count` arbitrary bytes named `name`, outside `dir`.
    private func file(_ name: String, count: Int) throws -> URL {
        let url = sources.appending(path: name)
        let bytes = (0..<count).map { UInt8(truncatingIfNeeded: $0 &* 31 &+ 7) }
        try Data(bytes).write(to: url)
        return url
    }

    /// A sparse file of `size` bytes: nothing written, so a 200 MB fixture
    /// costs no disk.
    private func sparse(_ name: String, size: UInt64) throws -> URL {
        let url = sources.appending(path: name)
        XCTAssertTrue(FileManager.default.createFile(atPath: url.path, contents: nil))
        let handle = try FileHandle(forWritingTo: url)
        try handle.truncate(atOffset: size)
        try handle.close()
        return url
    }

    private func entries() throws -> [String] {
        try FileManager.default.contentsOfDirectory(atPath: dir.path)
    }

    /// The picked file's bytes and modification date.
    private func state(_ url: URL) throws -> (Data, Date?) {
        let date = try FileManager.default.attributesOfItem(atPath: url.path)[.modificationDate] as? Date
        return (try Data(contentsOf: url), date)
    }

    private func assertFails(_ expected: FilePreparationError, _ url: URL,
                             copy: (@Sendable (URL, URL) throws -> Void)? = nil,
                             file: StaticString = #filePath, line: UInt = #line) async {
        do {
            if let copy {
                _ = try await FilePreparer.prepare(url, into: dir, copy: copy)
            } else {
                _ = try await FilePreparer.prepare(url, into: dir)
            }
            XCTFail("prepared", file: file, line: line)
        } catch let error as FilePreparationError {
            XCTAssertEqual(error, expected, file: file, line: line)
        } catch {
            XCTFail("\(error)", file: file, line: line)
        }
    }

    // MARK: Tests

    func testPrepareCopiesAsIs() async throws {
        let picked = try file("Notes 2026.pdf", count: 3000)
        let prepared = try await FilePreparer.prepare(picked, into: dir)
        XCTAssertEqual(prepared.bytes, 3000)
        XCTAssertEqual(prepared.fileName, "Notes 2026.pdf")
        XCTAssertEqual(prepared.mime, "application/pdf")
        XCTAssertEqual(try Data(contentsOf: prepared.url), try Data(contentsOf: picked))
        XCTAssertEqual(prepared.url.deletingLastPathComponent().resolvingSymlinksInPath().path,
                       dir.resolvingSymlinksInPath().path)
        XCTAssertEqual(prepared.url.pathExtension, "")
        XCTAssertEqual(try entries(), [prepared.url.lastPathComponent])

        let input = prepared.input
        XCTAssertEqual(input.kind, .file)
        XCTAssertEqual(input.path, prepared.url.path)
        XCTAssertEqual(input.mime, "application/pdf")
        XCTAssertEqual(input.fileName, "Notes 2026.pdf")
        XCTAssertEqual(input.width, 0)
        XCTAssertEqual(input.height, 0)
        XCTAssertNil(input.durationMs)
        XCTAssertNil(input.waveform)
        XCTAssertNil(input.blurhash)
        XCTAssertEqual(input.originalBytes, 3000)
        XCTAssertEqual(input.stripped, 0)
    }

    func testCleansName() async throws {
        let picked = try file("a\u{202E}b.txt", count: 10)
        XCTAssertEqual(FilePreparer.peek(picked), FilePeek(name: "ab.txt", bytes: 10))
        let prepared = try await FilePreparer.prepare(picked, into: dir)
        XCTAssertEqual(prepared.fileName, "ab.txt")
        XCTAssertEqual(prepared.mime, "text/plain")
    }

    func testPeekMissing() {
        let missing = sources.appending(path: "gone.pdf")
        XCTAssertEqual(FilePreparer.peek(missing), FilePeek(name: "gone.pdf", bytes: nil))
    }

    /// Review Focus 2: exactly 200 MB is accepted.
    func testExactLimitAccepted() async throws {
        let picked = try sparse("big.bin", size: 209_715_200)
        XCTAssertEqual(FilePreparer.peek(picked).bytes, 209_715_200)
        let prepared = try await FilePreparer.prepare(picked, into: dir)
        XCTAssertEqual(prepared.bytes, 209_715_200)
        XCTAssertEqual(FilePreparer.maxBytes, 209_715_200)
    }

    /// One byte more is refused, and nothing is copied.
    func testRefusesOverLimitBeforeCopy() async throws {
        let picked = try sparse("big.bin", size: 209_715_201)
        let copies = CopyCounter()
        await assertFails(.tooLarge, picked) { from, to in
            copies.increment()
            try FileManager.default.copyItem(at: from, to: to)
        }
        XCTAssertEqual(copies.value, 0)
        XCTAssertEqual(try entries(), [])
    }

    /// A file that grows past the limit between the check and the copy is
    /// refused after the copy, and the copy goes.
    func testRefusesOverLimitAfterCopy() async throws {
        let picked = try file("a.bin", count: 10)
        await assertFails(.tooLarge, picked) { _, to in
            XCTAssertTrue(FileManager.default.createFile(atPath: to.path, contents: nil))
            let handle = try FileHandle(forWritingTo: to)
            try handle.truncate(atOffset: 209_715_201)
            try handle.close()
        }
        XCTAssertEqual(try entries(), [])
    }

    func testOriginalUntouched() async throws {
        let picked = try file("keep.pdf", count: 3000)
        let before = try state(picked)

        _ = try await FilePreparer.prepare(picked, into: dir)
        XCTAssertEqual(try state(picked).0, before.0)
        XCTAssertEqual(try state(picked).1, before.1)

        await assertFails(.unreadable, picked) { _, _ in throw CocoaError(.fileReadCorruptFile) }
        await assertFails(.noSpace, picked) { from, to in
            try FileManager.default.copyItem(at: from, to: to)
            throw CocoaError(.fileWriteOutOfSpace)
        }
        XCTAssertEqual(try state(picked).0, before.0)
        XCTAssertEqual(try state(picked).1, before.1)

        let big = try sparse("big.bin", size: 209_715_201)
        let bigBefore = try FileManager.default.attributesOfItem(atPath: big.path)
        await assertFails(.tooLarge, big)
        let bigAfter = try FileManager.default.attributesOfItem(atPath: big.path)
        XCTAssertEqual(bigAfter[.size] as? NSNumber, bigBefore[.size] as? NSNumber)
        XCTAssertEqual(bigAfter[.modificationDate] as? Date, bigBefore[.modificationDate] as? Date)
        XCTAssertEqual(try entries().count, 1, "only the successful copy")
    }

    func testUnreadable() async throws {
        let folder = sources.appending(path: "folder.pdf", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        await assertFails(.unreadable, folder)
        XCTAssertEqual(try entries(), [])

        await assertFails(.unreadable, sources.appending(path: "missing.pdf"))
        XCTAssertEqual(try entries(), [])
    }

    func testMime() {
        let docx = FilePreparer.mime(forName: "a.docx")
        XCTAssertLessThanOrEqual(docx.utf8.count, 64)
        XCTAssertTrue(docx.utf8.allSatisfy { (0x20...0x7E).contains($0) })
        XCTAssertEqual(FilePreparer.mime(forName: "a.zzzz"), "application/octet-stream")
        XCTAssertEqual(FilePreparer.mime(forName: nil), "application/octet-stream")
        XCTAssertEqual(FilePreparer.mime(forName: "README"), "application/octet-stream")
        XCTAssertEqual(FilePreparer.mime(forName: "Photo.JPG"), "image/jpeg")
    }

    /// P6: a copy cancelled while it runs leaves nothing and reads as a
    /// discard (`CancellationError`), not a failure.
    func testCancelStopsCopy() async throws {
        let picked = try file("slow.pdf", count: 3000)
        let started = expectation(description: "copy started")
        let release = DispatchSemaphore(value: 0)
        // Whatever fails below, the held copy never blocks its queue for
        // good (a second signal is harmless).
        defer { release.signal() }
        let task = Task { [dir] in
            try await FilePreparer.prepare(picked, into: dir!) { from, to in
                try FileManager.default.copyItem(at: from, to: to)
                started.fulfill()
                release.wait()
            }
        }
        await fulfillment(of: [started], timeout: 10)
        XCTAssertEqual(try entries().count, 1, "the copy is under way")
        task.cancel()
        release.signal()
        do {
            _ = try await task.value
            XCTFail("prepared")
        } catch is CancellationError {
        } catch {
            XCTFail("\(error)")
        }
        XCTAssertEqual(try entries(), [])
        XCTAssertTrue(FileManager.default.fileExists(atPath: picked.path))
    }

    /// A task cancelled before its copy starts copies nothing.
    func testCancelledBeforeCopy() async throws {
        let picked = try file("a.pdf", count: 10)
        let copies = CopyCounter()
        let task = Task { [dir] in
            withUnsafeCurrentTask { $0?.cancel() }
            return try await FilePreparer.prepare(picked, into: dir!) { from, to in
                copies.increment()
                try FileManager.default.copyItem(at: from, to: to)
            }
        }
        do {
            _ = try await task.value
            XCTFail("prepared")
        } catch is CancellationError {
        } catch {
            XCTFail("\(error)")
        }
        XCTAssertEqual(copies.value, 0)
        XCTAssertEqual(try entries(), [])
    }

    func testProtection() async throws {
        let picked = try file("a.pdf", count: 10)
        let prepared = try await FilePreparer.prepare(picked, into: dir)
        // The simulator has no data protection and reports no class; a
        // device reports the one `protect` set (device check in Task 8).
        let protection = try FileManager.default.attributesOfItem(atPath: prepared.url.path)[.protectionKey]
            as? FileProtectionType
        #if targetEnvironment(simulator)
        XCTAssertTrue(protection == nil || protection == .completeUntilFirstUserAuthentication)
        #else
        XCTAssertEqual(protection, .completeUntilFirstUserAuthentication)
        #endif
    }
}

/// Counts calls from any thread.
private final class CopyCounter: @unchecked Sendable {
    private let lock = NSLock()
    private var count = 0

    var value: Int { lock.withLock { count } }

    func increment() { lock.withLock { count += 1 } }
}
