import BarkingKit
import CoreTransferable
import Foundation
import Photos
import SwiftUI
import UniformTypeIdentifiers

/// A received photo or video handed to the share sheet (spec partie C and
/// D, plan Decisions "share"): a temporary copy named
/// `Barking <date>.<jpg|gif|mp4|mov>`, never the internal attachments path
/// and never a name from the message. The copy is the received file as is
/// (already stripped by the sender): nothing is added to it. It lives in
/// `SharedPaths.preparing`, in a folder of its own, and goes when the
/// viewer closes (`removeCopies`) or at the next launch.
struct ExportedPhoto: Transferable {
    let source: URL
    /// `image/jpeg`, `image/gif`, `video/mp4` or `video/quicktime` (the
    /// viewer's page allowlists it); any other exports nothing. Each
    /// representation goes by the exact MIME, so that a video never goes
    /// out as a JPEG (F22).
    let mime: String
    let date: Date

    /// Each exported MIME's extension.
    private static let extensions = [
        "image/jpeg": "jpg", "image/gif": "gif", "video/mp4": "mp4", "video/quicktime": "mov",
    ]

    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(exportedContentType: .jpeg) { photo in
            try SentTransferredFile(photo.copy(), allowAccessingOriginalFile: false)
        }
        .exportingCondition { $0.mime == "image/jpeg" }
        FileRepresentation(exportedContentType: .gif) { photo in
            try SentTransferredFile(photo.copy(), allowAccessingOriginalFile: false)
        }
        .exportingCondition { $0.mime == "image/gif" }
        FileRepresentation(exportedContentType: .mpeg4Movie) { video in
            try SentTransferredFile(video.copy(), allowAccessingOriginalFile: false)
        }
        .exportingCondition { $0.mime == "video/mp4" }
        FileRepresentation(exportedContentType: .quickTimeMovie) { video in
            try SentTransferredFile(video.copy(), allowAccessingOriginalFile: false)
        }
        .exportingCondition { $0.mime == "video/quicktime" }
    }

    /// `Barking 2026-12-07 14.03.09.jpg`, in the POSIX locale (no colon:
    /// not valid in a file name on every system).
    static func fileName(mime: String, date: Date, timeZone: TimeZone = .current) -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.calendar = Calendar(identifier: .gregorian)
        formatter.timeZone = timeZone
        formatter.dateFormat = "yyyy-MM-dd HH.mm.ss"
        return "Barking \(formatter.string(from: date)).\(extensions[mime] ?? "jpg")"
    }

    /// Folders of the copies made since the viewer opened.
    private static let copies = Copies()

    private final class Copies: @unchecked Sendable {
        private let lock = NSLock()
        private var folders: [URL] = []

        func add(_ url: URL) { lock.withLock { folders.append(url) } }
        func take() -> [URL] { lock.withLock { defer { folders = [] }; return folders } }
    }

    /// The temporary copy, in a folder of its own so that two shares in the
    /// same second never collide. Internal for tests.
    func copy() throws -> URL {
        let folder = try SharedPaths.preparing.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        Self.copies.add(folder)
        let target = folder.appending(path: Self.fileName(mime: mime, date: date))
        try FileManager.default.copyItem(at: source, to: target)
        return target
    }

    /// Deletes the copies made so far: the share sheet is over.
    static func removeCopies() {
        for folder in copies.take() { try? FileManager.default.removeItem(at: folder) }
    }
}

/// Saving a received photo or video to the library (spec partie C and D):
/// add-only permission, asked at the first save, never read access.
enum PhotoSaver {
    enum Outcome: Equatable { case saved, denied, failed }

    static func save(
        fileAt url: URL, mime: String,
        authorize: () async -> PHAuthorizationStatus = { await PHPhotoLibrary.requestAuthorization(for: .addOnly) },
        perform: (URL, String) async throws -> Void = PhotoSaver.addToLibrary
    ) async -> Outcome {
        switch await authorize() {
        case .authorized, .limited: break
        default: return .denied
        }
        do {
            try await perform(url, mime)
            return .saved
        } catch {
            return .failed
        }
    }

    /// Photos refuses the stored file (PHPhotosErrorDomain 3302): it has
    /// no extension, whatever type it is given. A copy named `.jpg`,
    /// `.gif`, `.mp4` or `.mov` goes in instead (`withLibraryCopy`).
    static func addToLibrary(fileAt url: URL, mime: String) async throws {
        let (resourceType, type) = resource(mime: mime)
        try await withLibraryCopy(of: url, mime: mime) { copy in
            let options = PHAssetResourceCreationOptions()
            options.uniformTypeIdentifier = type.identifier
            options.shouldMoveFile = true
            try await PHPhotoLibrary.shared().performChanges {
                PHAssetCreationRequest.forAsset().addResource(with: resourceType, fileURL: copy, options: options)
            }
        }
    }

    /// The library resource for `mime`: a video of its type, a GIF, or
    /// else a JPEG.
    static func resource(mime: String) -> (PHAssetResourceType, UTType) {
        switch mime {
        case "video/mp4": (.video, .mpeg4Movie)
        case "video/quicktime": (.video, .quickTimeMovie)
        case "image/gif": (.photo, .gif)
        default: (.photo, .jpeg)
        }
    }

    /// Runs `body` with a copy of `url` named `libraryName(mime:)`, made
    /// writable (the core keeps its files read-only, and the library moves
    /// the copy rather than copying it again), in a folder of its own in
    /// `parent`, removed after `body` whether it succeeded or threw. By
    /// default `parent` is `SharedPaths.preparing`, protected and out of
    /// backups like the file itself, never the bare temporary directory.
    static func withLibraryCopy(of url: URL, mime: String, in parent: URL? = nil,
                                _ body: (URL) async throws -> Void) async throws {
        let folder = try (parent ?? SharedPaths.preparing).appending(path: UUID().uuidString, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let copy = folder.appending(path: libraryName(mime: mime))
        try FileManager.default.copyItem(at: url, to: copy)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: copy.path)
        try await body(copy)
    }

    /// The copy's name: its extension is what Photos checks.
    static func libraryName(mime: String) -> String {
        switch mime {
        case "video/mp4": "Video.mp4"
        case "video/quicktime": "Video.mov"
        case "image/gif": "Photo.gif"
        default: "Photo.jpg"
        }
    }
}
