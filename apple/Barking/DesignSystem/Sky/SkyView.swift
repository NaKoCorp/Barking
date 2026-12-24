import Combine
import SwiftUI
import UIKit

/// How a scene plays: its story once, then its still; or a cycle that starts
/// again every 10 s, with a Pause button.
enum SkyPlay { case once, repeats }

/// A sky scene: one image for VoiceOver, its labels on plates, its key if
/// asked. `pose` changes Blanche's. `waits` keeps it on its first picture
/// while another scene of the screen plays, and `onEnd` says that nothing in
/// it moves any more, or that it does not fit. `gap` is room under it, which
/// goes with it when it is not drawn. `told` outlives it and says that its
/// story has begun: it then stands on its still. When its labels do not fit (large text),
/// the key alone names the shapes, and a scene without a key is not drawn;
/// nor is any scene at the accessibility text sizes: the text beside it says
/// what it shows.
struct SkyView: View {
    private let scene: SkyScene
    private let play: SkyPlay
    private let showsKey: Bool
    private let pose: String?
    private let waits: Bool
    private let gap: CGFloat
    private let told: Binding<Bool>?
    private let onEnd: () -> Void

    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var typeSize
    @State private var measured = SkyMeasuredPlates<String>()

    init(_ scene: SkyScene, play: SkyPlay, showsKey: Bool, pose: String? = nil,
         waits: Bool = false, gap: CGFloat = 0, told: Binding<Bool>? = nil, onEnd: @escaping () -> Void = {}) {
        self.scene = scene
        self.play = play
        self.showsKey = showsKey
        self.pose = pose
        self.waits = waits
        self.gap = gap
        self.told = told
        self.onEnd = onEnd
    }

    var body: some View {
        let key = scene.key.map { SkyKey.Entry(kind: $0.kind, name: $0.name, text: $0.words.text(locale)) }
        SkyPlayer(id: scene.id, told: told, drawing: scene.drawing, play: play,
                  offsets: play == .once ? scene.drawing.instants : scene.cycleInstants,
                  plates: { measured.plates(of: scene, locale: locale, typeSize: typeSize) },
                  key: showsKey ? key : nil,
                  title: scene.title(locale), description: Text(verbatim: scene.description(locale)),
                  mascot: scene.mascot, pose: pose, waits: waits, gap: gap, onEnd: onEnd)
    }

    /// The button says what a press does, and to which scene.
    static func pauseName(paused: Bool, title: String, locale: Locale) -> String {
        let bundle = Bundle.strings(for: locale)
        return paused ? String(localized: "Play: \(title)", bundle: bundle, locale: locale)
            : String(localized: "Pause: \(title)", bundle: bundle, locale: locale)
    }
}

/// Any drawing, playing: what `SkyView` does with a scene file, for a drawing
/// made from values too. `id` is what it shows.
struct SkyPlayer<ID: Equatable>: View {
    let id: ID
    /// Another `id` in the same place tells its own story, or, when false,
    /// shows its still at once.
    var retells = true
    /// Kept by a view that outlives this one: true once the story has begun.
    /// This view, made again, then shows its still at once.
    var told: Binding<Bool>?
    let drawing: SkyDrawing
    let play: SkyPlay
    /// When the picture changes: the story, or the whole cycle.
    let offsets: [TimeInterval]
    /// The plates at this text size and the sky they need, nil when they do
    /// not fit. Not asked for at the accessibility sizes.
    let plates: () -> ([SkyPlate], CGFloat?)
    /// nil: not shown.
    let key: [SkyKey.Entry]?
    /// Under the key, and only when the sky is drawn.
    var footnote: String?
    let title: String
    let description: Text
    var mascot: SkyScene.Mascot?
    var pose: String?
    var waits = false
    var gap: CGFloat = 0
    /// Runs along the paths for as long as it is given and the sky is seen.
    var light: SkyLight?
    var onEnd: () -> Void = {}

    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(\.scenePhase) private var scenePhase
    @Environment(LockController.self) private var lock: LockController?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var lowPower = ProcessInfo.processInfo.isLowPowerModeEnabled
    @State private var shown = false
    /// False until its place is known: a scene below the fold has not begun.
    @State private var seen = false
    @State private var clock = SkyClock()

    private var stage: SkyStage {
        SkyStage(shown: shown, seen: seen, active: scenePhase == .active && lock?.covered != true, waits: waits,
                 reduceMotion: reduceMotion, lowPower: lowPower, testsOff: Motion.testsOff)
    }

    var body: some View {
        if !typeSize.isAccessibilitySize {
            let (plates, width) = self.plates()
            ViewThatFits(in: .horizontal) {
                if let width {
                    sky(plates).frame(idealWidth: width, maxWidth: .infinity)
                }
                if key != nil {
                    sky([]).frame(idealWidth: CGFloat(drawing.cols) * DotSky.pitch, maxWidth: .infinity)
                }
                Color.clear.frame(width: 0, height: 0).onAppear(perform: onEnd)
            }
            .onAppear {
                if told?.wrappedValue == true { clock.finish() }
                shown = true
            }
            .onDisappear { shown = false }
            .onGeometryChange(for: Bool.self) {
                SkyStage.sees($0.size, in: $0.bounds(of: .scrollView))
            } action: { seen = $0 }
            .onReceive(NotificationCenter.default.publisher(for: .NSProcessInfoPowerStateDidChange)
                .receive(on: RunLoop.main)) { _ in lowPower = ProcessInfo.processInfo.isLowPowerModeEnabled }
            // A story cut short by leaving the screen is over: on the way back
            // it would move along with the one that follows it.
            .onChange(of: shown && seen) { _, inView in
                guard !inView, play == .once, clock.hasBegun else { return }
                clock.finish()
                onEnd()
            }
            .onChange(of: id) {
                clock = SkyClock()
                if !retells { clock.finish() }
                clock.run(stage.runs, at: .now)
            }
            .onChange(of: stage.runs, initial: true) { _, runs in
                clock.run(runs, at: .now)
                if runs { told?.wrappedValue = true }
            }
        }
    }

    private func sky(_ plates: [SkyPlate]) -> some View {
        VStack(alignment: .leading, spacing: Space.s3) {
            TimelineView(SkySchedule(clock: clock, play: play, offsets: offsets)) { context in
                let time = stage.isStill ? .infinity
                    : clock.time(at: context.date, play: play, story: drawing.instants.last ?? 0)
                SkyPicture(drawing: drawing, time: time, play: play, plates: plates, mascot: mascot, pose: pose)
                    .onChange(of: time == .infinity, initial: true) { _, ended in if ended { onEnd() } }
            }
            .overlay { if let light, stage.runs { SkyLightView(light: light, cols: drawing.cols) } }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text(verbatim: title))
            .accessibilityValue(description)
            .accessibilityAddTraits(.isImage)
            .overlay { if play == .repeats, !stage.isStill { pauseButton(clear: plates.map(\.frame)) } }
            if let key, !key.isEmpty { SkyKey(entries: key).accessibilityHidden(true) }
            if let footnote {
                Text(verbatim: footnote).font(.bBodySmall).foregroundStyle(Color.fgMuted)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .background(Color.surface, ignoresSafeAreaEdges: [])
        .accessibilityIgnoresInvertColors()
        .padding(.bottom, gap)
    }

    private func pauseButton(clear plates: [CGRect]) -> some View {
        GeometryReader { geometry in
            let cols = Int(geometry.size.width / DotSky.pitch)
            let corner = SkyCorner.clear(of: drawing, plates: plates, cols: cols)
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
            .accessibilityLabel(Text(verbatim: SkyView.pauseName(paused: clock.isPaused, title: title, locale: locale)))
            .frame(width: CGFloat(cols) * DotSky.pitch, height: geometry.size.height, alignment: corner.alignment)
        }
    }
}

// MARK: - The picture

/// A drawing at a time, the plates over it, and Blanche if it has her.
struct SkyPicture: View {
    let drawing: SkyDrawing
    let time: TimeInterval
    /// Stars twinkle and Blanche blinks only in a sky that repeats.
    let play: SkyPlay
    let plates: [SkyPlate]
    var mascot: SkyScene.Mascot?
    var pose: String?

    var body: some View {
        SkyCanvas(drawing: drawing, time: time, twinkles: play == .repeats)
            .overlay {
                GeometryReader { geometry in
                    let cols = Int(geometry.size.width / DotSky.pitch)
                    let left = CGFloat(SkyDrawing.left(cols: cols, of: drawing.cols)) * DotSky.pitch
                    ForEach(plates.indices, id: \.self) { i in
                        let frame = plates[i].frame
                        Text(verbatim: plates[i].text)
                            .font(.bMeta).foregroundStyle(Color.fg)
                            .fixedSize()
                            .frame(width: frame.width, height: frame.height)
                            .background(Color.surface, ignoresSafeAreaEdges: [])
                            .offset(x: left + frame.minX, y: frame.minY)
                    }
                    if let mascot {
                        Image(decorative: "blanche-\(mascot.drawing(at: time, play: play, pose: pose))")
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

/// A light that runs along paths, over a drawing that does not move: an
/// activity, not a message, which would be a block.
struct SkyLight: Equatable {
    /// Its length, and from one to the next, in cells. A dot lights about
    /// twice a second: never a flash.
    static let length = 3, period = 12

    let paths: [[SkyDrawing.Place]]

    /// The dots lit at a step: each step moves them one cell on.
    func dots(step: Int) -> [SkyDrawing.Dot] {
        var places = Set<SkyDrawing.Place>()
        for path in paths {
            for (i, place) in path.enumerated() where ((step - i) % Self.period + Self.period) % Self.period < Self.length {
                places.insert(place)
            }
        }
        return places.map { SkyDrawing.Dot(x: $0.x, y: $0.y, kind: .message) }
    }
}

private struct SkyLightView: View {
    let light: SkyLight
    /// Of the drawing under it.
    let cols: Int
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        TimelineView(.periodic(from: .now, by: DotSky.dotStep)) { context in
            let step = Int((context.date.timeIntervalSinceReferenceDate / DotSky.dotStep).rounded())
            Canvas { canvas, size in
                let left = SkyDrawing.left(cols: Int(size.width / DotSky.pitch), of: cols)
                canvas.draw(light.dots(step: step), left: CGFloat(left), contrast: contrast)
            }
        }
        .allowsHitTesting(false)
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

extension GraphicsContext {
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
        size(of: text, in: font(typeSize))
    }

    static func font(_ typeSize: DynamicTypeSize) -> UIFont {
        let traits = UITraitCollection(preferredContentSizeCategory: UIContentSizeCategory(typeSize))
        let metrics = UIFontMetrics(forTextStyle: .caption1)
        return UIFont(name: "FiraCode-Regular", size: 12).map { metrics.scaledFont(for: $0, compatibleWith: traits) }
            ?? .preferredFont(forTextStyle: .caption1, compatibleWith: traits)
    }

    static func size(of text: String, in font: UIFont) -> CGSize {
        let size = (text as NSString).size(withAttributes: [.font: font])
        return CGSize(width: size.width.rounded(.up), height: size.height.rounded(.up))
    }

    /// The narrowest sky that holds these plates, or nil when none does: one
    /// meets another, leaves the sky by its edge, or hides a shape it names.
    static func width(for frames: [CGRect], over drawing: SkyDrawing) -> CGFloat? {
        let pitch = DotSky.pitch
        for (i, frame) in frames.enumerated() where frames.dropFirst(i + 1).contains(where: frame.intersects) { return nil }
        let height = CGFloat(drawing.rows) * pitch
        guard frames.allSatisfy({ $0.minY >= 0 && $0.maxY <= height }) else { return nil }
        for dot in drawing.still() where dot.kind != .off {
            let shape = CGRect(x: CGFloat(dot.x) * pitch, y: CGFloat(dot.y) * pitch, width: pitch, height: pitch)
            if frames.contains(where: shape.intersects) { return nil }
        }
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

/// The plates of a view and the sky they need, measured again only when the
/// scene, the language or the text size changes, not at each `body`. `ID` is
/// all that the words and the places depend on besides these two.
@MainActor
final class SkyMeasuredPlates<ID: Equatable> {
    private var last: (id: ID, locale: Locale, typeSize: DynamicTypeSize, plates: [SkyPlate], width: CGFloat?)?

    func plates(of id: ID, locale: Locale, typeSize: DynamicTypeSize,
                measure: () -> ([SkyPlate], CGFloat?)) -> ([SkyPlate], CGFloat?) {
        if let last, last.id == id, last.locale == locale, last.typeSize == typeSize { return (last.plates, last.width) }
        let (plates, width) = measure()
        last = (id, locale, typeSize, plates, width)
        return (plates, width)
    }
}

extension SkyMeasuredPlates<String> {
    func plates(of scene: SkyScene, locale: Locale, typeSize: DynamicTypeSize) -> ([SkyPlate], CGFloat?) {
        plates(of: scene.id, locale: locale, typeSize: typeSize) {
            let plates = SkyPlate.placed(of: scene, locale: locale, typeSize: typeSize)
            return (plates, SkyPlate.width(for: plates.map(\.frame), over: scene.drawing))
        }
    }
}

// MARK: - The key

/// One line per kind of shape: a sample of it and its word.
struct SkyKey: View {
    struct Entry {
        let kind: SkyKind
        /// A pictogram's.
        let name: String?
        let text: String
    }
    let entries: [Entry]

    var body: some View {
        FlowLayout(spacing: Space.s2) {
            ForEach(entries.indices, id: \.self) { i in
                HStack(spacing: Space.s2) {
                    if let name = entries[i].name {
                        PixelIcon(name, size: .small).foregroundStyle(entries[i].kind.color)
                    } else {
                        SkySample(kind: entries[i].kind)
                    }
                    Text(verbatim: entries[i].text).font(.bMeta).foregroundStyle(Color.fgMuted)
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

    private static func dots(_ rows: [String], _ kind: SkyKind) -> [SkyDrawing.Dot] {
        var dots: [SkyDrawing.Dot] = []
        for (y, row) in rows.enumerated() {
            for (x, mark) in row.enumerated() where mark != " " {
                dots.append(.init(x: x, y: y, kind: mark == "o" ? .off : kind))
            }
        }
        return dots
    }

    var body: some View {
        let rows = rows
        let dots = Self.dots(rows, kind)
        let cells = CGSize(width: rows[0].count, height: rows.count)
        let box = CGFloat(max(3, rows.count)) * DotSky.pitch
        Canvas { context, _ in context.draw(dots, left: 0, contrast: contrast) }
            .frame(width: cells.width * DotSky.pitch, height: cells.height * DotSky.pitch)
            .frame(width: box, height: box)
    }
}

// MARK: - The Pause button's place

/// The corner of a sky that holds the Pause button: its plate is the 24 pt of
/// the icon, whose drawing keeps clear of its own edges, so that it hides no
/// label even at large text sizes. The touch target around it is 44 pt.
enum SkyCorner: CaseIterable {
    case topTrailing, bottomTrailing, topLeading, bottomLeading

    static let side = 6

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
        let pitch = DotSky.pitch
        for corner in allCases {
            let plate = corner.plate(cols: cols, rows: drawing.rows).offsetBy(dx: CGFloat(-left), dy: 0)
            let points = CGRect(x: plate.minX * pitch, y: plate.minY * pitch, width: plate.width * pitch, height: plate.height * pitch)
            let taken = drawing.covered.contains { plate.contains(CGPoint(x: $0.x, y: $0.y)) }
            if !taken, !plates.contains(where: points.intersects) { return corner }
        }
        return .topTrailing
    }
}

// MARK: - Playing

/// What decides whether a sky moves.
struct SkyStage: Equatable {
    /// The view is on a screen, and half of it in its scroll view.
    var shown = false, seen = false
    /// The app is in front, and not under the cover of its lock.
    var active = false
    /// Another scene of the screen plays first.
    var waits = false
    var reduceMotion = false, lowPower = false, testsOff = false

    /// The still, and no Pause button.
    var isStill: Bool { reduceMotion || lowPower || testsOff }
    var runs: Bool { shown && seen && active && !waits && !isStill }

    /// At least half of a view of this size is within `bounds`, what its
    /// scroll view shows; nil when it is in none. A sky that did not fit has
    /// no size, and nobody sees it.
    static func sees(_ size: CGSize, in bounds: CGRect?) -> Bool {
        guard size.width > 0, size.height > 0 else { return false }
        guard let bounds else { return true }
        let part = CGRect(origin: .zero, size: size).intersection(bounds)
        return !part.isNull && part.width * part.height * 2 >= size.width * size.height
    }
}

/// The time a scene is at. It goes on only while it runs: in the background,
/// or out of sight if it repeats, it waits, so a story is never told from the
/// start again.
struct SkyClock: Equatable {
    /// The person's own Pause.
    private(set) var isPaused = false
    /// What was played before the last stop.
    private var played: TimeInterval = 0
    private var resumed: Date?
    /// Nothing more to play: the still, for good.
    private var isOver = false

    var hasBegun: Bool { resumed != nil || played > 0 }

    /// When the story would have begun had it never stopped; nil at rest.
    var origin: Date? { isPaused || isOver ? nil : resumed?.addingTimeInterval(-played) }

    mutating func run(_ runs: Bool, at now: Date) {
        if runs {
            resumed = resumed ?? now
        } else if let start = resumed {
            played += max(0, now.timeIntervalSince(start))
            resumed = nil
        }
    }

    mutating func pause() { isPaused = true }

    mutating func finish() { isOver = true }

    /// From the beginning, as soon as it runs.
    mutating func play() { self = SkyClock() }

    /// The time in the cycle, or infinity on the still. `story` is when the
    /// last thing of the story happens.
    func time(at date: Date, play: SkyPlay, story: TimeInterval) -> TimeInterval {
        guard !isPaused, !isOver else { return .infinity }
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
