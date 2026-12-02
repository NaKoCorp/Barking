import AVFoundation
import SwiftUI
import UniformTypeIdentifiers

/// An MP4 held in memory, as an `AVURLAsset` whose bytes come from a
/// resource loader: no file is written, nothing outlives the player.
final class MediaMemoryAsset: NSObject, AVAssetResourceLoaderDelegate, @unchecked Sendable {
    /// A scheme AVFoundation cannot load itself, so it asks the delegate.
    private static let scheme = "barking-media"
    let asset: AVURLAsset
    private let data: Data
    private let queue = DispatchQueue(label: "barking.media.loader")

    init(data: Data) {
        self.data = data
        asset = AVURLAsset(url: URL(string: "\(Self.scheme)://memory/\(UUID().uuidString).mp4")!)
        super.init()
        // The loader holds its delegate weakly: this object keeps itself
        // alive as long as whoever holds the asset holds it.
        asset.resourceLoader.setDelegate(self, queue: queue)
    }

    func resourceLoader(_ resourceLoader: AVAssetResourceLoader,
                        shouldWaitForLoadingOfRequestedResource request: AVAssetResourceLoadingRequest) -> Bool {
        if let info = request.contentInformationRequest {
            info.contentType = UTType.mpeg4Movie.identifier
            info.contentLength = Int64(data.count)
            info.isByteRangeAccessSupported = true
        }
        if let wanted = request.dataRequest {
            let start = Int(wanted.currentOffset)
            guard start >= 0, start <= data.count else {
                request.finishLoading(with: CocoaError(.fileReadCorruptFile))
                return true
            }
            let length = wanted.requestsAllDataToEndOfResource
                ? data.count - start
                : min(wanted.requestedLength - Int(wanted.currentOffset - wanted.requestedOffset), data.count - start)
            wanted.respond(with: data.subdata(in: start..<(start + max(0, length))))
        }
        request.finishLoading()
        return true
    }
}

/// A received or picked GIF or clip: an MP4 played in a loop, from
/// memory, muted unless `sound` (a clip's, spec §7.1). Still on its first
/// frame under Reduce Motion or with video autoplay off (spec GIF §9.4).
/// Never played on another screen (AirPlay).
struct MediaPlayer: View {
    let data: Data
    /// Played even when it would be still: the user tapped its play button.
    var play = false
    /// The clip's sound track heard; turning it on starts the clip over.
    var sound = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityPlayAnimatedImages) private var playAnimatedImages

    /// Played, not still.
    static func plays(reduceMotion: Bool, videoAutoplay: Bool) -> Bool { !reduceMotion && videoAutoplay }

    var body: some View {
        PlayerLayerView(data: data,
                        playing: play || Self.plays(reduceMotion: reduceMotion || !playAnimatedImages,
                                                    videoAutoplay: UIAccessibility.isVideoAutoplayEnabled),
                        sound: sound)
            .accessibilityHidden(true)
    }
}

private struct PlayerLayerView: UIViewRepresentable {
    let data: Data
    let playing: Bool
    let sound: Bool

    func makeUIView(context: Context) -> PlayerUIView {
        let view = PlayerUIView()
        view.show(data, playing: playing, sound: sound)
        return view
    }

    func updateUIView(_ view: PlayerUIView, context: Context) {
        view.show(data, playing: playing, sound: sound)
    }

    static func dismantleUIView(_ view: PlayerUIView, coordinator: ()) { view.stop() }
}

final class PlayerUIView: UIView {
    override static var layerClass: AnyClass { AVPlayerLayer.self }
    private var playerLayer: AVPlayerLayer { layer as! AVPlayerLayer }
    private var source: MediaMemoryAsset?
    private var looper: AVPlayerLooper?
    private var shown: Data?
    private var playing = false
    private var sound = false

    override init(frame: CGRect) {
        super.init(frame: frame)
        playerLayer.videoGravity = .resizeAspectFill
        isUserInteractionEnabled = false
    }

    required init?(coder: NSCoder) { fatalError("not used") }

    func show(_ data: Data, playing: Bool, sound: Bool = false) {
        if data != shown {
            stop()
            shown = data
            let source = MediaMemoryAsset(data: data)
            let player = AVQueuePlayer()
            player.isMuted = true
            player.allowsExternalPlayback = false
            player.preventsDisplaySleepDuringVideoPlayback = false
            player.automaticallyWaitsToMinimizeStalling = false
            looper = AVPlayerLooper(player: player, templateItem: AVPlayerItem(asset: source.asset))
            self.source = source
            playerLayer.player = player
            self.playing = !playing
            self.sound = false
        }
        guard let player = playerLayer.player else { return }
        if sound != self.sound {
            self.sound = sound
            player.isMuted = !sound
            // Sound on: the clip starts over, heard from its beginning.
            if sound { player.seek(to: .zero) }
        }
        guard playing != self.playing else { return }
        self.playing = playing
        if playing {
            player.play()
        } else {
            // The first frame, still.
            player.pause()
            player.seek(to: .zero)
        }
    }

    /// Releases the decoder: many at once fail.
    func stop() {
        playerLayer.player?.pause()
        looper?.disableLooping()
        looper = nil
        playerLayer.player = nil
        source = nil
        shown = nil
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        if window == nil { playerLayer.player?.pause() } else if playing { playerLayer.player?.play() }
    }
}
