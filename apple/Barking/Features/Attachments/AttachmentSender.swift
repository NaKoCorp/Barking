import BarkingKit
import CoreGraphics
import Foundation
import Observation
import UIKit

/// What a photo of the preview sheet comes from: a file (picked, copied
/// into `SharedPaths.preparing`) or the camera's image.
/// `@unchecked`: the camera's metadata is a `[String: Any]` read once by the
/// preparation and never written after the capture.
enum PreviewSource: @unchecked Sendable {
    case file(URL)
    case camera(UIImage, metadata: [String: Any]?)
}

/// A photo of the preview sheet: its id in `AttachmentSender`, the source's
/// pixel size, orientation applied (read as it is added, so a local bubble
/// in "Preparing" already has its final ratio), and its preparation.
struct PreviewItem: Identifiable, Equatable {
    let id: UUID
    let size: CGSize
    var state: State

    enum State: Equatable {
        case preparing
        case ready(PreparedPhoto)
        case failed
    }
}

/// An album sent from the preview sheet, not in the core yet: its photos in
/// the order chosen, what goes with them.
struct PendingAlbum: Identifiable {
    let id: UUID
    let contact: String
    var photos: [PreviewItem]
    let caption: String
    let replyTo: Int64?
    let ttlSecs: UInt32?
}

/// Prepares and sends photos for the whole app (plan, Decisions
/// "preparation runs in the app"; pre-flight F7, F17, F24): one preparation
/// queue, at most `concurrent` at a time for file and camera sources alike,
/// that goes on after the sheet or the conversation that asked is gone. A
/// sent album waits for its photos, then goes to the core inside a
/// background task, so that leaving the conversation or locking the screen
/// does not stop it.
@MainActor @Observable
final class AttachmentSender {
    /// Preparations running at once.
    static let concurrent = 2

    /// Why an album of a conversation was dropped, for it to say.
    enum Failure: Equatable {
        /// Every photo of the album failed its preparation.
        case notPrepared
        /// The core refused the album.
        case notSent
    }

    private let core: CoreService
    @ObservationIgnored private let prepare: @Sendable (PreviewSource) throws -> PreparedPhoto
    @ObservationIgnored private let background: @MainActor () -> (() -> Void)

    /// Each item's preparation, by `PreviewItem.id`.
    private var states: [UUID: PreviewItem.State] = [:]
    /// The albums sent and not in the core yet, in the order sent.
    private var albums: [PendingAlbum] = []
    /// The last failure of each conversation, until it is taken.
    private var failures: [String: Failure] = [:]
    /// The core's message id of each album it took, until its conversation
    /// takes it to hand its local row over (final review M5).
    @ObservationIgnored private var delivered: [UUID: Int64] = [:]

    @ObservationIgnored private var queue: [(id: UUID, source: PreviewSource)] = []
    @ObservationIgnored private var running = 0
    /// Items given up while their preparation ran: its output is removed.
    @ObservationIgnored private var discarded: Set<UUID> = []
    /// Albums whose core call has started.
    @ObservationIgnored private var delivering: Set<UUID> = []
    /// The end of each album's background task.
    @ObservationIgnored private var backgroundEnds: [UUID: () -> Void] = [:]
    /// Preparations and core calls under way, by item or album id.
    @ObservationIgnored private var inFlight: [UUID: Task<Void, Never>] = [:]

    init(core: CoreService,
         prepare: @escaping @Sendable (PreviewSource) throws -> PreparedPhoto = { source in
             switch source {
             case .file(let url): try PhotoPreparer.prepare(fileAt: url, into: SharedPaths.preparing)
             case .camera(let image, let metadata):
                 try PhotoPreparer.prepare(cameraImage: image, metadata: metadata, into: SharedPaths.preparing)
             }
         },
         background: @escaping @MainActor () -> (() -> Void) = { AttachmentSender.beginBackgroundTask() }) {
        self.core = core
        self.prepare = prepare
        self.background = background
    }

    // MARK: Preparation

    /// Queues the preparation of `source` as item `id`.
    func enqueue(_ source: PreviewSource, id: UUID, size: CGSize) {
        guard states[id] == nil else { return }
        states[id] = .preparing
        queue.append((id, source))
        pump()
    }

    func state(of id: UUID) -> PreviewItem.State? { states[id] }

    /// Gives up item `id` (removed from the sheet, or the sheet closed): a
    /// waiting one never starts, a running one's output is removed when it
    /// ends, a ready one's file is removed now.
    func discard(_ id: UUID) {
        if let at = queue.firstIndex(where: { $0.id == id }) {
            let source = queue.remove(at: at).source
            states[id] = nil
            Self.removePickedCopy(source)
            return
        }
        switch states[id] {
        case .preparing?: discarded.insert(id)
        case .ready(let photo)?: try? FileManager.default.removeItem(at: photo.url)
        case .failed?, nil: break
        }
        states[id] = nil
    }

    private func pump() {
        while running < Self.concurrent, !queue.isEmpty {
            let (id, source) = queue.removeFirst()
            running += 1
            let prepare = self.prepare
            inFlight[id] = Task {
                let result = await Task.detached(priority: .userInitiated) {
                    let result = Result(catching: { try prepare(source) })
                    // The picked copy is not needed any more, whatever came of it.
                    Self.removePickedCopy(source)
                    return result
                }.value
                self.finish(id, result)
            }
        }
    }

    private func finish(_ id: UUID, _ result: Result<PreparedPhoto, any Error>) {
        running -= 1
        inFlight[id] = nil
        if discarded.remove(id) != nil {
            if case .success(let photo) = result { try? FileManager.default.removeItem(at: photo.url) }
        } else {
            switch result {
            case .success(let photo): states[id] = .ready(photo)
            case .failure:
                states[id] = .failed
                dropFailed(id)
            }
        }
        advance()
        pump()
    }

    /// A picked file lives in `SharedPaths.preparing` only for its
    /// preparation (pre-flight F24); any other file is not ours to remove.
    nonisolated static func removePickedCopy(_ source: PreviewSource) {
        guard case .file(let url) = source, PickedImage.isCopy(url) else { return }
        try? FileManager.default.removeItem(at: url)
    }

    // MARK: Sending

    /// The albums of `contact` not in the core yet, each photo with its
    /// preparation now.
    func pending(for contact: String) -> [PendingAlbum] {
        albums.filter { $0.contact == contact }.map { album in
            var album = album
            album.photos = album.photos.map { photo in
                var photo = photo
                photo.state = states[photo.id] ?? .failed
                return photo
            }
            return album
        }
    }

    /// Why the last album of `contact` was dropped, if one was.
    func failure(for contact: String) -> Failure? { failures[contact] }

    /// The conversation said it: forgotten.
    func clearFailure(for contact: String) { failures[contact] = nil }

    /// The core's message id of album `id`, once it took it; given once.
    func takeDelivered(_ id: UUID) -> Int64? { delivered.removeValue(forKey: id) }

    /// Sends `album` once every photo is prepared: the failed ones are left
    /// out, and an album with none left is dropped and said.
    func send(_ album: PendingAlbum) {
        Haptic.send.play()
        backgroundEnds[album.id] = background()
        var album = album
        album.photos = album.photos.filter { photo in
            switch states[photo.id] {
            case .preparing?, .ready?: return true
            case .failed?, nil:
                states[photo.id] = nil
                return false
            }
        }
        albums.append(album)
        if album.photos.isEmpty {
            drop(album.id, failure: .notPrepared)
        } else {
            advance()
        }
    }

    /// Item `id` failed: it leaves its album, and an album left empty goes.
    private func dropFailed(_ id: UUID) {
        for index in albums.indices.reversed() where albums[index].photos.contains(where: { $0.id == id }) {
            albums[index].photos.removeAll { $0.id == id }
            states[id] = nil
            if albums[index].photos.isEmpty { drop(albums[index].id, failure: .notPrepared) }
        }
    }

    private func drop(_ albumId: UUID, failure: Failure?) {
        guard let index = albums.firstIndex(where: { $0.id == albumId }) else { return }
        let album = albums.remove(at: index)
        for photo in album.photos { states[photo.id] = nil }
        if let failure { failures[album.contact] = failure }
        delivering.remove(albumId)
        backgroundEnds.removeValue(forKey: albumId)?()
    }

    /// Starts the core call of every album whose photos are all prepared.
    private func advance() {
        for album in albums where !delivering.contains(album.id) {
            let prepared = album.photos.allSatisfy { photo in
                if case .preparing? = states[photo.id] { return false }
                return true
            }
            guard prepared else { continue }
            delivering.insert(album.id)
            let albumId = album.id
            inFlight[albumId] = Task {
                await self.deliver(albumId)
                self.inFlight[albumId] = nil
            }
        }
    }

    private func deliver(_ albumId: UUID) async {
        guard let album = albums.first(where: { $0.id == albumId }) else { return }
        let photos: [PreparedPhoto] = album.photos.compactMap {
            if case .ready(let photo)? = states[$0.id] { return photo }
            return nil
        }
        guard !photos.isEmpty else {
            drop(albumId, failure: .notPrepared)
            return
        }
        do {
            let id = try await core.sendAttachments(photos.map(\.input), to: album.contact,
                                                    caption: album.caption, replyTo: album.replyTo,
                                                    ttlSecs: album.ttlSecs)
            // The conversation keeps the local row until the core's shows.
            delivered[albumId] = id
            drop(albumId, failure: nil)
        } catch {
            for photo in photos { try? FileManager.default.removeItem(at: photo.url) }
            drop(albumId, failure: .notSent)
        }
    }

    /// Tests: waits until no preparation nor core call is under way.
    func settle() async {
        while let task = inFlight.values.first { await task.value }
    }

    // MARK: Background time

    /// Begins a background task for one send; the closure returned ends it,
    /// once (iOS's expiration ends it too).
    static func beginBackgroundTask() -> () -> Void {
        let task = SendBackgroundTask()
        return { task.end() }
    }
}

/// One background task, ended once: by the send or by iOS.
@MainActor
private final class SendBackgroundTask {
    private var id: UIBackgroundTaskIdentifier = .invalid

    init() {
        id = UIApplication.shared.beginBackgroundTask(withName: "send-attachments") { [weak self] in
            MainActor.assumeIsolated { self?.end() }
        }
    }

    func end() {
        guard id != .invalid else { return }
        UIApplication.shared.endBackgroundTask(id)
        id = .invalid
    }
}
