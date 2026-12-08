import Foundation
import UniformTypeIdentifiers

/// What a picked file says about itself before anything is copied: enough to
/// show its card and refuse it when it is over 200 MB.
public struct FilePeek: Sendable, Equatable {
    /// `FileName.clean` of its last path component.
    public let name: String?
    /// Its size, when the file system knows it.
    public let bytes: UInt64?

    public init(name: String?, bytes: UInt64?) {
        self.name = name
        self.bytes = bytes
    }
}

/// A file ready to send (spec partie F): its copy in the preparation
/// directory and what its reference says about it.
public struct PreparedFile: Sendable, Equatable {
    /// `<dir>/<UUID>`, no extension: the core moves it in.
    public let url: URL
    /// The picked name, cleaned (`FileName.clean`).
    public let fileName: String?
    /// `FilePreparer.mime(forName:)` of `fileName`.
    public let mime: String
    /// The copy's size.
    public let bytes: UInt64

    public init(url: URL, fileName: String?, mime: String, bytes: UInt64) {
        self.url = url
        self.fileName = fileName
        self.mime = mime
        self.bytes = bytes
    }

    /// What `sendAttachments` takes. Sent as is: nothing stripped.
    public var input: AttachmentInput {
        AttachmentInput(path: url.path, kind: .file, mime: mime, width: 0, height: 0,
                        durationMs: nil, waveform: nil, fileName: fileName, blurhash: nil,
                        originalBytes: bytes, stripped: 0)
    }
}

public enum FilePreparationError: Error, Equatable {
    /// Over `FilePreparer.maxBytes`.
    case tooLarge
    /// Not a regular file, missing, or the copy failed.
    case unreadable
    /// The copy ran out of disk.
    case noSpace
}

/// File preparation (plan partie F, Decisions "picker" and "MIME"; pre-flight
/// P6). The picked file is opened in place: its size is checked before any
/// copy, then it is copied as is, under a file coordinator that downloads an
/// iCloud placeholder first, into `<dir>/<UUID>`. The original is never
/// written, moved or deleted. Nonisolated and never on the main queue, so
/// the UI-test seed can wait on it from the main thread.
public enum FilePreparer {
    /// `MAX_ATTACHMENT_BYTES`, the core's limit: exactly this is accepted.
    public static let maxBytes: UInt64 = 209_715_200

    static let fallbackMime = "application/octet-stream"
    /// `MAX_MIME_LEN`, the core's limit.
    static let maxMimeBytes = 64

    /// The cleaned name and the size of `picked`, read inside its
    /// security-scoped access (a plain file URL has none, which is fine).
    public static func peek(_ picked: URL) -> FilePeek {
        let scoped = picked.startAccessingSecurityScopedResource()
        defer { if scoped { picked.stopAccessingSecurityScopedResource() } }
        var source = picked
        source.removeAllCachedResourceValues()
        let size = (try? source.resourceValues(forKeys: [.fileSizeKey]))?.fileSize
        return FilePeek(name: FileName.clean(picked.lastPathComponent), bytes: size.map { UInt64($0) })
    }

    /// The MIME sent for a file named `name`: its extension's preferred MIME
    /// type, kept only within the core's rule (at most 64 bytes of printable
    /// ASCII), else `application/octet-stream`.
    public static func mime(forName name: String?) -> String {
        guard let name,
              let ext = FileName.parts(name).ext,
              let mime = UTType(filenameExtension: ext)?.preferredMIMEType,
              !mime.isEmpty, mime.utf8.count <= maxMimeBytes,
              mime.utf8.allSatisfy({ (0x20...0x7E).contains($0) })
        else { return fallbackMime }
        return mime
    }

    /// Copies `picked` as is to `<dir>/<UUID>`, readable until the first
    /// unlock after a restart. In order: security-scoped access (a false
    /// result is not an error); not a regular file → `.unreadable`; a known
    /// size over `maxBytes` → `.tooLarge`, nothing copied; the coordinated
    /// copy; its size again; its protection. A full disk throws `.noSpace`,
    /// any other failure `.unreadable`, a cancelled task `CancellationError`.
    /// Nothing is left in `dir` on any throw.
    public static func prepare(_ picked: URL, into dir: URL) async throws -> PreparedFile {
        try await prepare(picked, into: dir) { from, to in
            try FileManager.default.copyItem(at: from, to: to)
        }
    }

    /// `prepare`, with `copy` run inside the coordinator's accessor on the
    /// URL it hands back (a test seam: it counts or holds the copy).
    static func prepare(_ picked: URL, into dir: URL,
                        copy: @escaping @Sendable (URL, URL) throws -> Void) async throws -> PreparedFile {
        let scoped = picked.startAccessingSecurityScopedResource()
        defer { if scoped { picked.stopAccessingSecurityScopedResource() } }

        var source = picked
        source.removeAllCachedResourceValues()
        let values: URLResourceValues
        do {
            values = try source.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey])
        } catch {
            throw FilePreparationError.unreadable
        }
        guard values.isRegularFile == true else { throw FilePreparationError.unreadable }
        if let size = values.fileSize, UInt64(size) > maxBytes { throw FilePreparationError.tooLarge }
        try Task.checkCancellation()

        let output = dir.appending(path: UUID().uuidString)
        var kept = false
        defer { if !kept { try? FileManager.default.removeItem(at: output) } }
        do {
            try await coordinatedCopy(of: picked, to: output, copy: copy)
        } catch {
            throw failure(error)
        }
        try Task.checkCancellation()

        let bytes: UInt64
        do {
            let size = try FileManager.default.attributesOfItem(atPath: output.path)[.size] as? NSNumber
            guard let size else { throw FilePreparationError.unreadable }
            bytes = size.uint64Value
            guard bytes <= maxBytes else { throw FilePreparationError.tooLarge }
            try SharedPaths.protect(output)
        } catch let error as FilePreparationError {
            throw error
        } catch {
            throw FilePreparationError.unreadable
        }
        kept = true
        let name = FileName.clean(picked.lastPathComponent)
        return PreparedFile(url: output, fileName: name, mime: mime(forName: name), bytes: bytes)
    }

    /// A coordinated read of `picked` (`.withoutChanges`), its accessor on a
    /// private serial queue, so no Swift concurrency thread waits while an
    /// iCloud file downloads. Cancelling the task cancels the coordination;
    /// a copy already under way finishes, and the caller then drops it.
    private static func coordinatedCopy(of picked: URL, to output: URL,
                                        copy: @escaping @Sendable (URL, URL) throws -> Void) async throws {
        let coordination = Coordination(picked)
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
                coordination.start { error in
                    if let error {
                        continuation.resume(throwing: error)
                    } else if coordination.isCancelled {
                        continuation.resume(throwing: CancellationError())
                    } else {
                        do {
                            try copy(coordination.readURL, output)
                            continuation.resume()
                        } catch {
                            continuation.resume(throwing: error)
                        }
                    }
                }
            }
        } onCancel: {
            coordination.cancel()
        }
    }

    /// What a failed coordinated copy becomes.
    private static func failure(_ error: Error) -> Error {
        if Task.isCancelled || error is CancellationError { return CancellationError() }
        let nsError = error as NSError
        if nsError.domain == NSCocoaErrorDomain {
            switch nsError.code {
            case CocoaError.userCancelled.rawValue: return CancellationError()
            case CocoaError.fileWriteOutOfSpace.rawValue: return FilePreparationError.noSpace
            default: break
            }
        }
        if nsError.domain == NSPOSIXErrorDomain, nsError.code == Int(ENOSPC) {
            return FilePreparationError.noSpace
        }
        return FilePreparationError.unreadable
    }
}

/// One coordinated read: the coordinator, its intent and its queue, shared
/// between the task and its cancel handler. `NSFileCoordinator.cancel()` is
/// thread-safe, and the other fields are set once, before sharing.
private final class Coordination: @unchecked Sendable {
    private let coordinator = NSFileCoordinator(filePresenter: nil)
    private let intent: NSFileAccessIntent
    private let queue: OperationQueue
    private let lock = NSLock()
    private var cancelled = false

    init(_ url: URL) {
        intent = .readingIntent(with: url, options: .withoutChanges)
        queue = OperationQueue()
        queue.maxConcurrentOperationCount = 1
        queue.qualityOfService = .userInitiated
    }

    /// The URL to read, as the coordinator hands it back.
    var readURL: URL { intent.url }

    var isCancelled: Bool { lock.withLock { cancelled } }

    func start(_ accessor: @escaping @Sendable (Error?) -> Void) {
        coordinator.coordinate(with: [intent], queue: queue, byAccessor: accessor)
    }

    func cancel() {
        lock.withLock { cancelled = true }
        coordinator.cancel()
    }
}
