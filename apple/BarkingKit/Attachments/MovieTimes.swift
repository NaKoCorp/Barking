import Foundation

/// The recording's clock in an MP4's headers (final review I2): the
/// creation and modification times that `AVAudioRecorder` and `AVAudioFile`
/// write, to the second, in `mvhd`, each `tkhd` and each `mdhd`. `zero`
/// sets them to 0 in place, in versions 0 (32-bit) and 1 (64-bit); the
/// file's size and every other byte stay.
///
/// Only `moov` is read (a few hundred kilobytes for 30 minutes of voice);
/// the walk is bounded in depth, box count and size, and anything it cannot
/// follow is an error rather than a file sent with its times.
public enum MovieTimes {
    public enum Error: Swift.Error, Equatable {
        /// No `moov`, no `mvhd`, a track without its headers, a box that
        /// runs past its parent, or too many boxes.
        case malformed
    }

    /// The largest `moov` read: far above a 30-minute voice's.
    static let maxMovieBytes = 16 << 20
    /// The most top-level boxes looked at.
    static let maxTopBoxes = 64
    /// The most boxes looked at inside `moov`.
    static let maxInnerBoxes = 4096

    /// Zeroes the times of the MP4 at `url` in place.
    public static func zero(_ url: URL) throws {
        let handle = try FileHandle(forUpdating: url)
        defer { try? handle.close() }
        let end = try handle.seekToEnd()
        let (offset, header, length) = try findMovie(handle, end: end)
        try handle.seek(toOffset: offset)
        guard var movie = try handle.read(upToCount: Int(length)), movie.count == Int(length) else {
            throw Error.malformed
        }
        var budget = maxInnerBoxes
        try walk(&movie, in: header..<movie.count, budget: &budget) { data, body in
            _ = try headerTimes(&data, body: body, zero: true)
        }
        try handle.seek(toOffset: offset)
        try handle.write(contentsOf: movie)
    }

    /// The two times of each `mvhd`, `tkhd` and `mdhd`, in the order they
    /// come: what a test reads back.
    public static func read(_ url: URL) throws -> [UInt64] {
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        let end = try handle.seekToEnd()
        let (offset, header, length) = try findMovie(handle, end: end)
        try handle.seek(toOffset: offset)
        guard var movie = try handle.read(upToCount: Int(length)), movie.count == Int(length) else {
            throw Error.malformed
        }
        var times: [UInt64] = []
        var budget = maxInnerBoxes
        try walk(&movie, in: header..<movie.count, budget: &budget) { data, body in
            times += try headerTimes(&data, body: body, zero: false)
        }
        return times
    }

    /// What a source's own headers carry that AVFoundation does not always
    /// report as metadata: the movie's creation time (`mvhd`), and the key
    /// names of each `keys` box, under `moov` › `meta` or `moov` › `udta` ›
    /// `meta`. ffmpeg writes its `mdta` keys under `udta`, where AVFoundation
    /// reads them as unnamed iTunes items.
    public struct Facts: Equatable {
        /// The `mvhd` creation time, 0 when none is set.
        public let created: UInt64
        /// The `mdta` key names, such as `com.apple.quicktime.location.ISO6709`.
        public let keys: [String]
    }

    /// The `Facts` of the MP4 or QuickTime file at `url`. Read only.
    public static func facts(_ url: URL) throws -> Facts {
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        let end = try handle.seekToEnd()
        let (offset, header, length) = try findMovie(handle, end: end)
        try handle.seek(toOffset: offset)
        guard var movie = try handle.read(upToCount: Int(length)), movie.count == Int(length) else {
            throw Error.malformed
        }
        var budget = maxInnerBoxes
        var created: UInt64?
        var keys: [String] = []
        var start = header
        while let child = try box(in: movie, at: start, bounds: movie.count) {
            budget -= 1
            guard budget >= 0 else { throw Error.malformed }
            switch child.type {
            case "mvhd":
                created = try headerTimes(&movie, body: child.body..<child.end, zero: false).first
            case "meta":
                keys += try metaKeys(movie, child, budget: &budget)
            case "udta":
                var inner = child.body
                while let part = try box(in: movie, at: inner, bounds: child.end) {
                    budget -= 1
                    guard budget >= 0 else { throw Error.malformed }
                    if part.type == "meta" { keys += try metaKeys(movie, part, budget: &budget) }
                    inner = part.end
                }
            default:
                break
            }
            start = child.end
        }
        guard let created else { throw Error.malformed }
        return Facts(created: created, keys: keys)
    }

    /// The names in the `keys` box of `meta`. QuickTime's `meta` holds its
    /// boxes straight away; ISO's is a full box (4 bytes of version and
    /// flags first): the `hdlr` that opens it tells which.
    private static func metaKeys(_ data: Data, _ meta: Box, budget: inout Int) throws -> [String] {
        func type(at offset: Int) -> String? {
            guard offset + 8 <= meta.end else { return nil }
            let i = data.startIndex + offset + 4
            return String(decoding: data[i..<(i + 4)], as: UTF8.self)
        }
        let first: Int
        if type(at: meta.body) == "hdlr" {
            first = meta.body
        } else if type(at: meta.body + 4) == "hdlr" {
            first = meta.body + 4
        } else {
            return []
        }
        var names: [String] = []
        var start = first
        while let child = try box(in: data, at: start, bounds: meta.end) {
            budget -= 1
            guard budget >= 0 else { throw Error.malformed }
            if child.type == "keys" {
                // Version and flags, the entry count, then each entry: its
                // size, its namespace and its name.
                guard child.end - child.body >= 8 else { throw Error.malformed }
                var entry = child.body + 8
                for _ in 0..<Int(be32(data, child.body + 4)) {
                    budget -= 1
                    guard budget >= 0, child.end - entry >= 8 else { throw Error.malformed }
                    let size = Int(be32(data, entry))
                    guard size >= 8, size <= child.end - entry else { throw Error.malformed }
                    let i = data.startIndex + entry + 8
                    names.append(String(decoding: data[i..<(data.startIndex + entry + size)], as: UTF8.self))
                    entry += size
                }
            }
            start = child.end
        }
        return names
    }

    // MARK: Boxes

    /// One box: its type, where its body starts and where it ends.
    private struct Box {
        let type: String
        let body: Int
        let end: Int
    }

    /// The box at `start` within `bounds`; nil past the last.
    private static func box(in data: Data, at start: Int, bounds: Int) throws -> Box? {
        guard start < bounds else { return nil }
        guard bounds - start >= 8 else { throw Error.malformed }
        let size32 = UInt64(be32(data, start))
        let type = String(decoding: data[(data.startIndex + start + 4)..<(data.startIndex + start + 8)], as: UTF8.self)
        var header = 8
        let size: UInt64
        switch size32 {
        case 0: size = UInt64(bounds - start)
        case 1:
            guard bounds - start >= 16 else { throw Error.malformed }
            size = be64(data, start + 8)
            header = 16
        default: size = size32
        }
        guard size >= UInt64(header), size <= UInt64(bounds - start) else { throw Error.malformed }
        return Box(type: type, body: start + header, end: start + Int(size))
    }

    /// Finds `moov` among the top-level boxes: its offset, its header's
    /// length and its whole length.
    private static func findMovie(_ handle: FileHandle, end: UInt64) throws -> (UInt64, Int, UInt64) {
        var offset: UInt64 = 0
        for _ in 0..<maxTopBoxes {
            guard offset < end else { break }
            guard end - offset >= 8 else { throw Error.malformed }
            try handle.seek(toOffset: offset)
            guard let head = try handle.read(upToCount: 16), head.count >= 8 else { throw Error.malformed }
            let size32 = UInt64(be32(head, 0))
            let type = String(decoding: head[(head.startIndex + 4)..<(head.startIndex + 8)], as: UTF8.self)
            var header = 8
            let size: UInt64
            switch size32 {
            case 0: size = end - offset
            case 1:
                guard head.count >= 16 else { throw Error.malformed }
                size = be64(head, 8)
                header = 16
            default: size = size32
            }
            guard size >= UInt64(header), size <= end - offset else { throw Error.malformed }
            if type == "moov" {
                guard size <= UInt64(maxMovieBytes) else { throw Error.malformed }
                return (offset, header, size)
            }
            offset += size
        }
        throw Error.malformed
    }

    /// Calls `visit` for each `mvhd`, `tkhd` and `mdhd` under `moov`
    /// (`moov` › `trak` › `mdia`); a track must have both of its own.
    private static func walk(_ data: inout Data, in range: Range<Int>, budget: inout Int,
                             visit: (inout Data, Range<Int>) throws -> Void) throws {
        var movieHeaders = 0
        var start = range.lowerBound
        while let child = try box(in: data, at: start, bounds: range.upperBound) {
            budget -= 1
            guard budget >= 0 else { throw Error.malformed }
            switch child.type {
            case "mvhd":
                try visit(&data, child.body..<child.end)
                movieHeaders += 1
            case "trak":
                var trackHeaders = 0, mediaHeaders = 0
                var inner = child.body
                while let part = try box(in: data, at: inner, bounds: child.end) {
                    budget -= 1
                    guard budget >= 0 else { throw Error.malformed }
                    if part.type == "tkhd" {
                        try visit(&data, part.body..<part.end)
                        trackHeaders += 1
                    } else if part.type == "mdia" {
                        var media = part.body
                        while let leaf = try box(in: data, at: media, bounds: part.end) {
                            budget -= 1
                            guard budget >= 0 else { throw Error.malformed }
                            if leaf.type == "mdhd" {
                                try visit(&data, leaf.body..<leaf.end)
                                mediaHeaders += 1
                            }
                            media = leaf.end
                        }
                    }
                    inner = part.end
                }
                guard trackHeaders == 1, mediaHeaders == 1 else { throw Error.malformed }
            default:
                break
            }
            start = child.end
        }
        guard movieHeaders == 1 else { throw Error.malformed }
    }

    /// The creation and modification times of the full box whose body is
    /// `body`, zeroed when `zero`.
    private static func headerTimes(_ data: inout Data, body: Range<Int>, zero: Bool) throws -> [UInt64] {
        guard body.count >= 1 else { throw Error.malformed }
        let version = data[data.startIndex + body.lowerBound]
        let width: Int
        switch version {
        case 0: width = 4
        case 1: width = 8
        default: throw Error.malformed
        }
        let first = body.lowerBound + 4
        guard first + 2 * width <= body.upperBound else { throw Error.malformed }
        let values: [UInt64] = width == 4
            ? [UInt64(be32(data, first)), UInt64(be32(data, first + 4))]
            : [be64(data, first), be64(data, first + 8)]
        if zero {
            let lower = data.startIndex + first
            data.replaceSubrange(lower..<(lower + 2 * width), with: Data(count: 2 * width))
        }
        return values
    }

    private static func be32(_ data: Data, _ at: Int) -> UInt32 {
        let i = data.startIndex + at
        return data[i..<(i + 4)].reduce(0) { $0 << 8 | UInt32($1) }
    }

    private static func be64(_ data: Data, _ at: Int) -> UInt64 {
        let i = data.startIndex + at
        return data[i..<(i + 8)].reduce(0) { $0 << 8 | UInt64($1) }
    }
}
