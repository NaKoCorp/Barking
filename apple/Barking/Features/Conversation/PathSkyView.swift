import SwiftUI

/// The path as a sky in the message sheet, above the steps that say all of it.
struct MessagePathSky: View {
    @Bindable var model: MessageSheetModel

    var body: some View {
        // On whole minutes, when a packet expires: a sheet left open past
        // that no longer shows a relay as keeping the message.
        TimelineView(.everyMinute) { context in
            if let sky = model.pathSky(now: context.date) {
                PathSkyView(sky: sky, contact: model.contactName, told: $model.pathTold)
            }
        }
    }
}

/// The path of a message as a sky, once, above its written delivery, and
/// under it what this iPhone does not know. It draws only what `PathSky`
/// holds. At the accessibility text sizes the notes stay alone: the steps
/// below say what the sky shows.
struct PathSkyView: View {
    let sky: PathSky
    let contact: String
    /// Kept by the sheet, which outlives this view.
    var told: Binding<Bool>?
    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var typeSize
    @State private var measured = SkyMeasuredPlates<Subject>()

    private struct Subject: Equatable {
        let sky: PathSky
        let contact: String
    }

    var body: some View {
        let drawing = SkyDrawing.path(sky)
        let notes = sky.notes.filter { !Self.countsRelays($0) }
        let counted = sky.notes.first(where: Self.countsRelays)?.text(contact: contact, locale: locale)
        VStack(alignment: .leading, spacing: 0) {
            // A new state shows at once: the story is told when it appears.
            SkyPlayer(id: sky, retells: false, told: told, drawing: drawing, play: .once, offsets: drawing.instants,
                      plates: {
                          measured.plates(of: Subject(sky: sky, contact: contact), locale: locale, typeSize: typeSize) {
                              let plates = Self.plates(sky, contact: contact, locale: locale, typeSize: typeSize)
                              return (plates, SkyPlate.width(for: plates.map(\.frame), over: drawing))
                          }
                      },
                      key: Self.key(sky, locale: locale),
                      footnote: counted,
                      title: Self.word("Path of the message", locale), description: Text(Self.spoken(sky, contact: contact, locale: locale)),
                      gap: notes.isEmpty ? 0 : counted == nil ? Space.s3 : Space.s1)
                .accessibilityIdentifier("sheet.path")
            ForEach(notes.indices, id: \.self) { i in
                Text(verbatim: notes[i].text(contact: contact, locale: locale))
                    .font(.bBodySmall).foregroundStyle(Color.fgMuted)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, i > 0 ? Space.s1 : 0)
            }
        }
        .padding(.top, typeSize.isAccessibilitySize && notes.isEmpty ? 0 : Space.section)
    }

    /// "2 other relays": other than those drawn, so it goes with the sky.
    private static func countsRelays(_ note: PathSky.Note) -> Bool {
        if case .others = note { return true }
        return false
    }

    // MARK: Words

    private static func word(_ key: String.LocalizationValue, _ locale: Locale) -> String {
        String(localized: key, bundle: .strings(for: locale), locale: locale)
    }

    /// What VoiceOver says of the sky, the relays spelled out each time they
    /// are named. The contact's name takes its place after: one that reads
    /// like an identifier stays a name.
    static func spoken(_ sky: PathSky, contact: String, locale: Locale) -> AttributedString {
        let place = "\u{FFFC}"
        let named = !contact.allSatisfy(\.isWhitespace)
        var text = AttributedString(sky.description(contact: named ? place : contact, locale: locale))
        for relay in sky.relays {
            var rest = text.startIndex
            while let range = text[rest...].range(of: relay.node) {
                text[range].accessibilitySpeechSpellsOutCharacters = true
                rest = range.upperBound
            }
        }
        guard named, !contact.contains(place) else { return text }
        while let range = text.range(of: place) { text.replaceSubrange(range, with: AttributedString(contact)) }
        return text
    }

    /// A line per kind of shape drawn, from the first picture to the still. A
    /// relay that shines took the message; that it still has it is more than
    /// this iPhone knows.
    static func key(_ sky: PathSky, locale: Locale) -> [SkyKey.Entry] {
        var entries = [SkyKey.Entry(kind: .phone, name: nil, text: word("phone", locale))]
        if sky.arrived { entries.append(.init(kind: .received, name: nil, text: word("message received", locale))) }
        // All of them, until the copy goes in.
        if !sky.relays.isEmpty { entries.append(.init(kind: .relay, name: nil, text: word("relay", locale))) }
        if sky.relays.contains(where: \.keeps) {
            entries.append(.init(kind: .kept, name: nil, text: word("relay where the message was left", locale)))
        }
        if !sky.relays.isEmpty {
            entries.append(.init(kind: .route, name: nil, text: word("path taken", locale)))
            // The copy that moves, as in the key of a scene.
            entries.append(.init(kind: .message, name: nil, text: word("message", locale)))
        }
        return entries
    }

    // MARK: Plates

    /// "you" outside this iPhone, the identifiers beside the relays, on the
    /// side without paths, and the contact's name under their phone, cut at
    /// its end where the identifiers begin. The list below has it whole.
    static func plates(_ sky: PathSky, contact: String, locale: Locale, typeSize: DynamicTypeSize) -> [SkyPlate] {
        let pitch = DotSky.pitch
        let places = PathPlaces(sky)
        func plate(_ text: String, x: (CGFloat) -> CGFloat, midY: CGFloat) -> SkyPlate {
            let size = SkyPlate.size(of: text, typeSize: typeSize)
            let width = size.width + padding
            let height = max(5 * pitch, size.height)
            return SkyPlate(text: text, frame: CGRect(x: x(width), y: midY - height / 2, width: width, height: height))
        }

        let middle = (CGFloat(PathPlaces.middle) + 0.5) * pitch
        let phone = CGFloat(PathPlaces.phone)
        // Two cells for its block and what makes it shine, and a little air.
        let you = plate(word("you", locale), x: { (phone - 2) * pitch - 2 - $0 }, midY: middle)

        let beside = CGFloat(PathPlaces.relay + 4) * pitch
        var plates = [you]
        var start = beside
        for (relay, row) in zip(sky.relays, places.rows) {
            let id = plate(relay.node, x: { _ in beside }, midY: (CGFloat(row) + 0.5) * pitch)
            plates.append(id)
            start = max(start, id.frame.maxX + pitch)
        }

        let end = CGFloat(PathPlaces.cols) * pitch
        let centre = (CGFloat(PathPlaces.contact) + 0.5) * pitch
        let blank = contact.allSatisfy(\.isWhitespace)
        let line = blank ? word("your contact", locale) : contact.components(separatedBy: .newlines).joined(separator: " ")
        let name = SkyPlate.cut(line, to: end - start - padding, typeSize: typeSize)
        var under = plate(name, x: { min(max(centre - $0 / 2, start), end - $0) }, midY: 0).frame
        under.origin.y = CGFloat(PathPlaces.middle + 4) * pitch
        plates.append(SkyPlate(text: name, frame: under))

        guard places.mirrored else { return plates }
        return plates.map { plate in
            var frame = plate.frame
            frame.origin.x = end - frame.maxX
            return SkyPlate(text: plate.text, frame: frame)
        }
    }

    private static let padding: CGFloat = 12
}

extension SkyPlate {
    /// `text`, or its beginning and "…", in `width` points. At least one
    /// character stays: too little room shows as a plate that does not fit.
    static func cut(_ text: String, to width: CGFloat, typeSize: DynamicTypeSize) -> String {
        let font = font(typeSize)
        guard size(of: text, in: font).width > width else { return text }
        var count = text.count - 1
        while count > 0 {
            let start = text.prefix(count)
            // No space before the mark.
            let short = start.trimmingCharacters(in: .whitespaces) + "…"
            if count == 1 || size(of: short, in: font).width <= width { return short }
            count -= 1
        }
        return text
    }
}

// MARK: - The drawing

/// Where the shapes of a path stand, in cells, by their centre: this iPhone,
/// the relays in a column, the contact. A message received is the same sky
/// seen in a mirror: the contact on the left, this iPhone on the right.
private struct PathPlaces {
    static let cols = 72, rows = 29
    static let phone = 11, relay = 23, contact = 59
    static let middle = 14
    /// Between two relays.
    private static let step = 10

    let mirrored: Bool
    /// Of the relays, centred in height.
    let rows: [Int]

    init(_ sky: PathSky) {
        mirrored = sky.direction == .received
        let count = min(sky.relays.count, PathSky.maxRelays)
        let top = Self.middle - (count - 1) * Self.step / 2
        rows = (0..<count).map { top + $0 * Self.step }
    }

    func place(_ x: Int, _ y: Int) -> SkyDrawing.Place {
        SkyDrawing.Place(x: mirrored ? Self.cols - 1 - x : x, y: y)
    }
}

extension SkyDrawing {
    /// The path of a real message, from the same shapes and steps as a scene.
    /// Its paths are dark until a copy travels them: a dim path would be one
    /// that the message may take, and nothing here is supposed.
    static func path(_ sky: PathSky) -> SkyDrawing {
        let places = PathPlaces(sky)
        var story = PathStory()
        let phone = places.place(PathPlaces.phone, PathPlaces.middle)
        let contact = places.place(PathPlaces.contact, PathPlaces.middle)

        var arrivals: [Int] = []
        for (relay, row) in zip(sky.relays, places.rows) {
            let at = places.place(PathPlaces.relay, row)
            let arrival = sky.direction == .sent
                ? story.travel(from: phone, PathStory.block, to: at, PathStory.plus)
                : story.travel(from: at, PathStory.plus, to: phone, PathStory.block)
            arrivals.append(arrival)
            story.put(PathStory.plus, at: at, .relay, shines: relay.keeps ? .kept : nil, from: arrival)
        }
        let last = arrivals.max()

        // Me when the last copy comes in; the contact a moment after the
        // relays have it, since no path says how it got there.
        let end = last.map { sky.direction == .sent ? $0 + PathStory.pause : $0 } ?? PathStory.start
        let mine = sky.arrived && sky.direction == .received
        let theirs = sky.arrived && sky.direction == .sent
        story.put(PathStory.block, at: phone, .phone, shines: mine ? .received : nil, from: end)
        story.put(PathStory.block, at: contact, .phone, shines: theirs ? .received : nil, from: end)

        var covered = Set(story.cells.keys)
        covered.formUnion(room(for: places))
        return SkyDrawing(cols: PathPlaces.cols, rows: PathPlaces.rows, cells: Array(story.cells.values),
                          blocks: story.copies, covered: covered, seed: 139, density: 0.017)
    }

    /// The cells under the plates at the default text size and around the
    /// shapes: no star there.
    private static func room(for places: PathPlaces) -> Set<Place> {
        var cells = Set<Place>()
        func clear(_ columns: ClosedRange<Int>, _ rows: ClosedRange<Int>) {
            for y in rows {
                for x in columns { cells.insert(places.place(x, y)) }
            }
        }
        let middle = PathPlaces.middle
        // Nor beside a shape, where it would change its form.
        clear(PathPlaces.contact - 3...PathPlaces.contact + 3, middle - 3...middle + 3)
        clear(PathPlaces.phone - 3...PathPlaces.phone + 3, middle - 3...middle + 3)
        for row in places.rows { clear(PathPlaces.relay - 3...PathPlaces.relay + 3, row - 3...row + 3) }
        clear(0...PathPlaces.phone, middle - 2...middle + 2)
        for row in places.rows { clear(PathPlaces.relay...PathPlaces.relay + 22, row - 2...row + 2) }
        clear(PathPlaces.contact - 12...PathPlaces.cols - 1, middle + 4...middle + 8)
        return cells
    }
}

/// The cells and the copies of a path as they are put together. Times are in
/// milliseconds.
private struct PathStory {
    typealias Place = SkyDrawing.Place

    static let plus: [(Int, Int)] = [(0, 0), (0, -1), (-1, 0), (1, 0), (0, 1)]
    static let block: [(Int, Int)] = [(-1, -1), (0, -1), (1, -1), (-1, 0), (0, 0), (1, 0), (-1, 1), (0, 1), (1, 1)]
    /// One more dot on each side of what has the message.
    private static let shine: [(Int, Int)] = [(0, -2), (-2, 0), (2, 0), (0, 2)]
    /// The four dots of a copy, by its top left one.
    private static let copy: [(Int, Int)] = [(0, 0), (1, 0), (0, 1), (1, 1)]

    /// The sheet is still coming up before that.
    static let start = 600
    static let pause = 400
    private static let step = Int(SkyDrawing.milliseconds(DotSky.dotStep))

    private(set) var cells: [Place: SkyDrawing.Cell] = [:]
    private(set) var copies: [SkyDrawing.Block] = []

    /// A copy goes from one shape to the other and lights its path; all leave
    /// together. The time at which it goes in.
    mutating func travel(from start: Place, _ first: [(Int, Int)], to end: Place, _ last: [(Int, Int)]) -> Int {
        let (leaving, reached) = (Self.cells(first, at: start), Self.cells(last, at: end))
        let line = Self.line(from: start, to: end).filter { !leaving.contains($0) && !reached.contains($0) }
        var time = Self.start
        var arrival: Int?
        var steps: [SkyDrawing.Block.Step] = []
        for at in line {
            // Where two paths part, the first copy lights the dot.
            let lit = min(time, cells[at]?.u ?? time)
            cells[at] = .init(x: at.x, y: at.y, kind: .route, before: .off, t: nil, u: lit)
            let copy = Self.cells(Self.copy, at: at)
            if arrival == nil, !copy.isDisjoint(with: reached) { arrival = time }
            // Never over a shape: it comes out of one and goes into the other.
            let hidden = arrival != nil || !copy.isDisjoint(with: leaving)
            steps.append(.init(x: at.x, y: at.y, t: time, hidden: hidden))
            time += Self.step
        }
        let inside = arrival ?? time
        copies.append(.init(steps: steps, arrivals: [inside]))
        return inside
    }

    /// A shape, and from `time` its look when it has the message, if it does.
    mutating func put(_ shape: [(Int, Int)], at centre: Place, _ kind: SkyKind, shines lit: SkyKind?, from time: Int) {
        for place in Self.cells(shape, at: centre) {
            cells[place] = .init(x: place.x, y: place.y, kind: lit ?? kind, before: lit == nil ? nil : kind,
                                 t: nil, u: lit == nil ? nil : time)
        }
        guard let lit else { return }
        for place in Self.cells(Self.shine, at: centre) {
            cells[place] = .init(x: place.x, y: place.y, kind: lit, before: .off, t: nil, u: time)
        }
    }

    private static func cells(_ shape: [(Int, Int)], at centre: Place) -> Set<Place> {
        Set(shape.map { Place(x: centre.x + $0.0, y: centre.y + $0.1) })
    }

    /// The cells between two others, both included (Bresenham), as the paths
    /// of the scene files are drawn.
    private static func line(from start: Place, to end: Place) -> [Place] {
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
}
