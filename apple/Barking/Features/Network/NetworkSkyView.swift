import BarkingKit
import SwiftUI

/// The network as a sky, at the top of Network, of Pending and of a relay. It
/// takes no touch: the relays are opened from the list. The light runs along
/// the paths while a sync does and the sky is seen, never under Reduce
/// Motion. At the accessibility text sizes, and where its words do not fit,
/// it is not drawn: the page says all of it. `gap` is the room under it,
/// which goes with it.
struct NetworkSkyView: View {
    let sky: NetworkSky
    var gap: CGFloat = 0
    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var typeSize
    @State private var measured = SkyMeasuredPlates<NetworkSky>()

    var body: some View {
        let drawing = SkyDrawing.network(sky)
        // A new state shows at once: a block that goes, goes in one step.
        SkyPlayer(id: sky, retells: false, drawing: drawing, play: .once, offsets: [],
                  plates: {
                      measured.plates(of: sky, locale: locale, typeSize: typeSize) {
                          let plates = Self.plates(sky, locale: locale, typeSize: typeSize)
                          return (plates, SkyPlate.width(for: plates.map(\.frame), over: drawing))
                      }
                  },
                  key: nil, title: String(localized: "Network", bundle: .strings(for: locale), locale: locale),
                  description: Text(verbatim: sky.description(locale: locale)), gap: gap,
                  light: Self.light(sky))
            .accessibilityIdentifier("network.sky")
    }

    /// Nil but while a sync runs.
    static func light(_ sky: NetworkSky) -> SkyLight? {
        let paths = NetworkPlaces(sky).paths.compactMap(\.self)
        return sky.reach == .syncing && !paths.isEmpty ? SkyLight(paths: paths) : nil
    }

    // MARK: Plates

    /// "you" over this iPhone, "waiting" and the packets not drawn under the
    /// blocks, the relays' names beside them, and under these the relays not
    /// drawn. The list below has the names whole.
    static func plates(_ sky: NetworkSky, locale: Locale, typeSize: DynamicTypeSize) -> [SkyPlate] {
        let pitch = DotSky.pitch
        let places = NetworkPlaces(sky)
        func word(_ key: String.LocalizationValue) -> String {
            String(localized: key, bundle: .strings(for: locale), locale: locale)
        }
        func size(_ text: String) -> CGSize {
            let size = SkyPlate.size(of: text, typeSize: typeSize)
            return CGSize(width: size.width + padding, height: max(5 * pitch, size.height))
        }

        var plates: [SkyPlate] = []
        let beside = CGFloat(NetworkPlaces.star + 4) * pitch
        let end = CGFloat(NetworkPlaces.end) * pitch
        for (star, row) in zip(sky.stars, places.rows) {
            let name = Self.name(star.name, to: end - beside - padding, typeSize: typeSize)
            let size = size(name)
            plates.append(SkyPlate(text: name, frame: CGRect(origin: CGPoint(x: beside, y: (CGFloat(row) + 0.5) * pitch - size.height / 2),
                                                             size: size)))
        }
        if sky.otherRelays > 0 {
            let text = word("+ \(sky.otherRelays) others"), size = size(text)
            let y = CGFloat(NetworkPlaces.height) * pitch - size.height
            plates.append(SkyPlate(text: text, frame: CGRect(origin: CGPoint(x: min(beside, end - size.width), y: y), size: size)))
        }

        let blocks = places.blocks
        if let first = blocks.map(\.x).min(), let last = blocks.map(\.x).max() {
            let text = word("waiting"), size = size(text)
            // Clear of the lowest path.
            let limit = CGFloat(NetworkPlaces.phone + 9) * pitch
            let middle = CGFloat(first + last + 2) / 2 * pitch
            let x = max(0, min(middle - size.width / 2, limit - size.width))
            let under = CGRect(origin: CGPoint(x: x, y: CGFloat(NetworkPlaces.middle + 5) * pitch), size: size)
            plates.append(SkyPlate(text: text, frame: under))
            if sky.otherPackets > 0 {
                let more = "+ \(sky.otherPackets.formatted(.number.locale(locale)))"
                var frame = CGRect(origin: under.origin, size: Self.size(more, typeSize))
                frame.origin = CGPoint(x: under.midX - frame.width / 2, y: under.maxY)
                plates.append(SkyPlate(text: more, frame: frame))
            }
        }

        // As close to the iPhone as the blocks and the paths let it be.
        let you = word("you"), youSize = size(you)
        let middle = (CGFloat(NetworkPlaces.phone) + 0.5) * pitch
        let dots = SkyDrawing.network(sky).still().map {
            CGRect(x: CGFloat($0.x) * pitch, y: CGFloat($0.y) * pitch, width: pitch, height: pitch)
        }
        let over = (0...6).lazy.map { up in
            CGRect(x: middle - youSize.width / 2, y: CGFloat(NetworkPlaces.middle - 2 - up) * pitch - youSize.height,
                   width: youSize.width, height: youSize.height)
        }
        if let frame = over.first(where: { !dots.contains(where: $0.intersects) }) ?? over.first {
            plates.append(SkyPlate(text: you, frame: frame))
        }
        return plates
    }

    private static let padding: CGFloat = 12

    private static func size(_ text: String, _ typeSize: DynamicTypeSize) -> CGSize {
        let size = SkyPlate.size(of: text, typeSize: typeSize)
        return CGSize(width: size.width + padding, height: size.height)
    }

    /// On one line, and cut at its end. A short identifier has its own mark
    /// in the middle: cut, it keeps its beginning alone.
    private static func name(_ name: String, to width: CGFloat, typeSize: DynamicTypeSize) -> String {
        let line = name.components(separatedBy: .newlines).joined(separator: " ")
        let cut = SkyPlate.cut(line, to: width, typeSize: typeSize)
        guard cut != line, let mark = cut.firstIndex(of: "…") else { return cut }
        return String(cut[...mark])
    }
}

// MARK: - The drawing

/// The shape of a relay is how reliable it has been, by its form alone: the
/// same star in the drawing and in the list.
enum RelayStar {
    static func cells(_ reliability: Reliability) -> [(x: Int, y: Int)] {
        switch reliability {
        // A full diamond of thirteen dots.
        case .good: (-2...2).flatMap { y in (-2...2).map { (x: $0, y: y) } }.filter { abs($0.x) + abs($0.y) <= 2 }
        case .fair: [(0, -1), (-1, 0), (0, 0), (1, 0), (0, 1)]
        case .new: [(0, -1), (-1, 0), (1, 0), (0, 1)]
        case .weak: [(-1, 0), (0, 0), (1, 0)]
        case .avoided: [(-1, -1), (1, -1), (0, 0), (-1, 1), (1, 1)]
        }
    }

    /// The star of a row, in a box of 5 cells.
    struct Sample: View {
        let reliability: Reliability
        @Environment(\.colorSchemeContrast) private var contrast

        var body: some View {
            let kind: SkyKind = if case .avoided = reliability { .relayDown } else { .relay }
            Canvas { context, _ in
                context.draw(RelayStar.cells(reliability).map { .init(x: $0.x + 2, y: $0.y + 2, kind: kind) },
                             left: 0, contrast: contrast)
            }
            .frame(width: 5 * DotSky.pitch, height: 5 * DotSky.pitch)
            .accessibilityHidden(true)
            .accessibilityIgnoresInvertColors()
        }
    }
}

/// Where the shapes of the network stand, in cells.
private struct NetworkPlaces {
    static let cols = 72, height = 33
    /// This iPhone and the column of the relays, by their centre.
    static let phone = 19, star = 45
    static let middle = 14
    /// Where the names end: past the drawing, within the narrowest sky.
    static let end = 77
    /// Between two relays.
    private static let step = 7

    /// The row of each relay.
    let rows: [Int]
    /// Of each relay, nil for one avoided or not in use.
    let paths: [[SkyDrawing.Place]?]
    /// The packets, by their top left cell: mine first, the closest to the
    /// iPhone.
    let blocks: [SkyDrawing.Place]

    init(_ sky: NetworkSky) {
        let top = Self.middle - (max(0, sky.stars.count - 1) * Self.step + 1) / 2
        rows = sky.stars.indices.map { top + $0 * Self.step }
        paths = zip(sky.stars, rows).map { star, row in
            guard star.hasPath else { return nil }
            // A cell of air around each shape.
            return SkyDrawing.line(from: .init(x: Self.phone, y: Self.middle), to: .init(x: Self.star, y: row))
                .filter { $0.x > Self.phone + 2 && $0.x < Self.star - 3 }
        }
        let levels = [Self.middle - 1, Self.middle - 4, Self.middle + 2]
        blocks = (0..<sky.ownBlocks + sky.syncBlocks).map {
            .init(x: Self.phone - 6 - $0 / levels.count * 3, y: levels[$0 % levels.count])
        }
    }
}

extension SkyDrawing {
    /// The network: this iPhone, its relays and what waits. No star around:
    /// here a star is a relay.
    static func network(_ sky: NetworkSky) -> SkyDrawing {
        let places = NetworkPlaces(sky)
        var cells: [Cell] = []
        func put(_ places: [Place], _ kind: SkyKind) {
            cells += places.map { Cell(x: $0.x, y: $0.y, kind: kind, before: nil, t: nil, u: nil) }
        }
        for path in places.paths { put(path ?? [], sky.lit ? .route : .ahead) }
        for (star, row) in zip(sky.stars, places.rows) {
            put(RelayStar.cells(star.reliability).map { .init(x: NetworkPlaces.star + $0.x, y: row + $0.y) },
                sky.lit && star.hasPath ? .relay : .relayDown)
        }
        let square = (-1...1).flatMap { y in (-1...1).map { Place(x: NetworkPlaces.phone + $0, y: NetworkPlaces.middle + y) } }
        put(square, .phone)
        for (i, block) in places.blocks.enumerated() {
            put([block, .init(x: block.x + 1, y: block.y), .init(x: block.x, y: block.y + 1), .init(x: block.x + 1, y: block.y + 1)],
                i < sky.ownBlocks ? .message : .ahead)
        }
        return SkyDrawing(cols: NetworkPlaces.cols, rows: NetworkPlaces.height, cells: cells, covered: [], seed: 0, density: 0)
    }
}

// MARK: - The time left

/// The time a message has left, as fourteen dots that go out one by one: a
/// drawing of what the words beside it say. Not at the accessibility text
/// sizes.
struct TimeLeftDots: View {
    let left: Int
    let warn: Bool
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        if !typeSize.isAccessibilitySize {
            let pitch = DotSky.pitch, count = PendingModel.Row.lifeDots
            Canvas { context, _ in
                for i in 0..<count {
                    // They go out from the left, as on a line that shortens.
                    let lit = i >= count - left
                    let kind: SkyKind = lit ? .route : .ahead
                    // A lit one fills its cell: alone on its line, it has no
                    // drawing around it to be seen by.
                    let side = lit ? pitch : pitch * kind.share
                    let inset = (pitch - side) / 2
                    let dot = Path(ellipseIn: CGRect(x: CGFloat(2 * i) * pitch + inset, y: inset, width: side, height: side))
                    context.fill(dot, with: .color(lit && warn ? .warnFg : kind.color))
                }
            }
            .frame(width: CGFloat(2 * count - 1) * pitch, height: pitch)
            .accessibilityHidden(true)
        }
    }
}

/// A recipient, and the time left on the same line where both fit.
struct WaitingName: View {
    let name: Text
    let left: Int
    let warn: Bool

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: Space.s3) {
                name.lineLimit(1)
                Spacer(minLength: 0)
                TimeLeftDots(left: left, warn: warn)
            }
            VStack(alignment: .leading, spacing: Space.s2) {
                name.fixedSize(horizontal: false, vertical: true)
                TimeLeftDots(left: left, warn: warn).padding(.bottom, Space.s1)
            }
        }
    }
}

#if DEBUG
#Preview("The network") {
    PreviewMatrix {
        let pending = PendingSamples.everything
        let nodes: [Reliability] = [.good, .fair, .new, .weak, .avoided(until: 0, reason: .unreachable), .good]
        let list = nodes.enumerated().map { i, r in
            NodeInfo(id: "A7KQ2M\(i)AAAAX4Q", addr: "", reliability: r, score: 0, manual: false, fromCard: false,
                     lastSeen: 0, latencyMs: nil, inUse: true, origin: nil, mySubscriptions: 0, kind: .discovered)
        }
        ForEach([true, false], id: \.self) { up in
            NetworkSkyView(sky: .make(nodes: list, pending: pending, up: up, syncing: false))
        }
    }
}
#endif
