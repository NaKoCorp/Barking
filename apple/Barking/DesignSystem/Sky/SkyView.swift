import Combine
import SwiftUI
import UIKit

/// How a scene plays: its story once, then its still; or a cycle that starts
/// again every 10 s, with a Pause button.
enum SkyPlay { case once, repeats }

/// A sky scene: one image for VoiceOver, its labels on plates, its key if
/// asked. `pose` changes Blanche's. When its labels do not fit (large text),
/// the key alone names the shapes, and a scene without a key is not drawn;
/// nor is any scene at the accessibility text sizes: the text beside it says
/// what it shows.
struct SkyView: View {
    private let scene: SkyScene
    private let play: SkyPlay
    private let showsKey: Bool
    private let pose: String?

    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var lowPower = ProcessInfo.processInfo.isLowPowerModeEnabled
    @State private var shown = false
    @State private var seen = true
    @State private var clock = SkyClock()

    init(_ scene: SkyScene, play: SkyPlay, showsKey: Bool, pose: String? = nil) {
        self.scene = scene
        self.play = play
        self.showsKey = showsKey
        self.pose = pose
    }

    private var stage: SkyStage {
        SkyStage(shown: shown, seen: seen, active: scenePhase == .active,
                 reduceMotion: reduceMotion, lowPower: lowPower, testsOff: Motion.testsOff)
    }

    var body: some View {
        if !typeSize.isAccessibilitySize {
            let plates = SkyPlate.placed(of: scene, locale: locale, typeSize: typeSize)
            ViewThatFits(in: .horizontal) {
                if let width = SkyPlate.width(for: plates.map(\.frame), over: scene.drawing) {
                    sky(plates).frame(idealWidth: width, maxWidth: .infinity)
                }
                if showsKey {
                    sky([]).frame(idealWidth: CGFloat(scene.drawing.cols) * DotSky.pitch, maxWidth: .infinity)
                }
                EmptyView()
            }
            .onAppear { shown = true }
            .onDisappear { shown = false }
            .onGeometryChange(for: Bool.self) {
                SkyStage.sees($0.size, in: $0.bounds(of: .scrollView))
            } action: { seen = $0 }
            .onReceive(NotificationCenter.default.publisher(for: .NSProcessInfoPowerStateDidChange)
                .receive(on: RunLoop.main)) { _ in lowPower = ProcessInfo.processInfo.isLowPowerModeEnabled }
            // Another scene in the same place tells its own story.
            .onChange(of: scene.id) {
                clock = SkyClock()
                clock.run(stage.runs, at: .now)
            }
            .onChange(of: stage.runs, initial: true) { _, runs in clock.run(runs, at: .now) }
        }
    }

    private func sky(_ plates: [SkyPlate]) -> some View {
        VStack(alignment: .leading, spacing: Space.s3) {
            TimelineView(SkySchedule(clock: clock, play: play,
                                     offsets: play == .once ? scene.drawing.instants : scene.cycleInstants)) { context in
                let time = stage.isStill ? .infinity
                    : clock.time(at: context.date, play: play, story: scene.drawing.instants.last ?? 0)
                SkyPicture(scene: scene, time: time, plates: plates, pose: pose, twinkles: play == .repeats)
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text(verbatim: scene.title(locale)))
            .accessibilityValue(Text(verbatim: scene.description(locale)))
            .accessibilityAddTraits(.isImage)
            .overlay { if play == .repeats, !stage.isStill { pauseButton(clear: plates.map(\.frame)) } }
            if showsKey, !scene.key.isEmpty { SkyKey(entries: scene.key).accessibilityHidden(true) }
        }
        .background(Color.surface, ignoresSafeAreaEdges: [])
        .accessibilityIgnoresInvertColors()
    }

    private func pauseButton(clear plates: [CGRect]) -> some View {
        GeometryReader { geometry in
            let cols = Int(geometry.size.width / DotSky.pitch)
            let corner = SkyCorner.clear(of: scene.drawing, plates: plates, cols: cols)
            Button {
                if clock.isPaused {
                    clock.play()
                    clock.run(stage.runs, at: .now)
                } else {
                    clock.pause()
                }
            } label: {
                let plate = CGFloat(SkyCorner.side) * DotSky.pitch
                PixelIcon(clock.isPaused ? "play" : "pause")
                    .foregroundStyle(Color.fg)
                    .frame(width: plate, height: plate)
                    .background(Color.surface, ignoresSafeAreaEdges: [])
                    .frame(width: 44, height: 44, alignment: corner.alignment)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(Text(verbatim: Self.pauseName(paused: clock.isPaused, title: scene.title(locale), locale: locale)))
            .frame(width: CGFloat(cols) * DotSky.pitch, height: geometry.size.height, alignment: corner.alignment)
        }
    }

    /// The button says what a press does, and to which scene.
    static func pauseName(paused: Bool, title: String, locale: Locale) -> String {
        let bundle = Bundle.strings(for: locale)
        return paused ? String(localized: "Play: \(title)", bundle: bundle, locale: locale)
            : String(localized: "Pause: \(title)", bundle: bundle, locale: locale)
    }
}

// MARK: - The picture

/// A scene at a time: the dots, Blanche, and the plates given.
struct SkyPicture: View {
    let scene: SkyScene
    let time: TimeInterval
    let plates: [SkyPlate]
    var pose: String?
    var twinkles = false

    var body: some View {
        SkyCanvas(drawing: scene.drawing, time: time, twinkles: twinkles)
            .overlay {
                GeometryReader { geometry in
                    let cols = Int(geometry.size.width / DotSky.pitch)
                    let left = CGFloat(SkyDrawing.left(cols: cols, of: scene.drawing.cols)) * DotSky.pitch
                    ForEach(plates.indices, id: \.self) { i in
                        let frame = plates[i].frame
                        Text(verbatim: plates[i].text)
                            .font(.bMeta).foregroundStyle(Color.fg)
                            .fixedSize()
                            .frame(width: frame.width, height: frame.height)
                            .background(Color.surface, ignoresSafeAreaEdges: [])
                            .offset(x: left + frame.minX, y: frame.minY)
                    }
                    if let mascot = scene.mascot {
                        // The frames are those of the scene's own pose.
                        let drawing = pose.map { $0 == mascot.pose ? mascot.drawing(at: time) : $0 } ?? mascot.drawing(at: time)
                        Image(decorative: "blanche-\(drawing)")
                            .interpolation(.none)
                            .offset(x: left + CGFloat(mascot.x) * DotSky.pitch, y: CGFloat(mascot.y) * DotSky.pitch)
                    }
                }
            }
    }
}

/// The dots of any drawing at a time, on `surface`: as wide as it is given,
/// the drawing in its middle, never scaled.
struct SkyCanvas: View {
    let drawing: SkyDrawing
    let time: TimeInterval
    var twinkles = false
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        ZStack {
            // Drawn again when the drawing or its size changes, not at each step.
            SkyField(drawing: drawing).equatable()
            Canvas { context, size in
                let cols = Int(size.width / DotSky.pitch)
                let lit = twinkles ? [drawing.twinkle(at: time)].compactMap(\.self) : []
                context.draw(lit + drawing.dots(at: time), left: CGFloat(SkyDrawing.left(cols: cols, of: drawing.cols)),
                             contrast: contrast)
            }
        }
        .frame(height: CGFloat(drawing.rows) * DotSky.pitch)
        .background(Color.surface, ignoresSafeAreaEdges: [])
    }
}

/// The off dots and the stars. The cells kept clear of stars are off here:
/// what is lit is drawn over them.
private struct SkyField: View, Equatable {
    let drawing: SkyDrawing
    @Environment(\.colorSchemeContrast) private var contrast

    nonisolated static func == (a: Self, b: Self) -> Bool { a.drawing == b.drawing }

    var body: some View {
        Canvas { context, size in
            let cols = Int(size.width / DotSky.pitch)
            context.draw(drawing.covered.map { .init(x: $0.x, y: $0.y, kind: .off) } + drawing.field(width: cols),
                         left: CGFloat(SkyDrawing.left(cols: cols, of: drawing.cols)), contrast: contrast)
        }
    }
}

private extension GraphicsContext {
    /// `left` is the column of the cell `x = 0`.
    func draw(_ dots: [SkyDrawing.Dot], left: CGFloat, contrast: ColorSchemeContrast) {
        let pitch = DotSky.pitch
        for (kind, dots) in Dictionary(grouping: dots, by: \.kind) where contrast == .standard || !kind.isDecorative {
            let side = pitch * kind.share
            let inset = (pitch - side) / 2
            var path = Path()
            for dot in dots {
                path.addEllipse(in: CGRect(x: (left + CGFloat(dot.x)) * pitch + inset, y: CGFloat(dot.y) * pitch + inset,
                                           width: side, height: side))
            }
            fill(path, with: .color(kind.color))
        }
    }
}

// MARK: - Plates

/// A label over a sky, measured: its frame in points of the drawing. It
/// covers at least the cells the scene keeps for it, and grows with its text.
struct SkyPlate {
    let text: String
    let frame: CGRect

    static func placed(of scene: SkyScene, locale: Locale, typeSize: DynamicTypeSize) -> [SkyPlate] {
        scene.plates.map { plate in
            let text = plate.text.text(locale)
            let size = size(of: text, typeSize: typeSize)
            let pitch = DotSky.pitch
            return SkyPlate(text: text, frame: CGRect(x: CGFloat(plate.x) * pitch, y: CGFloat(plate.y) * pitch,
                                                      width: max(CGFloat(plate.w) * pitch, size.width + 12),
                                                      height: max(CGFloat(plate.h) * pitch, size.height)))
        }
    }

    /// What a `Text` in `bMeta` takes, known before it is laid out.
    static func size(of text: String, typeSize: DynamicTypeSize) -> CGSize {
        let traits = UITraitCollection(preferredContentSizeCategory: UIContentSizeCategory(typeSize))
        let metrics = UIFontMetrics(forTextStyle: .caption1)
        let font = UIFont(name: "FiraCode-Regular", size: 12).map { metrics.scaledFont(for: $0, compatibleWith: traits) }
            ?? .preferredFont(forTextStyle: .caption1, compatibleWith: traits)
        let size = (text as NSString).size(withAttributes: [.font: font])
        return CGSize(width: size.width.rounded(.up), height: size.height.rounded(.up))
    }

    /// The narrowest sky that holds these plates, or nil when none does: one
    /// meets another, leaves the sky by its edge, or hides a shape it names.
    static func width(for frames: [CGRect], over drawing: SkyDrawing) -> CGFloat? {
        let pitch = DotSky.pitch
        for (i, frame) in frames.enumerated() where frames.dropFirst(i + 1).contains(where: frame.intersects) { return nil }
        let shapes = drawing.still().filter { $0.kind != .off }
            .map { CGRect(x: CGFloat($0.x) * pitch, y: CGFloat($0.y) * pitch, width: pitch, height: pitch) }
        let height = CGFloat(drawing.rows) * pitch
        guard frames.allSatisfy({ frame in
            frame.minY >= 0 && frame.maxY <= height && !shapes.contains(where: frame.intersects)
        }) else { return nil }
        let start = min(0, frames.map(\.minX).min() ?? 0)
        let end = max(CGFloat(drawing.cols) * pitch, frames.map(\.maxX).max() ?? 0)
        var cols = drawing.cols
        while true {
            let left = SkyDrawing.left(cols: cols, of: drawing.cols)
            if CGFloat(-left) * pitch <= start, CGFloat(cols - left) * pitch >= end { return CGFloat(cols) * pitch }
            cols += 1
        }
    }
}

// MARK: - The key

/// One line per kind of shape: a sample of it and its word.
private struct SkyKey: View {
    let entries: [SkyScene.KeyEntry]
    @Environment(\.locale) private var locale

    var body: some View {
        FlowLayout(spacing: Space.s2) {
            ForEach(entries.indices, id: \.self) { i in
                HStack(spacing: Space.s2) {
                    if let name = entries[i].name {
                        PixelIcon(name, size: .small).foregroundStyle(entries[i].kind.color)
                    } else {
                        SkySample(kind: entries[i].kind)
                    }
                    Text(verbatim: entries[i].words.text(locale)).font(.bMeta).foregroundStyle(Color.fgMuted)
                }
                .padding(.trailing, Space.s2)
            }
        }
    }
}

/// The dots of a shape, in a box of 3 cells, or 5 when it shines.
private struct SkySample: View {
    let kind: SkyKind
    @Environment(\.colorSchemeContrast) private var contrast

    /// The rows of the sample: `#` is the kind, `o` an off dot.
    private var rows: [String] {
        switch kind {
        case .relay: [" # ", "###", " # "]
        case .relayDown: [" # ", "#o#", " # "]
        case .kept: ["  #  ", "  #  ", "#####", "  #  ", "  #  "]
        case .phone: ["###", "###", "###"]
        case .received: ["  #  ", " ### ", "#####", " ### ", "  #  "]
        case .sealed, .provider: ["###", "# #", "###"]
        case .message: ["##", "##"]
        default: ["###"]
        }
    }

    var body: some View {
        let rows = rows
        let dots = rows.enumerated().flatMap { y, row in
            row.enumerated().compactMap { x, mark -> SkyDrawing.Dot? in
                mark == " " ? nil : .init(x: x, y: y, kind: mark == "o" ? .off : kind)
            }
        }
        let cells = CGSize(width: rows[0].count, height: rows.count)
        let box = CGFloat(max(3, rows.count)) * DotSky.pitch
        Canvas { context, _ in context.draw(dots, left: 0, contrast: contrast) }
            .frame(width: cells.width * DotSky.pitch, height: cells.height * DotSky.pitch)
            .frame(width: box, height: box)
    }
}

// MARK: - The Pause button's place

/// The corner of a sky that holds the Pause button: its plate is 8 cells
/// wide, the touch target around it 44 pt.
enum SkyCorner: CaseIterable {
    case topTrailing, bottomTrailing, topLeading, bottomLeading

    static let side = 8

    var alignment: Alignment {
        switch self {
        case .topTrailing: .topTrailing
        case .bottomTrailing: .bottomTrailing
        case .topLeading: .topLeading
        case .bottomLeading: .bottomLeading
        }
    }

    /// The plate, in cells of a sky.
    func plate(cols: Int, rows: Int) -> CGRect {
        let trailing = self == .topTrailing || self == .bottomTrailing
        let bottom = self == .bottomTrailing || self == .bottomLeading
        return CGRect(x: trailing ? cols - Self.side : 0, y: bottom ? rows - Self.side : 0, width: Self.side, height: Self.side)
    }

    /// The first corner whose plate hides nothing of the drawing: no shape,
    /// path, label or Blanche.
    static func clear(of drawing: SkyDrawing, plates: [CGRect], cols: Int) -> SkyCorner {
        let left = SkyDrawing.left(cols: cols, of: drawing.cols)
        return allCases.first { corner in
            let plate = corner.plate(cols: cols, rows: drawing.rows).offsetBy(dx: CGFloat(-left), dy: 0)
            let points = plate.applying(CGAffineTransform(scaleX: DotSky.pitch, y: DotSky.pitch))
            return !drawing.covered.contains { plate.contains(CGPoint(x: $0.x, y: $0.y)) }
                && !plates.contains(where: points.intersects)
        } ?? .topTrailing
    }
}

// MARK: - Playing

/// What decides whether a sky moves.
struct SkyStage: Equatable {
    /// The view is on a screen, and half of it in its scroll view.
    var shown = false, seen = false
    /// The app is in front.
    var active = false
    var reduceMotion = false, lowPower = false, testsOff = false

    /// The still, and no Pause button.
    var isStill: Bool { reduceMotion || lowPower || testsOff }
    var runs: Bool { shown && seen && active && !isStill }

    /// At least half of a view of this size is within `bounds`, what its
    /// scroll view shows; nil when it is in none.
    static func sees(_ size: CGSize, in bounds: CGRect?) -> Bool {
        guard let bounds else { return true }
        let part = CGRect(origin: .zero, size: size).intersection(bounds)
        return !part.isNull && part.width * part.height * 2 >= size.width * size.height
    }
}

/// The time a scene is at. It goes on only while it runs: out of sight or in
/// the background it waits, so a story is never told from the start again.
struct SkyClock: Equatable {
    /// The person's own Pause.
    private(set) var isPaused = false
    /// What was played before the last stop.
    private var played: TimeInterval = 0
    private var resumed: Date?

    /// When the story would have begun had it never stopped; nil at rest.
    var origin: Date? { isPaused ? nil : resumed?.addingTimeInterval(-played) }

    mutating func run(_ runs: Bool, at now: Date) {
        if runs {
            resumed = resumed ?? now
        } else if let start = resumed {
            played += max(0, now.timeIntervalSince(start))
            resumed = nil
        }
    }

    mutating func pause() { isPaused = true }

    /// From the beginning, as soon as it runs.
    mutating func play() { self = SkyClock() }

    /// The time in the cycle, or infinity on the still. `story` is when the
    /// last thing of the story happens.
    func time(at date: Date, play: SkyPlay, story: TimeInterval) -> TimeInterval {
        guard !isPaused else { return .infinity }
        let elapsed = max(0, origin.map(date.timeIntervalSince) ?? played)
        // To the millisecond, as the files: a date is a rounded number.
        let time = SkyDrawing.milliseconds(elapsed) / 1000
        return switch play {
        case .once: time >= story ? .infinity : time
        case .repeats: time.truncatingRemainder(dividingBy: DotSky.sceneCycle)
        }
    }
}

/// The dates at which a playing scene is drawn: its instants, once or in each
/// cycle, and nothing between them.
struct SkySchedule: TimelineSchedule {
    let clock: SkyClock
    let play: SkyPlay
    let offsets: [TimeInterval]

    func entries(from start: Date, mode: TimelineScheduleMode) -> AnySequence<Date> {
        guard let origin = clock.origin else { return AnySequence([start]) }
        var offsets = offsets.first == 0 ? offsets : [0] + offsets
        // A `TimelineView` never draws the last date of a schedule that ends:
        // one more, on which nothing changes, lets it draw the still.
        if play == .once { offsets.append((offsets.last ?? 0) + DotSky.dotStep) }
        let cycle = DotSky.sceneCycle
        let date = { [offsets] (i: Int) -> Date in
            origin.addingTimeInterval(TimeInterval(i / offsets.count) * cycle + offsets[i % offsets.count])
        }
        let end = play == .once ? offsets.count : Int.max
        // The first is what shows at `start`.
        let cycles = play == .once ? 0 : max(0, Int(start.timeIntervalSince(origin) / cycle))
        var first = cycles * offsets.count
        while first + 1 < end, date(first + 1) <= start { first += 1 }
        return AnySequence((first..<end).lazy.map(date))
    }
}

#if DEBUG
#Preview("A scene that repeats, with its key") {
    if let scene = SkyScene.load("relay-down") {
        SkyView(scene, play: .repeats, showsKey: true).padding(Space.gutter).background(Color.surface, ignoresSafeAreaEdges: [])
    }
}
#endif
