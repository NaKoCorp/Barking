import BarkingKit
import CoreGraphics
import Foundation
import Observation
import Synchronization
import UIKit

/// What an item of the preview sheet comes from: a picked photo file or
/// movie (copied into `SharedPaths.preparing`), the camera's photo, or a
/// document picked in place (the user's own file, never ours to remove).
/// `@unchecked`: the camera's metadata is a `[String: Any]` read once by the
/// preparation and never written after the capture.
enum PreviewSource: @unchecked Sendable {
    case file(URL)
    case camera(UIImage, metadata: [String: Any]?)
    case movie(URL)
    case document(URL)

    var kind: AttachmentKind {
        switch self {
        case .movie: .video
        case .document: .file
        case .file, .camera: .photo
        }
    }

    /// The file it comes from; nil for the camera's photo.
    var url: URL? {
        switch self {
        case .file(let file), .movie(let file), .document(let file): file
        case .camera: nil
        }
    }
}

/// An item ready to send: its file in `SharedPaths.preparing` and what its
/// reference says.
enum PreparedItem: Sendable, Equatable {
    case photo(PreparedPhoto)
    case video(PreparedVideo)
    case voice(PreparedVoice)
    case file(PreparedFile)

    var input: AttachmentInput {
        switch self {
        case .photo(let photo): photo.input
        case .video(let video): video.input
        case .voice(let voice): voice.input
        case .file(let file): file.input
        }
    }

    var url: URL {
        switch self {
        case .photo(let photo): photo.url
        case .video(let video): video.url
        case .voice(let voice): voice.url
        case .file(let file): file.url
        }
    }

    /// Nil for a voice and a file: they have no picture.
    var blurhash: String? {
        switch self {
        case .photo(let photo): photo.blurhash
        case .video(let video): video.blurhash
        case .voice, .file: nil
        }
    }

    var kind: AttachmentKind {
        switch self {
        case .photo: .photo
        case .video: .video
        case .voice: .voice
        case .file: .file
        }
    }
}

/// Why an item cannot be sent.
enum PreparationFailure: Equatable {
    /// Its source could not be read or written as that kind (a photo's
    /// every error reads so, F32).
    case unreadable(AttachmentKind)
    /// Over 200 MiB: a video by its estimate or once compressed, a file
    /// by its size.
    case tooLarge(AttachmentKind)
    /// No room to write a video's compressed file or a file's copy.
    case noSpace(AttachmentKind)

    /// What the preview and the conversation say of it.
    func message(bundle: Bundle = .main, locale: Locale = .current) -> String {
        switch self {
        case .unreadable(.video): String(localized: "Couldn’t prepare this video", bundle: bundle, locale: locale)
        case .unreadable(.voice): String(localized: "Couldn’t record the voice message", bundle: bundle, locale: locale)
        case .unreadable(.file): String(localized: "Couldn’t read this file", bundle: bundle, locale: locale)
        case .unreadable: String(localized: "Couldn’t prepare this photo", bundle: bundle, locale: locale)
        case .tooLarge(.file): String(localized: "This file is over 200 MB", bundle: bundle, locale: locale)
        case .tooLarge: String(localized: "This video is over 200 MB, even compressed", bundle: bundle, locale: locale)
        case .noSpace(.file): String(localized: "Not enough space for this file", bundle: bundle, locale: locale)
        case .noSpace: String(localized: "Not enough space to prepare this video", bundle: bundle, locale: locale)
        }
    }
}

/// An item of the preview sheet: its id in `AttachmentSender`, its kind, the
/// source's pixel size, orientation applied (read as it is added, so a local
/// bubble in "Preparing" already has its final ratio), the picked or filmed
/// file it comes from (nil for a camera photo: what the preview draws a
/// video's poster from until its output exists, F12), its preparation and,
/// for a video, its probe; for a file, what its peek read (its name and
/// size, before any copy).
struct PreviewItem: Identifiable, Equatable {
    let id: UUID
    let kind: AttachmentKind
    let size: CGSize
    let source: URL?
    var state: State
    var probe: VideoProbe?
    /// A `var` with a default, so the memberwise init keeps it (P9).
    var file: FilePeek? = nil

    enum State: Equatable {
        /// Being prepared: a video's compression progress (0 while it
        /// waits or after an interruption), nil for a photo.
        case preparing(progress: Double?)
        case ready(PreparedItem)
        case failed(PreparationFailure)

        var isFailed: Bool {
            if case .failed = self { return true }
            return false
        }
    }
}

/// An album sent from the preview sheet, not in the core yet: its items in
/// the order chosen, what goes with them.
struct PendingAlbum: Identifiable {
    let id: UUID
    let contact: String
    var items: [PreviewItem]
    let caption: String
    let replyTo: Int64?
    let ttlSecs: UInt32?
    /// Every item is prepared and the core call has started: it can no
    /// longer be cancelled.
    var handedOver = false
}

/// Whether the app is active, readable from any thread (F1): the video
/// writer's queue asks it after a failure, and `UIApplication` is main-actor
/// only. The sender sets it from the app's state notifications.
final class ActiveFlag: Sendable {
    private let value: Mutex<Bool>

    init(_ value: Bool) { self.value = Mutex(value) }

    var isActive: Bool { value.withLock { $0 } }

    func set(_ active: Bool) { value.withLock { $0 = active } }
}

/// Prepares and sends photos and videos for the whole app (plan, Decisions
/// "preparation runs in the app", "probe first, then compression",
/// "background"; pre-flight F1, F2, F7, F16, F17, F24). Photos go through a
/// lane of `concurrent`; a video is probed at once, outside any lane, then
/// compressed in a lane of `concurrentVideos`; both go on after the sheet or
/// the conversation that asked is gone. A compression holds a background
/// task. iOS taking that time back, or the encoder stopped while the app is
/// not active, interrupts it: never failed, it goes back to the front of its
/// lane at 0 and starts again at the next `didBecomeActive` (on a device, a
/// compression in the background may never get the GPU it needs, F16). A
/// sent album waits for its items, then goes to the core inside a background
/// task of its own, so that leaving the conversation or locking the screen
/// does not stop it. On iOS 26, an album sent while its video compresses
/// also asks for continued processing (`ContinuedCompression`), whose expiry
/// interrupts that compression the same way. A file is copied as is,
/// outside both lanes, at once (plan partie F, Decisions "send shape").
@MainActor @Observable
final class AttachmentSender {
    /// Photo preparations running at once.
    static let concurrent = 2
    /// Video compressions running at once, app-wide: one hardware encoder.
    static let concurrentVideos = 1
    /// The background tasks' names: an album's send, a video's compression.
    /// Restarts in a row of a video interrupted while the app is active,
    /// before it fails as unreadable.
    static let maxRestarts = 3
    static let sendTask = "send-attachments"
    static let compressTask = "compress-video"

    /// Compresses a probed movie: the source, its probe, whether the app is
    /// active (asked from the writer's queue), and its progress.
    typealias VideoPreparation = @Sendable (_ source: URL, _ probe: VideoProbe,
                                            _ isActive: @escaping @Sendable () -> Bool,
                                            _ progress: @escaping @Sendable (Double) -> Void) async throws
        -> PreparedVideo

    /// Why an album of a conversation was dropped, for it to say.
    enum Failure: Equatable {
        /// Every item of the album failed its preparation; the reason is
        /// the last one's.
        case notPrepared(PreparationFailure)
        /// The core refused the album.
        case notSent
    }

    private let core: CoreService
    @ObservationIgnored private let preparePhoto: @Sendable (PreviewSource) throws -> PreparedPhoto
    @ObservationIgnored private let probeVideo: @Sendable (URL) async throws -> VideoProbe
    @ObservationIgnored private let prepareVideo: VideoPreparation
    @ObservationIgnored private let prepareFile: @Sendable (URL) async throws -> PreparedFile
    /// Begins a background task of a name (`sendTask`, `compressTask`).
    @ObservationIgnored private let background: @MainActor (_ name: String,
                                                            _ onExpire: @escaping @MainActor () -> Void)
        -> (() -> Void)
    /// Lets a sent album's compression carry on in the background (iOS 26).
    @ObservationIgnored private let continued: ContinuedCompression
    /// Whether the app is active, from any thread (F1): by default the flag
    /// the app's state notifications set.
    nonisolated let isActive: @Sendable () -> Bool
    @ObservationIgnored nonisolated(unsafe) private var observers: [any NSObjectProtocol] = []

    /// Each item's preparation, by `PreviewItem.id`.
    private var states: [UUID: PreviewItem.State] = [:]
    /// Each video's probe, once it returned.
    private var probes: [UUID: VideoProbe] = [:]
    /// The albums sent and not in the core yet, in the order sent.
    private var albums: [PendingAlbum] = []
    /// The last failure of each conversation, until it is taken.
    private var failures: [String: Failure] = [:]
    /// The core's message id of each album it took, until its conversation
    /// takes it to hand its local row over (final review M5).
    @ObservationIgnored private var delivered: [UUID: Int64] = [:]

    @ObservationIgnored private var photoQueue: [(id: UUID, source: PreviewSource)] = []
    @ObservationIgnored private var runningPhotos = 0
    /// Probed videos waiting for the video lane, in order.
    @ObservationIgnored private var videoQueue: [VideoJob] = []
    /// The run of each compression under way, by item id: a progress or an
    /// expiry of an earlier run is ignored.
    @ObservationIgnored private var videoRuns: [UUID: UUID] = [:]
    /// How long a video interrupted while the app is active waits before
    /// it starts again (tests shorten it).
    @ObservationIgnored var restartDelay: Duration = .seconds(2)
    /// Restarts in a row of each video interrupted while the app is active
    /// (C-D-T7), reset by its success and by a return to the foreground.
    @ObservationIgnored private var restarts: [UUID: Int] = [:]
    /// Compressions whose background time ran out: interrupted, not failed.
    @ObservationIgnored private var expired: Set<UUID> = []
    /// The end of each compression's background task.
    @ObservationIgnored private var compressionEnds: [UUID: () -> Void] = [:]
    /// Items given up while being probed or prepared: what they leave is
    /// removed when that ends.
    @ObservationIgnored private var discarded: Set<UUID> = []
    /// Documents being copied, by item id.
    @ObservationIgnored private var copyingFiles: Set<UUID> = []
    /// Albums whose core call has started.
    @ObservationIgnored private var delivering: Set<UUID> = []
    /// The end of each album's background task.
    @ObservationIgnored private var backgroundEnds: [UUID: () -> Void] = [:]
    /// Probes, preparations and core calls under way, by item or album id.
    @ObservationIgnored private var inFlight: [UUID: Task<Void, Never>] = [:]

    /// A probed video in the video lane; `paused` once interrupted, until
    /// the app is active again.
    private struct VideoJob {
        let id: UUID
        let source: URL
        let probe: VideoProbe
        var paused = false
    }

    init(core: CoreService,
         preparePhoto: @escaping @Sendable (PreviewSource) throws -> PreparedPhoto = { source in
             switch source {
             case .file(let url): try PhotoPreparer.prepare(fileAt: url, into: SharedPaths.preparing)
             case .camera(let image, let metadata):
                 try PhotoPreparer.prepare(cameraImage: image, metadata: metadata, into: SharedPaths.preparing)
             // Never here: a movie goes to the video lane, a document is copied.
             case .movie, .document: throw PhotoPreparationError.unreadable
             }
         },
         probeVideo: @escaping @Sendable (URL) async throws -> VideoProbe = VideoPreparer.probe,
         prepareVideo: @escaping VideoPreparation = { source, probe, isActive, progress in
             try await VideoPreparer.prepare(source, probe: probe, into: SharedPaths.preparing,
                                             isActive: isActive, progress: progress)
         },
         prepareFile: @escaping @Sendable (URL) async throws -> PreparedFile = {
             try await FilePreparer.prepare($0, into: SharedPaths.preparing)
         },
         isActive: (@Sendable () -> Bool)? = nil,
         background: @escaping @MainActor (_ name: String, _ onExpire: @escaping @MainActor () -> Void)
             -> (() -> Void) = { AttachmentSender.beginBackgroundTask(name: $0, onExpire: $1) },
         continued: ContinuedCompression = ContinuedCompression()) {
        self.core = core
        self.preparePhoto = preparePhoto
        self.probeVideo = probeVideo
        self.prepareVideo = prepareVideo
        self.prepareFile = prepareFile
        self.background = background
        self.continued = continued
        let flag = ActiveFlag(UIApplication.shared.applicationState == .active)
        self.isActive = isActive ?? { flag.isActive }
        let center = NotificationCenter.default
        observers = [
            center.addObserver(forName: UIApplication.didBecomeActiveNotification, object: nil,
                               queue: .main) { [weak self] _ in
                flag.set(true)
                MainActor.assumeIsolated { self?.resumeInterrupted() }
            },
            center.addObserver(forName: UIApplication.willResignActiveNotification, object: nil,
                               queue: .main) { _ in flag.set(false) },
            center.addObserver(forName: UIApplication.didEnterBackgroundNotification, object: nil,
                               queue: .main) { _ in flag.set(false) },
        ]
    }

    deinit {
        for observer in observers { NotificationCenter.default.removeObserver(observer) }
    }

    // MARK: Preparation

    /// Queues the preparation of `source` as item `id`: a photo in the
    /// photo lane; a movie is probed at once, then waits for the video lane;
    /// a document is copied at once, outside both.
    func enqueue(_ source: PreviewSource, id: UUID, size: CGSize) {
        guard states[id] == nil else { return }
        switch source {
        case .movie(let url):
            states[id] = .preparing(progress: 0)
            startProbe(id, url)
        case .document(let url):
            states[id] = .preparing(progress: nil)
            startFile(id, url)
        case .file, .camera:
            states[id] = .preparing(progress: nil)
            photoQueue.append((id, source))
            pumpPhotos()
        }
    }

    func state(of id: UUID) -> PreviewItem.State? { states[id] }

    /// Video `id`'s probe, once it returned.
    func probe(of id: UUID) -> VideoProbe? { probes[id] }

    /// Gives up item `id` (removed from the sheet, the sheet closed, its
    /// album cancelled): a waiting one never starts, a running compression
    /// is cancelled, what a running one leaves is removed when it ends, a
    /// ready one's file is removed now. A document's copy is cancelled, and
    /// removed if it ends anyway; the user's file itself is never touched.
    func discard(_ id: UUID) {
        if let at = photoQueue.firstIndex(where: { $0.id == id }) {
            let source = photoQueue.remove(at: at).source
            forget(id)
            Self.removePickedCopy(source)
            return
        }
        if let at = videoQueue.firstIndex(where: { $0.id == id }) {
            let job = videoQueue.remove(at: at)
            inFlight[id]?.cancel()  // its restart timer, if any
            forget(id)
            Self.removePickedCopy(.movie(job.source))
            pumpVideos()
            return
        }
        switch states[id] {
        case .preparing?:
            discarded.insert(id)
            if videoRuns[id] != nil || copyingFiles.contains(id) { inFlight[id]?.cancel() }
        case .ready(let item)?: try? FileManager.default.removeItem(at: item.url)
        case .failed?, nil: break
        }
        forget(id)
    }

    /// Starts again the compressions interrupted (the app is active again).
    func resumeInterrupted() {
        restarts = [:]
        for index in videoQueue.indices {
            videoQueue[index].paused = false
            inFlight[videoQueue[index].id]?.cancel()  // restart timers
        }
        pumpVideos()
    }

    private func forget(_ id: UUID) {
        states[id] = nil
        probes[id] = nil
        restarts[id] = nil
    }

    /// Item `id` cannot be sent, for `reason`.
    private func fail(_ id: UUID, _ reason: PreparationFailure) {
        states[id] = .failed(reason)
        dropFailed(id, reason)
    }

    private func pumpPhotos() {
        while runningPhotos < Self.concurrent, !photoQueue.isEmpty {
            let (id, source) = photoQueue.removeFirst()
            runningPhotos += 1
            let preparePhoto = self.preparePhoto
            inFlight[id] = Task {
                let result = await Task.detached(priority: .userInitiated) {
                    let result = Result(catching: { try preparePhoto(source) })
                    // The picked copy is not needed any more, whatever came of it.
                    Self.removePickedCopy(source)
                    return result
                }.value
                self.finishPhoto(id, result)
            }
        }
    }

    private func finishPhoto(_ id: UUID, _ result: Result<PreparedPhoto, any Error>) {
        runningPhotos -= 1
        inFlight[id] = nil
        if discarded.remove(id) != nil {
            if case .success(let photo) = result { try? FileManager.default.removeItem(at: photo.url) }
        } else {
            switch result {
            case .success(let photo): states[id] = .ready(.photo(photo))
            // Whatever went wrong, a photo says C's words (F32).
            case .failure: fail(id, .unreadable(.photo))
            }
        }
        advance()
        pumpPhotos()
    }

    /// Copies document `url` as item `id`, at once.
    private func startFile(_ id: UUID, _ url: URL) {
        copyingFiles.insert(id)
        let prepareFile = self.prepareFile
        inFlight[id] = Task {
            let result: Result<PreparedFile, any Error>
            do {
                result = .success(try await prepareFile(url))
            } catch {
                result = .failure(error)
            }
            self.copied(id, result)
        }
    }

    /// A document's copy ended. Discarded meanwhile, its copy is removed;
    /// cancelled, it is a discard and says nothing (P6); otherwise ready or
    /// failed for its reason.
    private func copied(_ id: UUID, _ result: Result<PreparedFile, any Error>) {
        copyingFiles.remove(id)
        inFlight[id] = nil
        if discarded.remove(id) != nil {
            if case .success(let file) = result { try? FileManager.default.removeItem(at: file.url) }
        } else {
            switch result {
            case .success(let file): states[id] = .ready(.file(file))
            case .failure(let error):
                if let reason = Self.failure(ofFile: error) {
                    fail(id, reason)
                } else {
                    dropDiscarded(id)
                }
            }
        }
        advance()
    }

    /// What a document's preparation error says of it: nil when it was
    /// cancelled, which is never a failure.
    nonisolated static func failure(ofFile error: any Error) -> PreparationFailure? {
        if error is CancellationError { return nil }
        switch error as? FilePreparationError {
        case .tooLarge?: return .tooLarge(.file)
        case .noSpace?: return .noSpace(.file)
        case .unreadable?, nil: return .unreadable(.file)
        }
    }

    private func startProbe(_ id: UUID, _ url: URL) {
        let probeVideo = self.probeVideo
        inFlight[id] = Task {
            let result: Result<VideoProbe, any Error>
            do {
                result = .success(try await probeVideo(url))
            } catch {
                result = .failure(error)
            }
            self.probed(id, url, result)
        }
    }

    /// A video over 200 MiB by its estimate is refused here, before any
    /// compression; any other waits for the video lane.
    private func probed(_ id: UUID, _ url: URL, _ result: Result<VideoProbe, any Error>) {
        inFlight[id] = nil
        if discarded.remove(id) != nil {
            Self.removePickedCopy(.movie(url))
            return
        }
        switch result {
        case .success(let probe):
            probes[id] = probe
            if probe.tooLarge {
                Self.removePickedCopy(.movie(url))
                fail(id, .tooLarge(.video))
            } else {
                videoQueue.append(VideoJob(id: id, source: url, probe: probe))
                pumpVideos()
            }
        case .failure:
            Self.removePickedCopy(.movie(url))
            fail(id, .unreadable(.video))
        }
        advance()
    }

    private func pumpVideos() {
        while videoRuns.count < Self.concurrentVideos, let job = videoQueue.first, !job.paused {
            videoQueue.removeFirst()
            compress(job)
        }
    }

    /// Compresses `job` inside a background task whose expiry interrupts it.
    private func compress(_ job: VideoJob) {
        let id = job.id
        let run = UUID()
        videoRuns[id] = run
        states[id] = .preparing(progress: 0)
        inFlight[id]?.cancel()  // a restart timer still sleeping
        compressionEnds[id] = background(Self.compressTask) { [weak self] in self?.compressTaskExpired(id, run: run) }
        let prepareVideo = self.prepareVideo
        let isActive = self.isActive
        let progress: @Sendable (Double) -> Void = { value in
            Task { @MainActor in self.progressed(id, run: run, value) }
        }
        inFlight[id] = Task {
            let result: Result<PreparedVideo, any Error>
            do {
                result = .success(try await prepareVideo(job.source, job.probe, isActive, progress))
            } catch {
                result = .failure(error)
            }
            self.compressed(job, result)
        }
    }

    private func progressed(_ id: UUID, run: UUID, _ value: Double) {
        guard videoRuns[id] == run, !expired.contains(id), !discarded.contains(id) else { return }
        states[id] = .preparing(progress: value)
    }

    /// The UIKit background time of run `run` ran out. A continued task
    /// carrying its album keeps it going: only that task's expiry
    /// interrupts it. Otherwise it is interrupted.
    private func compressTaskExpired(_ id: UUID, run: UUID) {
        guard videoRuns[id] == run else { return }
        let carried = albums.contains { album in
            album.items.contains { $0.id == id } && continued.carries(album: album.id)
        }
        guard carried else { return expire(id, run: run) }
        compressionEnds.removeValue(forKey: id)?()
    }

    /// iOS took the background time of run `run` back: it is cancelled, and
    /// `compressed` puts it back in the lane.
    private func expire(_ id: UUID, run: UUID) {
        guard videoRuns[id] == run else { return }
        expired.insert(id)
        inFlight[id]?.cancel()
    }

    private func compressed(_ job: VideoJob, _ result: Result<PreparedVideo, any Error>) {
        let id = job.id
        videoRuns[id] = nil
        inFlight[id] = nil
        compressionEnds.removeValue(forKey: id)?()
        let interrupted = expired.remove(id) != nil
        if discarded.remove(id) != nil {
            if case .success(let video) = result { try? FileManager.default.removeItem(at: video.url) }
            Self.removePickedCopy(.movie(job.source))
            forget(id)
        } else {
            switch result {
            case .success(let video):
                restarts[id] = nil
                states[id] = .ready(.video(video))
                Self.removePickedCopy(.movie(job.source))
            case .failure(let error):
                if let reason = Self.failure(of: error, interrupted: interrupted) {
                    Self.removePickedCopy(.movie(job.source))
                    fail(id, reason)
                } else {
                    putBack(job)
                }
            }
        }
        advance()
        pumpVideos()
    }

    /// An interrupted compression goes back to the front of the lane at 0,
    /// paused. While the app is not active, it waits for `didBecomeActive`.
    /// While it is (the encoder was taken back in the foreground, or the
    /// app came back before this ran), no such notification will come: it
    /// starts again on its own after `restartDelay`, `maxRestarts` times in
    /// a row at most, then fails as unreadable (C-D-T7).
    private func putBack(_ job: VideoJob) {
        let id = job.id
        if isActive() {
            let count = (restarts[id] ?? 0) + 1
            guard count <= Self.maxRestarts else {
                Self.removePickedCopy(.movie(job.source))
                fail(id, .unreadable(.video))
                restarts[id] = nil
                return
            }
            restarts[id] = count
            let delay = restartDelay
            inFlight[id] = Task {
                try? await Task.sleep(for: delay)
                self.restart(id, cancelled: Task.isCancelled)
            }
        }
        states[id] = .preparing(progress: 0)
        var again = job
        again.paused = true
        videoQueue.insert(again, at: 0)
    }

    /// Video `id`'s pause after an interruption in the foreground is over.
    /// A cancelled timer (the video given up, started by a return to the
    /// foreground) or an app gone inactive meanwhile restarts nothing: an
    /// inactive app's video waits for `didBecomeActive`.
    private func restart(_ id: UUID, cancelled: Bool) {
        // A return to the foreground may have started it meanwhile.
        if videoRuns[id] == nil { inFlight[id] = nil }
        guard !cancelled, isActive() else { return }
        if let at = videoQueue.firstIndex(where: { $0.id == id }) { videoQueue[at].paused = false }
        pumpVideos()
    }

    /// What a compression's error says of the video: nil when it was only
    /// interrupted (iOS took the time or the encoder back, or cancelled it
    /// other than by a discard), which is never a failure.
    nonisolated static func failure(of error: any Error, interrupted: Bool) -> PreparationFailure? {
        if interrupted || error is CancellationError { return nil }
        switch error as? VideoPreparationError {
        case .interrupted?: return nil
        case .tooLarge?: return .tooLarge(.video)
        case .noSpace?: return .noSpace(.video)
        case .unreadable?, .writeFailed?, nil: return .unreadable(.video)
        }
    }

    /// A picked file or movie lives in `SharedPaths.preparing` only for its
    /// preparation (pre-flight F24); any other file is not ours to remove,
    /// and a document never is: it is the user's own file, opened in place.
    nonisolated static func removePickedCopy(_ source: PreviewSource) {
        if case .document = source { return }
        guard let url = source.url, PickedImage.isCopy(url) else { return }
        try? FileManager.default.removeItem(at: url)
    }

    // MARK: Sending

    /// The albums of `contact` not in the core yet, each item with its
    /// preparation and probe now.
    func pending(for contact: String) -> [PendingAlbum] {
        albums.filter { $0.contact == contact }.map(current)
    }

    /// Album `album` with each item's preparation and probe now.
    private func current(_ album: PendingAlbum) -> PendingAlbum {
        var album = album
        album.items = album.items.map { item in
            var item = item
            item.state = states[item.id] ?? .failed(.unreadable(item.kind))
            item.probe = probes[item.id]
            return item
        }
        return album
    }

    /// Why the last album of `contact` was dropped, if one was.
    func failure(for contact: String) -> Failure? { failures[contact] }

    /// The conversation said it: forgotten.
    func clearFailure(for contact: String) { failures[contact] = nil }

    /// The core's message id of album `id`, once it took it; given once.
    func takeDelivered(_ id: UUID) -> Int64? { delivered.removeValue(forKey: id) }

    /// Sends a recorded voice, prepared already, alone and without a
    /// caption: its item is recorded as ready first, for `send` keeps only
    /// the items it knows (pre-flight F13). The rest is an album's: the
    /// background task, the failure said, the hand-over of its row. The id
    /// returned is its item's.
    @discardableResult
    func sendVoice(_ voice: PreparedVoice, contact: String, replyTo: Int64?, ttlSecs: UInt32?) -> UUID {
        let id = UUID()
        let state = PreviewItem.State.ready(.voice(voice))
        states[id] = state
        let item = PreviewItem(id: id, kind: .voice, size: .zero, source: nil, state: state, probe: nil)
        send(PendingAlbum(id: UUID(), contact: contact, items: [item], caption: "", replyTo: replyTo,
                          ttlSecs: ttlSecs))
        return id
    }

    /// Sends `album` once every item is prepared: the failed ones are left
    /// out, and an album with none left is dropped and said.
    func send(_ album: PendingAlbum) {
        Haptic.send.play()
        holdSendTask(album.id)
        var album = album
        var reason: PreparationFailure?
        album.items = album.items.filter { item in
            switch states[item.id] {
            case .preparing?, .ready?: return true
            case .failed(let failure)?:
                reason = failure
                forget(item.id)
                return false
            case nil: return false
            }
        }
        albums.append(album)
        if album.items.isEmpty {
            drop(album.id, failure: .notPrepared(reason ?? .unreadable(.photo)))
        } else {
            continueCompression(of: album)
            advance()
        }
    }

    /// Album `album` holds a video still compressing: iOS is asked to let
    /// it carry on in the background, its progress the album's.
    private func continueCompression(of album: PendingAlbum) {
        let compressing = album.items.contains { item in
            guard item.kind == .video, case .preparing? = states[item.id] else { return false }
            return true
        }
        guard compressing else { return }
        let albumId = album.id
        continued.begin(album: albumId, progress: { [weak self] in self?.compressionProgress(of: albumId) ?? 0 },
                        onExpiry: { [weak self] in self?.interruptCompressions(of: albumId) })
    }

    /// The fraction of album `albumId`'s videos compressed, as its bubble
    /// says it: weighted by duration, a failed video left out.
    private func compressionProgress(of albumId: UUID) -> Double {
        guard let album = albums.first(where: { $0.id == albumId }) else { return 0 }
        let items = current(album).items.map(ConversationModel.localItem)
        guard case .preparing(let progress?) = AlbumPhase.preparing(items) else { return 0 }
        return progress
    }

    /// iOS took album `albumId`'s continued time back: its compression
    /// under way is interrupted, as a background task's expiry does. While
    /// the app is active (the user stopped it in the system's UI), it
    /// carries on in the foreground.
    private func interruptCompressions(of albumId: UUID) {
        guard !isActive(), let album = albums.first(where: { $0.id == albumId }) else { return }
        for item in album.items {
            if let run = videoRuns[item.id] { expire(item.id, run: run) }
        }
    }

    /// Begins album `albumId`'s background task. iOS ending it (its
    /// items took too long) forgets it, for the core call to begin another.
    private func holdSendTask(_ albumId: UUID) {
        backgroundEnds[albumId] = background(Self.sendTask) { [weak self] in
            self?.backgroundEnds[albumId] = nil
        }
    }

    /// Album `id` is given up (its cancel action): its items are discarded,
    /// a compression of its stopped, and it goes without a word. Too late
    /// once its core call has started.
    func cancel(album id: UUID) {
        guard let album = albums.first(where: { $0.id == id }), !delivering.contains(id) else { return }
        for item in album.items { discard(item.id) }
        drop(id, failure: nil)
    }

    /// Item `id` was cancelled without a discard: it leaves its album
    /// without a word, and an album left empty goes, saying nothing.
    private func dropDiscarded(_ id: UUID) {
        forget(id)
        for index in albums.indices.reversed() where albums[index].items.contains(where: { $0.id == id }) {
            albums[index].items.removeAll { $0.id == id }
            if albums[index].items.isEmpty { drop(albums[index].id, failure: nil) }
        }
    }

    /// Item `id` failed: it leaves its album, and an album left empty goes.
    private func dropFailed(_ id: UUID, _ reason: PreparationFailure) {
        for index in albums.indices.reversed() where albums[index].items.contains(where: { $0.id == id }) {
            albums[index].items.removeAll { $0.id == id }
            forget(id)
            if albums[index].items.isEmpty { drop(albums[index].id, failure: .notPrepared(reason)) }
        }
    }

    private func drop(_ albumId: UUID, failure: Failure?) {
        guard let index = albums.firstIndex(where: { $0.id == albumId }) else { return }
        let album = albums.remove(at: index)
        for item in album.items { forget(item.id) }
        if let failure { failures[album.contact] = failure }
        delivering.remove(albumId)
        // Ended already when it reached the core.
        continued.end(album: albumId, success: false)
        backgroundEnds.removeValue(forKey: albumId)?()
    }

    /// Starts the core call of every album whose items are all prepared.
    private func advance() {
        for album in albums where !delivering.contains(album.id) {
            let prepared = album.items.allSatisfy { item in
                if case .preparing? = states[item.id] { return false }
                return true
            }
            guard prepared else { continue }
            delivering.insert(album.id)
            if let index = albums.firstIndex(where: { $0.id == album.id }) { albums[index].handedOver = true }
            let albumId = album.id
            inFlight[albumId] = Task {
                await self.deliver(albumId)
                self.inFlight[albumId] = nil
            }
        }
    }

    private func deliver(_ albumId: UUID) async {
        guard let album = albums.first(where: { $0.id == albumId }) else { return }
        let prepared: [PreparedItem] = album.items.compactMap {
            if case .ready(let item)? = states[$0.id] { return item }
            return nil
        }
        guard !prepared.isEmpty else {
            drop(albumId, failure: .notPrepared(.unreadable(album.items.first?.kind ?? .photo)))
            return
        }
        if backgroundEnds[albumId] == nil { holdSendTask(albumId) }
        do {
            let id = try await core.sendAttachments(prepared.map(\.input), to: album.contact,
                                                    caption: album.caption, replyTo: album.replyTo,
                                                    ttlSecs: album.ttlSecs)
            // The conversation keeps the local row until the core's shows.
            delivered[albumId] = id
            continued.end(album: albumId, success: true)
            drop(albumId, failure: nil)
        } catch {
            for item in prepared { try? FileManager.default.removeItem(at: item.url) }
            drop(albumId, failure: .notSent)
        }
    }

    /// Tests: waits until no probe, preparation nor core call is under way
    /// (an interrupted compression waits for `resumeInterrupted`).
    func settle() async {
        while let task = inFlight.values.first { await task.value }
    }

    // MARK: Background time

    /// Begins a background task for one send or one compression; the
    /// closure returned ends it, once. iOS's expiration calls `onExpire`,
    /// then ends it.
    static func beginBackgroundTask(name: String, onExpire: @escaping @MainActor () -> Void) -> () -> Void {
        let task = SendBackgroundTask(name: name, onExpire: onExpire)
        return { task.end() }
    }
}

/// One background task, ended once: by its owner or by iOS, which tells the
/// owner first.
@MainActor
private final class SendBackgroundTask {
    private var id: UIBackgroundTaskIdentifier = .invalid
    private let onExpire: @MainActor () -> Void

    init(name: String, onExpire: @escaping @MainActor () -> Void) {
        self.onExpire = onExpire
        id = UIApplication.shared.beginBackgroundTask(withName: name) { [weak self] in
            MainActor.assumeIsolated { self?.expire() }
        }
    }

    private func expire() {
        onExpire()
        end()
    }

    func end() {
        guard id != .invalid else { return }
        UIApplication.shared.endBackgroundTask(id)
        id = .invalid
    }
}
