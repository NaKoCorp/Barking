import AVFoundation
@testable import Barking

/// A source video as a phone records it (plan Task 2): `SampleVideo`'s
/// frames and tone, plus what preparation must strip, the QuickTime
/// location, make, model, software and creation date, and a timed
/// location track. Written at test time, never committed.
enum VideoFixture {
    struct Options {
        var size = CGSize(width: 1920, height: 1080)
        var seconds = 3.0
        var fps: Int32 = 30
        var transform = CGAffineTransform.identity
        var audio = true
        var channels = 2
        var noise = false
        var pattern = SampleVideo.Pattern.pixels
        var metadata = true
        var timedLocation = true
        var faststart = false
        /// `.mov` or `.mp4` (the file's extension follows it).
        var fileType = AVFileType.mov
    }

    static let location = "+48.8566+002.3522+035.000/"
    static let make = "Barking"
    static let model = "Barking Test Phone 15"
    static let software = "17.0"
    static let created = "2024-06-01T10:00:00+0200"

    enum FixtureError: Error { case timedLocation }

    /// Writes `<dir>/<UUID>.mov` (`.mp4`) and returns its URL.
    static func write(_ options: Options = .init(), to dir: URL) async throws -> URL {
        let url = dir.appending(path: "\(UUID().uuidString).\(options.fileType == .mp4 ? "mp4" : "mov")")
        let sample = SampleVideo.Options(size: options.size, seconds: options.seconds, fps: options.fps,
                                         transform: options.transform, audio: options.audio,
                                         channels: options.channels, noise: options.noise,
                                         pattern: options.pattern,
                                         faststart: options.faststart, fileType: options.fileType)
        try await SampleVideo.write(sample, to: url) { writer in
            if options.metadata {
                writer.metadata = [
                    item(.quickTimeMetadataLocationISO6709, location),
                    item(.quickTimeMetadataMake, make),
                    item(.quickTimeMetadataModel, model),
                    item(.quickTimeMetadataSoftware, software),
                    item(.quickTimeMetadataCreationDate, created),
                ]
            }
            guard options.timedLocation else { return nil }
            return try timedLocation(writer, seconds: options.seconds)
        }
        return url
    }

    private static func item(_ identifier: AVMetadataIdentifier, _ value: String) -> AVMetadataItem {
        let item = AVMutableMetadataItem()
        item.identifier = identifier
        item.value = value as NSString
        item.dataType = identifier == .quickTimeMetadataLocationISO6709
            ? kCMMetadataDataType_QuickTimeMetadataLocation_ISO6709 as String
            : kCMMetadataBaseDataType_UTF8 as String
        return item
    }

    /// Adds a metadata track tied to the video track; the returned closure
    /// appends its one location item over the whole duration.
    private static func timedLocation(_ writer: AVAssetWriter, seconds: Double) throws -> () throws -> Void {
        let spec: [String: Any] = [
            kCMMetadataFormatDescriptionMetadataSpecificationKey_Identifier as String:
                AVMetadataIdentifier.quickTimeMetadataLocationISO6709.rawValue,
            kCMMetadataFormatDescriptionMetadataSpecificationKey_DataType as String:
                kCMMetadataDataType_QuickTimeMetadataLocation_ISO6709 as String,
        ]
        var format: CMMetadataFormatDescription?
        guard CMMetadataFormatDescriptionCreateWithMetadataSpecifications(
            allocator: kCFAllocatorDefault, metadataType: kCMMetadataFormatType_Boxed,
            metadataSpecifications: [spec] as CFArray, formatDescriptionOut: &format) == noErr
        else { throw FixtureError.timedLocation }
        let input = AVAssetWriterInput(mediaType: .metadata, outputSettings: nil, sourceFormatHint: format)
        input.expectsMediaDataInRealTime = false
        let adaptor = AVAssetWriterInputMetadataAdaptor(assetWriterInput: input)
        guard writer.canAdd(input) else { throw FixtureError.timedLocation }
        writer.add(input)
        let referent = AVAssetTrack.AssociationType.metadataReferent.rawValue
        if let video = writer.inputs.first(where: { $0.mediaType == .video }),
           input.canAddTrackAssociation(withTrackOf: video, type: referent) {
            input.addTrackAssociation(withTrackOf: video, type: referent)
        }
        return {
            let range = CMTimeRange(start: .zero, duration: CMTime(seconds: seconds, preferredTimescale: 600))
            let group = AVTimedMetadataGroup(items: [item(.quickTimeMetadataLocationISO6709, location)],
                                             timeRange: range)
            guard input.isReadyForMoreMediaData, adaptor.append(group) else { throw FixtureError.timedLocation }
            input.markAsFinished()
        }
    }
}
