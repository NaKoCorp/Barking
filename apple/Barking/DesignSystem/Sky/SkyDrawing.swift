import SwiftUI

/// What a dot is: its colour and its size. The names are those of the scene
/// files; `star` and `bright` are the field's.
enum SkyKind: String, CaseIterable, Decodable, Sendable {
    case off, star, bright
    case relay, kept, phone, received, route, ahead, message, sealed, provider
    case relayDown = "relay-down"
    case ble, wifi, lora, net
    case picto
    case pictoDim = "picto-dim"

    var color: Color {
        switch self {
        case .off: DotSkyColor.off
        case .star: DotSkyColor.star
        case .relay, .picto: DotSkyColor.node
        case .phone, .route: DotSkyColor.route
        case .ahead, .relayDown, .provider, .pictoDim: DotSkyColor.ahead
        case .bright, .kept, .received, .message, .sealed: DotSkyColor.lit
        case .ble: DotSkyColor.ble
        case .wifi: DotSkyColor.wifi
        case .lora: DotSkyColor.lora
        case .net: DotSkyColor.net
        }
    }

    /// The share of the pitch a dot fills.
    var share: CGFloat {
        switch self {
        case .off, .star, .bright, .ahead, .relayDown, .provider, .pictoDim: DotSky.dotSmall
        default: DotSky.dotLit
        }
    }

    /// Off dots and stars mean nothing: Increase Contrast drops them.
    var isDecorative: Bool { self == .off || self == .star || self == .bright }
}

/// What a sky draws at a time, in cells: no view, no clock. Times are in
/// milliseconds as in the files, and in seconds where a view asks.
struct SkyDrawing: Equatable, Sendable {
    struct Dot: Equatable, Sendable {
        let x, y: Int
        let kind: SkyKind
    }

    /// A dot of a shape or a route in its last look, `kind`. Before `t` it is
    /// a path not travelled yet; from there until `u`, it is `before`.
    struct Cell: Decodable, Equatable, Sendable {
        let x, y: Int
        let kind: SkyKind
        let before: SkyKind?
        let t, u: Int?

        fileprivate func kind(at now: Double) -> SkyKind {
            if let t, now < Double(t) { return .ahead }
            if let u, let before, now < Double(u) { return before }
            return kind
        }
    }

    /// The message, or a copy of it, on its way: a 2 × 2 block by its top left
    /// cell. It is not drawn inside a shape, before its first step, nor from
    /// an arrival until a later step.
    struct Block: Decodable, Equatable, Sendable {
        struct Step: Decodable, Equatable, Sendable {
            let x, y, t: Int
            let hidden: Bool?
        }
        let steps: [Step]
        let arrivals: [Int]

        fileprivate func step(at now: Double) -> Step? {
            guard let step = steps.last(where: { Double($0.t) <= now }), step.hidden != true else { return nil }
            return arrivals.contains { step.t < $0 && Double($0) <= now } ? nil : step
        }
    }

    /// The cells of a pictogram and when it dims or lights.
    struct Picto: Decodable, Equatable, Sendable {
        struct Change: Decodable, Equatable, Sendable {
            let at: Int
            let dim: Bool
        }
        let cells: [Place]
        let dim: Bool
        let changes: [Change]

        fileprivate func kind(at now: Double) -> SkyKind {
            changes.last { Double($0.at) <= now }?.dim ?? dim ? .pictoDim : .picto
        }
    }

    /// A star that lights for a moment of a cycle.
    struct Twinkle: Decodable, Equatable, Sendable {
        let x, y, on, off: Int
    }

    /// A cell, written `[x, y]` in the files.
    struct Place: Decodable, Hashable, Sendable {
        let x, y: Int

        init(x: Int, y: Int) {
            self.x = x
            self.y = y
        }

        init(from decoder: any Decoder) throws {
            var pair = try decoder.unkeyedContainer()
            x = try pair.decode(Int.self)
            y = try pair.decode(Int.self)
        }
    }

    let cols, rows: Int
    /// When something changes in the story, sorted.
    let instants: [TimeInterval]
    let cells: [Cell]
    let blocks: [Block]
    let pictos: [Picto]
    let twinkles: [Twinkle]
    /// Where no star falls: the shapes, the paths, the plates and Blanche.
    let covered: Set<Place>
    private let seed: Int
    private let density: Double

    /// Any drawing, from a scene file or from values. `covered` keeps the
    /// stars away from what is drawn and from the plates over it.
    init(cols: Int, rows: Int, cells: [Cell], blocks: [Block] = [], pictos: [Picto] = [], twinkles: [Twinkle] = [],
         covered: Set<Place>, seed: Int, density: Double) {
        self.cols = cols
        self.rows = rows
        self.cells = cells
        self.blocks = blocks
        self.pictos = pictos
        self.twinkles = twinkles
        self.covered = covered
        self.seed = seed
        self.density = density
        var times = Set<Int>()
        for cell in cells {
            if let t = cell.t { times.insert(t) }
            if let u = cell.u { times.insert(u) }
        }
        for block in blocks {
            for step in block.steps { times.insert(step.t) }
            times.formUnion(block.arrivals)
        }
        for picto in pictos {
            for change in picto.changes { times.insert(change.at) }
        }
        instants = times.sorted().map(Self.seconds)
    }

    /// Shapes, paths and message, a dot per cell.
    func dots(at time: TimeInterval) -> [Dot] {
        let now = Self.milliseconds(time)
        var kinds: [Place: SkyKind] = [:]
        for cell in cells { kinds[Place(x: cell.x, y: cell.y)] = cell.kind(at: now) }
        for picto in pictos {
            let kind = picto.kind(at: now)
            for place in picto.cells { kinds[place] = kind }
        }
        for block in blocks {
            guard let step = block.step(at: now) else { continue }
            for y in step.y...step.y + 1 {
                for x in step.x...step.x + 1 { kinds[Place(x: x, y: y)] = .message }
            }
        }
        var dots: [Dot] = []
        for (place, kind) in kinds { dots.append(Dot(x: place.x, y: place.y, kind: kind)) }
        return dots.sorted { a, b in a.y == b.y ? a.x < b.x : a.y < b.y }
    }

    /// The picture the story ends on.
    func still() -> [Dot] { dots(at: .infinity) }

    /// The off dots and stars of a sky `width` cells wide, the drawing in its
    /// middle: `x` is negative on its left. Never on a covered cell.
    func field(width: Int) -> [Dot] {
        let left = Self.left(cols: width, of: cols)
        var dots: [Dot] = []
        for y in 0..<rows {
            for x in -left..<max(width, 0) - left where !covered.contains(Place(x: x, y: y)) {
                dots.append(Dot(x: x, y: y, kind: star(x: x, y: y) ?? .off))
            }
        }
        return dots
    }

    /// The star lit at this time of a cycle.
    func twinkle(at time: TimeInterval) -> Dot? {
        let now = Self.milliseconds(time)
        return twinkles.first { Double($0.on) <= now && now < Double($0.off) }.map { Dot(x: $0.x, y: $0.y, kind: .bright) }
    }

    /// The column of a sky `width` cells wide where a drawing of `cols` begins.
    static func left(cols width: Int, of cols: Int) -> Int { (width - cols) >> 1 }

    static func seconds(_ milliseconds: Int) -> TimeInterval { TimeInterval(milliseconds) / 1000 }
    /// Whole, so that the rounding of a date never holds a dot back one step.
    static func milliseconds(_ seconds: TimeInterval) -> Double { (seconds * 1000).rounded() }

    /// The cells between two others, both included (Bresenham), as the paths
    /// of the scene files are drawn.
    static func line(from start: Place, to end: Place) -> [Place] {
        let (dx, dy) = (abs(end.x - start.x), -abs(end.y - start.y))
        let (sx, sy) = (start.x < end.x ? 1 : -1, start.y < end.y ? 1 : -1)
        var (x, y, error) = (start.x, start.y, dx + dy)
        var line: [Place] = []
        while true {
            line.append(Place(x: x, y: y))
            if x == end.x, y == end.y { return line }
            let twice = 2 * error
            if twice >= dy { error += dy; x += sx }
            if twice <= dx { error += dx; y += sy }
        }
    }

    // MARK: Stars

    private func star(x: Int, y: Int) -> SkyKind? {
        let hash = Self.starHash(seed: seed, x: x, y: y)
        guard Double(hash) / 4_294_967_296 < density else { return nil }
        return (hash >> 8) % 8 == 0 ? .bright : .star
    }

    /// The foundation's formula, the same on the web: FNV-1a of
    /// `seed:x:y`, then murmur3's finalizer.
    static func starHash(seed: Int, x: Int, y: Int) -> UInt32 {
        var h: UInt32 = 2_166_136_261
        for byte in "\(seed):\(x):\(y)".utf8 { h = (h ^ UInt32(byte)) &* 16_777_619 }
        h = (h ^ (h >> 16)) &* 0x85eb_ca6b
        h = (h ^ (h >> 13)) &* 0xc2b2_ae35
        return h ^ (h >> 16)
    }
}

extension SkyDrawing: Decodable {
    private enum CodingKeys: CodingKey { case cols, rows, seed, density, cells, covered, message, copies, twinkle, pictos }

    /// A resolved layout of a scene file.
    init(from decoder: any Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        var blocks = try values.decodeIfPresent([Block].self, forKey: .copies) ?? []
        if let message = try values.decodeIfPresent(Block.self, forKey: .message) { blocks.insert(message, at: 0) }
        self.init(cols: try values.decode(Int.self, forKey: .cols),
                  rows: try values.decode(Int.self, forKey: .rows),
                  cells: try values.decode([Cell].self, forKey: .cells),
                  blocks: blocks,
                  pictos: try values.decodeIfPresent([Picto].self, forKey: .pictos) ?? [],
                  twinkles: try values.decode([Twinkle].self, forKey: .twinkle),
                  covered: Set(try values.decode([Place].self, forKey: .covered)),
                  seed: try values.decode(Int.self, forKey: .seed),
                  density: try values.decode(Double.self, forKey: .density))
    }
}
