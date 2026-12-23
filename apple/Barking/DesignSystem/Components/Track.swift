import SwiftUI

/// Where one stands in a sequence of steps: a stop per step, drawn in dots
/// like a route, lit up to the current one. A mark, not a scene: it does not
/// move. One element for VoiceOver ("Step 2 of 4: your phrase"); at the
/// accessibility text sizes, the words "step 2 of 4" alone.
struct Track: View {
    private let stops: [LocalizedStringKey]
    /// From 0.
    private let current: Int
    private let skipped: Set<Int>
    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(\.colorSchemeContrast) private var contrast

    /// `skipped`: the stops put off, drawn like those to come.
    init(_ stops: [LocalizedStringKey], current: Int, skipped: Set<Int> = []) {
        self.stops = stops
        self.current = current
        self.skipped = skipped
    }

    /// Creating an identity: its name, its phrase, the check, the lock.
    static func creation(_ current: Int, skipped: Set<Int> = []) -> Track {
        Track(["your name", "your phrase", "check", "lock"], current: current, skipped: skipped)
    }

    /// Linking a device, on both phones: the first code, the second, the file.
    static func link(_ current: Int) -> Track {
        Track(["1st code", "2nd code", "file"], current: current)
    }

    var body: some View {
        Group {
            if typeSize.isAccessibilitySize {
                Eyebrow("step \(current + 1) of \(stops.count)")
            } else {
                Canvas { context, size in draw(in: context, size: size) }
                    .frame(height: Self.height)
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text("Step \(current + 1) of \(stops.count): \(Text(stops[current]))"))
    }

    // MARK: Drawing

    static let height: CGFloat = 48
    /// The least room between two words.
    static let gap: CGFloat = Space.s2
    /// The rows of the dots: the current stop fills them.
    private static let rows = 5

    private func draw(in context: GraphicsContext, size: CGSize) {
        let words = stops.indices.map { i in
            let font = BarkingFont.mono(.caption, size: 12, weight: i == current ? .semibold : .regular)
            return context.resolve(Text(stops[i]).font(font).foregroundStyle(i == current ? Color.accent : Color.fgMuted))
        }
        let widths = words.map { $0.measure(in: CGSize(width: CGFloat.infinity, height: Self.height)).width }
        let fitting = Self.centres(widths: widths, width: size.width)
        // Without room for every word, the stops keep clear of the edges only.
        let centres = fitting ?? Self.even(from: Space.s4, to: size.width - Space.s4, count: stops.count)
        let columns = centres.map { Int($0 / DotSky.pitch) }
        context.draw(Self.dots(columns: columns, current: current, skipped: skipped), left: 0, contrast: contrast)
        let middle = (CGFloat(Self.rows) * DotSky.pitch + Self.height) / 2
        for i in stops.indices where fitting != nil || i == current {
            let stop = (CGFloat(columns[i]) + 0.5) * DotSky.pitch
            let half = widths[i] / 2
            let x = max(half, min(stop, size.width - half))
            context.draw(words[i], at: CGPoint(x: x, y: middle), anchor: .center)
        }
    }

    /// Where the stops go so that each word holds under its own: at equal
    /// distances, or closer together where the words are short. Nil when the
    /// words do not hold side by side.
    static func centres(widths: [CGFloat], width: CGFloat) -> [CGFloat]? {
        guard let first = widths.first, let last = widths.last, widths.count > 1 else { return nil }
        let even = even(from: first / 2, to: width - last / 2, count: widths.count)
        let hold = widths.indices.dropFirst().allSatisfy { i in
            even[i] - even[i - 1] >= (widths[i] + widths[i - 1]) / 2 + gap
        }
        if hold { return even }
        let room = (width - widths.reduce(0, +)) / CGFloat(widths.count - 1)
        guard room >= gap else { return nil }
        var start: CGFloat = 0
        return widths.map { word in
            defer { start += word + room }
            return start + word / 2
        }
    }

    private static func even(from start: CGFloat, to end: CGFloat, count: Int) -> [CGFloat] {
        let step = (end - start) / CGFloat(max(count - 1, 1))
        return (0..<count).map { start + CGFloat($0) * step }
    }

    /// The dots of the track, a stop on each of these columns.
    static func dots(columns: [Int], current: Int, skipped: Set<Int> = []) -> [SkyDrawing.Dot] {
        let middle = rows / 2
        /// A stop put off is not behind: it is still to come, and so is the path to it.
        func light(_ stop: Int) -> SkyKind { stop < current && !skipped.contains(stop) ? .route : .ahead }
        /// How far a stop reaches from its centre: the current one shines.
        func reach(_ stop: Int) -> Int { stop == current ? 2 : 1 }
        var dots: [SkyDrawing.Dot] = []
        for (i, column) in columns.enumerated() {
            let kind: SkyKind = i == current ? .received : light(i)
            let reached = reach(i)
            for y in -reached...reached {
                let half = reached - abs(y)
                for x in -half...half { dots.append(.init(x: column + x, y: middle + y, kind: kind)) }
            }
            guard i + 1 < columns.count else { continue }
            // One cell clear on each side of the path.
            let start = column + reached + 2, end = columns[i + 1] - reach(i + 1) - 2
            guard start <= end else { continue }
            let path: SkyKind = i + 1 == current ? .route : light(i + 1)
            for x in start...end { dots.append(.init(x: x, y: middle, kind: path)) }
        }
        return dots
    }
}

#if DEBUG
#Preview("Track") {
    PreviewMatrix {
        ForEach(0..<4, id: \.self) { Track.creation($0) }
        ForEach(0..<3, id: \.self) { Track.link($0) }
    }
}
#endif
