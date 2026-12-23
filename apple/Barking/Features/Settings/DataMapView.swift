import BarkingKit
import SwiftUI

/// The map "Who sees what": seven points, their links, and the card of the
/// one selected. The drawing only shows what the buttons over it say, so
/// VoiceOver does not see it. Where its words do not fit, and at the
/// accessibility text sizes, the seven cards follow one another instead.
struct DataMapView: View {
    /// Nil until the settings are read: its room is kept.
    let map: DataMap?
    @Binding var selected: DataPoint
    /// The card to open on where the seven follow one another, nil once the
    /// page has opened, whichever is shown.
    var toReveal: Binding<DataPoint?> = .constant(nil)
    var reveal: (DataPoint) -> Void = { _ in }
    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        // Every setting on is a map as high as any.
        let shown = map ?? .make(wake: .on, subscribed: true, media: true, provider: nil, backup: .notHeld)
        Group {
            if typeSize.isAccessibilitySize {
                cards(shown)
            } else {
                ViewThatFits(in: .horizontal) {
                    ForEach([false, true], id: \.self) { stacked in
                        if let layout = DataMapLayout(shown, stacked: stacked, locale: locale, typeSize: typeSize) {
                            VStack(alignment: .leading, spacing: Space.s3) {
                                DataMapPicture(map: shown, layout: layout, selected: $selected)
                                DataMapCard(map: shown, point: selected)
                            }
                            .frame(idealWidth: layout.width, maxWidth: .infinity, alignment: .leading)
                            // Opened on its point: the cards that may replace
                            // the map later must not scroll the page.
                            .task(id: map != nil) { if map != nil { toReveal.wrappedValue = nil } }
                        }
                    }
                    cards(shown).frame(idealWidth: 0, maxWidth: .infinity)
                }
            }
        }
        .opacity(map == nil ? 0 : 1)
        .accessibilityHidden(map == nil)
        .allowsHitTesting(map != nil)
        .overlay(alignment: .top) { if map == nil { DataMapReading() } }
        .onChange(of: selected) { announce(shown) }
    }

    private func cards(_ shown: DataMap) -> some View {
        DataMapCards(map: shown, ready: map != nil, toReveal: toReveal, reveal: reveal)
    }

    /// The card changes below the finger: VoiceOver says which it is now, and
    /// how it begins.
    private func announce(_ map: DataMap) {
        AccessibilityNotification.Announcement(Self.announcement(map, selected, locale: locale)).post()
    }

    static func announcement(_ map: DataMap, _ point: DataPoint, locale: Locale) -> String {
        let first = map.rows(point, locale: locale).first
        return ([map.title(point, locale: locale), first?.heading] + (first?.lines ?? [])).compactMap(\.self)
            .joined(separator: ". ").replacingOccurrences(of: "..", with: ".")
    }
}

/// Said in the place of the map while the settings are read. Most reads end
/// before it shows.
private struct DataMapReading: View {
    @State private var late = false

    var body: some View {
        VStack(spacing: Space.s2) {
            if late {
                ProgressView().accessibilityHidden(true)
                Text("Reading your settings…").font(.bBodySmall).foregroundStyle(Color.fgMuted)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.top, Space.section)
        .task {
            try? await Task.sleep(for: .milliseconds(200))
            late = !Task.isCancelled
        }
    }
}

/// The seven cards, one after the other. A link opens the page on its own:
/// it is brought into view and VoiceOver goes to it, once.
private struct DataMapCards: View {
    let map: DataMap
    let ready: Bool
    @Binding var toReveal: DataPoint?
    let reveal: (DataPoint) -> Void
    @AccessibilityFocusState private var focused: DataPoint?

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s3) {
            ForEach(DataPoint.allCases, id: \.self) { point in
                DataMapCard(map: map, point: point, focused: $focused).id(point)
            }
        }
        .task(id: ready) {
            guard ready, let point = toReveal else { return }
            reveal(point)
            toReveal = nil
            // VoiceOver goes to the top of a page that opens: after it.
            try? await Task.sleep(for: .milliseconds(600))
            if !Task.isCancelled { focused = point }
        }
    }
}

/// "Who sees what ›": opens Transparency on the point the screen is about.
struct WhoSeesWhatLink: View {
    let core: CoreService
    let point: DataPoint
    let identifier: String

    var body: some View {
        NavigationLink { TransparencyView(core: core, opening: point) } label: {
            Text("Who sees what ›").font(BarkingFont.mono(.footnote, size: 13, weight: .medium))
                .foregroundStyle(Color.accent)
                .frame(minHeight: 44, alignment: .leading)
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text("Who sees what"))
        .accessibilityIdentifier(identifier)
    }
}

// MARK: - The map

private struct DataMapPicture: View {
    let map: DataMap
    let layout: DataMapLayout
    @Binding var selected: DataPoint
    /// The point whose links are lit: they follow it one step later.
    @State private var linked: DataPoint?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.locale) private var locale

    /// The one step of a selection.
    static let step = Duration.milliseconds(200)

    private var atOnce: Bool {
        reduceMotion || Motion.testsOff || ProcessInfo.processInfo.isLowPowerModeEnabled
    }

    var body: some View {
        SkyCanvas(drawing: .dataMap(map, selected: selected, rows: layout.rows),
                  time: atOnce || linked == nil || linked == selected ? .infinity : 0)
            .accessibilityHidden(true)
            .overlay {
                GeometryReader { geometry in
                    let cols = Int(geometry.size.width / DotSky.pitch)
                    let left = CGFloat(SkyDrawing.left(cols: cols, of: DataMapLayout.cols)) * DotSky.pitch
                    ForEach(DataPoint.allCases, id: \.self) { point in
                        if let place = layout.places[point] { button(point, place, left: left) }
                    }
                }
            }
            .accessibilityIgnoresInvertColors()
            .task(id: selected) {
                // The point shown first has its links from the start.
                if linked != nil, !atOnce { try? await Task.sleep(for: Self.step) }
                if !Task.isCancelled { linked = selected }
            }
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("transparency.map")
    }

    private func button(_ point: DataPoint, _ place: DataMapLayout.Place, left: CGFloat) -> some View {
        let isSelected = point == selected
        return Button { selected = point } label: {
            Text(verbatim: place.text)
                .font(.bMeta)
                .foregroundStyle(isSelected ? Color.onMedia : map.state(point) == .on ? Color.fg : Color.fgMuted)
                .multilineTextAlignment(.center)
                .fixedSize()
                .frame(width: place.plate.width, height: place.plate.height)
                .background(isSelected ? Color.accentFill : Color.surface, in: .rect(cornerRadius: 4))
                .offset(x: place.plate.minX - place.target.minX, y: place.plate.minY - place.target.minY)
                .frame(width: place.target.width, height: place.target.height, alignment: .topLeading)
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text(verbatim: map.title(point, locale: locale)))
        .accessibilityValue(Text(verbatim: map.spokenState(point, locale: locale)))
        .accessibilityAddTraits(isSelected ? .isSelected : [])
        .accessibilityIdentifier("transparency.map.\(point.rawValue)")
        .offset(x: left + place.target.minX, y: place.target.minY)
    }
}

/// Where the seven points stand, in points of the drawing: measured from
/// their words, nil when these do not fit.
struct DataMapLayout {
    struct Place {
        let text: String
        /// The word's plate, and the button around it and its shape.
        let plate, target: CGRect
    }

    static let cols = 72
    private static let height = 58
    private static let target: CGFloat = 44

    let places: [DataPoint: Place]
    let rows: Int
    /// What the narrowest map takes.
    let width: CGFloat

    /// `stacked`: the state under the word, not beside it.
    init?(_ map: DataMap, stacked: Bool, locale: Locale, typeSize: DynamicTypeSize) {
        let pitch = DotSky.pitch
        var places: [DataPoint: Place] = [:]
        var bottom = CGFloat(Self.height) * pitch
        for point in DataPoint.allCases {
            let state = map.stateWord(point, locale: locale)
            let lines = stacked ? [point.word(locale), state].compactMap(\.self)
                : [[point.word(locale), state].compactMap(\.self).joined(separator: " · ")]
            let sizes = lines.map { SkyPlate.size(of: $0, typeSize: typeSize) }
            let shape = DataMapShape.frame(point)
            let size = CGSize(width: (sizes.map(\.width).max() ?? 0) + 8, height: sizes.map(\.height).reduce(4, +))
            let plate = CGRect(x: shape.midX - size.width / 2, y: shape.maxY + 5, width: size.width, height: size.height)
            var target = shape.union(plate)
            target = target.insetBy(dx: min(0, (target.width - Self.target) / 2), dy: min(0, (target.height - Self.target) / 2))
            places[point] = Place(text: lines.joined(separator: "\n"), plate: plate, target: target)
            bottom = max(bottom, plate.maxY)
        }
        let rows = Int((bottom / pitch).rounded(.up))
        let all = DataPoint.allCases.compactMap { places[$0] }
        for (i, place) in all.enumerated() where all.dropFirst(i + 1).contains(where: { $0.target.intersects(place.target) }) {
            return nil
        }
        let drawing = SkyDrawing.dataMap(map, selected: .you, rows: rows)
        let shapes = drawing.cells.filter { DataMapShape.owns($0) }
        let clear = SkyDrawing(cols: Self.cols, rows: rows, cells: shapes, pictos: drawing.pictos, covered: [], seed: 0, density: 0)
        guard let width = SkyPlate.width(for: all.map(\.plate), over: clear) else { return nil }
        self.places = places
        self.rows = rows
        self.width = width
    }
}

// MARK: - The drawing

/// The shape of each point, in cells of the map.
enum DataMapShape {
    /// The pictograms, as the icons draw them on their 12 × 12 grid.
    static let pictograms: [DataPoint: [String]] = [
        .media: ["...######...",
                 ".##......##.",
                 ".#........#.",
                 "#..##..##..#",
                 "#..##..##..#",
                 "#..........#",
                 "#..........#",
                 "#.#......#.#",
                 "#.##....##.#",
                 ".#.######.#.",
                 ".##......##.",
                 "...######..."],
        .admission: ["............",
                     ".##########.",
                     ".##########.",
                     ".##########.",
                     ".##########.",
                     ".##########.",
                     "..########..",
                     "..########..",
                     "...######...",
                     "....####....",
                     ".....##.....",
                     "............"],
        .apple: [".....##.....",
                 "...######...",
                 "..########..",
                 "..########..",
                 "..########..",
                 "..########..",
                 "..########..",
                 ".##########.",
                 "############",
                 "............",
                 ".....##.....",
                 "............"],
        .wakeRelay: ["............",
                     ".....####...",
                     "....####....",
                     "....###.....",
                     "...###......",
                     "..########..",
                     ".....####...",
                     "....###.....",
                     "....##......",
                     "...##.......",
                     "...#........",
                     "............"],
    ]

    private static let block = (-1...1).flatMap { y in (-1...1).map { (x: $0, y: y) } }
    private static let plus = [(x: 0, y: -1), (x: -1, y: 0), (x: 0, y: 0), (x: 1, y: 0), (x: 0, y: 1)]

    /// The top left cell of the box of 12 × 12, or the centre of the others.
    private static func origin(_ point: DataPoint) -> (x: Int, y: Int) {
        switch point {
        case .media: (4, 2)
        case .admission: (34, 2)
        case .you: (10, 27)
        case .relays: (40, 27)
        case .contact: (63, 27)
        case .apple: (4, 41)
        case .wakeRelay: (34, 41)
        }
    }

    static func cells(_ point: DataPoint) -> [SkyDrawing.Place] {
        let at = origin(point)
        if let rows = pictograms[point] {
            return rows.enumerated().flatMap { y, row in
                row.enumerated().filter { $0.element == "#" }.map { .init(x: at.x + $0.offset, y: at.y + y) }
            }
        }
        // Three relays, the fewest a message is left at.
        let centres = point == .relays ? [(x: 0, y: -2), (x: -3, y: 2), (x: 3, y: 2)] : [(x: 0, y: 0)]
        return centres.flatMap { centre in
            (point == .relays ? plus : block).map { .init(x: at.x + centre.x + $0.x, y: at.y + centre.y + $0.y) }
        }
    }

    /// The box of a shape, in points of the drawing.
    static func frame(_ point: DataPoint) -> CGRect {
        let at = origin(point)
        let box = switch point {
        case .relays: CGRect(x: at.x - 4, y: at.y - 3, width: 9, height: 7)
        case .you, .contact: CGRect(x: at.x - 1, y: at.y - 1, width: 3, height: 5)
        default: CGRect(x: at.x, y: at.y, width: 12, height: 12)
        }
        return CGRect(x: box.minX * DotSky.pitch, y: box.minY * DotSky.pitch,
                      width: box.width * DotSky.pitch, height: box.height * DotSky.pitch)
    }

    /// Whether a cell is one of a shape: a plate may cover a link's end.
    static func owns(_ cell: SkyDrawing.Cell) -> Bool {
        DataPoint.allCases.contains { cells($0).contains(.init(x: cell.x, y: cell.y)) }
    }

    /// What goes from one point to another, and where it is drawn.
    static let links: [(from: DataPoint, to: DataPoint, cells: [SkyDrawing.Place])] = [
        (.you, .relays, (13...34).map { .init(x: $0, y: 27) }),
        (.relays, .contact, (46...60).map { .init(x: $0, y: 27) }),
        (.you, .media, (20...24).map { .init(x: 10, y: $0) }),
        // The request for tokens goes through a relay.
        (.relays, .admission, (20...22).map { .init(x: 40, y: $0) }),
        (.relays, .wakeRelay, (37...40).map { .init(x: 40, y: $0) }),
        (.wakeRelay, .apple, (18...33).map { .init(x: $0, y: 47) }),
        (.apple, .you, (37...40).map { .init(x: 10, y: $0) }),
    ]
}

extension SkyDrawing {
    /// The map with a point selected: it is lit at once and its links one
    /// step later. A point that is off, or whose setting could not be read,
    /// is dim and has no link.
    static func dataMap(_ map: DataMap, selected: DataPoint, rows: Int = 58) -> SkyDrawing {
        var cells: [Cell] = []
        var pictos: [Picto] = []
        for link in DataMapShape.links where map.state(link.from) == .on && map.state(link.to) == .on {
            let lit = link.from == selected || link.to == selected
            cells += link.cells.map { Cell(x: $0.x, y: $0.y, kind: lit ? .route : .ahead, before: nil, t: lit ? 1 : nil, u: nil) }
        }
        for point in DataPoint.allCases {
            let places = DataMapShape.cells(point)
            if map.state(point) != .on {
                pictos.append(Picto(cells: places, dim: true, changes: []))
            } else {
                // One colour for all, so that the selected one stands out.
                let kind: SkyKind = point == selected ? .received : .phone
                cells += places.map { Cell(x: $0.x, y: $0.y, kind: kind, before: nil, t: nil, u: nil) }
            }
        }
        return SkyDrawing(cols: DataMapLayout.cols, rows: rows, cells: cells, pictos: pictos, covered: [], seed: 0, density: 0)
    }
}

// MARK: - A card

/// What a point sees, does not see, can work out and keeps.
private struct DataMapCard: View {
    let map: DataMap
    let point: DataPoint
    /// Whether VoiceOver is on its title, where the seven follow one another.
    var focused: AccessibilityFocusState<DataPoint?>.Binding?
    @Environment(\.locale) private var locale

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s3) {
            HStack(alignment: .firstTextBaseline, spacing: Space.s2) {
                PixelIcon(point.icon).foregroundStyle(Color.accent).accessibilityHidden(true)
                Text(verbatim: map.title(point, locale: locale))
                    .font(BarkingFont.mono(.subheadline, size: 15, weight: .medium)).foregroundStyle(Color.fg)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityAddTraits(.isHeader)
                    .modifier(DataMapFocus(binding: focused, point: point))
            }
            let rows = map.rows(point, locale: locale)
            ForEach(rows.indices, id: \.self) { row(rows[$0]) }
            if let limit = map.card(point, locale: locale).limit {
                Text(verbatim: limit).font(.bBodySmall).foregroundStyle(Color.fgMuted)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(Space.s4)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.surfaceCard, in: .rect(cornerRadius: Radius.card))
        .overlay(RoundedRectangle(cornerRadius: Radius.card).stroke(Color.border, lineWidth: 1))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("transparency.card.\(point.rawValue)")
    }

    private struct DataMapFocus: ViewModifier {
        let binding: AccessibilityFocusState<DataPoint?>.Binding?
        let point: DataPoint

        func body(content: Content) -> some View {
            if let binding { content.accessibilityFocused(binding, equals: point) } else { content }
        }
    }

    private func row(_ row: DataMap.Row) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: Space.s2) {
            mark(row.mark).foregroundStyle(Color.accent).frame(width: 16).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: row.heading).font(BarkingFont.mono(.footnote, size: 13, weight: .medium)).foregroundStyle(Color.fg)
                VStack(alignment: .leading, spacing: Space.s1) {
                    ForEach(row.lines, id: \.self) { line in
                        Text(verbatim: line).font(.bBodySmall).foregroundStyle(Color.fgMuted)
                    }
                }
            }
            .fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
    }

    @ViewBuilder private func mark(_ mark: DataMap.Row.Mark) -> some View {
        switch mark {
        case .off: PixelIcon("radio", size: .small)
        case .unavailable: PixelIcon("info", size: .small)
        case .sees: PixelIcon("check", size: .small)
        case .not: PixelIcon("cross", size: .small)
        case .canWorkOut: Text(verbatim: "?").font(BarkingFont.mono(.footnote, size: 13, weight: .medium))
        case .keeps: PixelIcon("hourglass", size: .small)
        }
    }
}
