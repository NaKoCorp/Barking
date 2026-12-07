import BarkingKit
import CoreTransferable
import Foundation
import Photos
import SwiftUI
import UniformTypeIdentifiers

/// A received photo handed to the share sheet (spec partie C, plan
/// Decisions "share"): a temporary copy named `Barking <date>.<jpg|gif>`,
/// never the internal attachments path and never a name from the message.
/// The copy is the received file as is (already stripped by the sender):
/// nothing is added to it. It lives in `SharedPaths.preparing`, in a folder
/// of its own, and goes when the viewer closes (`removeCopies`) or at the
/// next launch.
struct ExportedPhoto: Transferable {
    let source: URL
    let mime: String
    let date: Date

    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(exportedContentType: .jpeg) { photo in
            try SentTransferredFile(photo.copy(), allowAccessingOriginalFile: false)
        }
        .exportingCondition { $0.mime != "image/gif" }
        FileRepresentation(exportedContentType: .gif) { photo in
            try SentTransferredFile(photo.copy(), allowAccessingOriginalFile: false)
        }
        .exportingCondition { $0.mime == "image/gif" }
    }

    /// `Barking 2026-12-07 14.03.09.jpg`, in the POSIX locale (no colon:
    /// not valid in a file name on every system).
    static func fileName(mime: String, date: Date, timeZone: TimeZone = .current) -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.calendar = Calendar(identifier: .gregorian)
        formatter.timeZone = timeZone
        formatter.dateFormat = "yyyy-MM-dd HH.mm.ss"
        return "Barking \(formatter.string(from: date)).\(mime == "image/gif" ? "gif" : "jpg")"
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
    /// same second never collide.
    private func copy() throws -> URL {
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

/// Saving a received photo to the library (spec partie C): add-only
/// permission, asked at the first save, never read access.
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
    /// no extension, whatever type it is given. A copy named `.jpg` or
    /// `.gif` goes in instead (`withLibraryCopy`).
    static func addToLibrary(fileAt url: URL, mime: String) async throws {
        try await withLibraryCopy(of: url, mime: mime) { copy in
            let options = PHAssetResourceCreationOptions()
            options.uniformTypeIdentifier = (mime == "image/gif" ? UTType.gif : UTType.jpeg).identifier
            options.shouldMoveFile = true
            try await PHPhotoLibrary.shared().performChanges {
                PHAssetCreationRequest.forAsset().addResource(with: .photo, fileURL: copy, options: options)
            }
        }
    }

    /// Runs `body` with a copy of `url` named `libraryName(mime:)`, made
    /// writable (the core keeps its files read-only, and the library moves
    /// the copy rather than copying it again), in a folder of its own in
    /// `parent`, removed after `body` whether it succeeded or threw.
    static func withLibraryCopy(of url: URL, mime: String,
                                in parent: URL = FileManager.default.temporaryDirectory,
                                _ body: (URL) async throws -> Void) async throws {
        let folder = parent.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let copy = folder.appending(path: libraryName(mime: mime))
        try FileManager.default.copyItem(at: url, to: copy)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: copy.path)
        try await body(copy)
    }

    /// The copy's name: its extension is what Photos checks.
    static func libraryName(mime: String) -> String { mime == "image/gif" ? "Photo.gif" : "Photo.jpg" }
}
