import Foundation
import os

/// A scene of `design/sky/art/scenes`, bundled as it is: its words, its key,
/// and the `compact` layout, the one that fits a phone. Decoding a scene reads
/// a whole file: keep the result, or ask `kept`, do not load it in a `body`.
struct SkyScene: Decodable, Sendable {
    /// A label on the sky, in cells of the layout. `w` and `h` are the room
    /// the scene keeps clear for it at the default text size.
    struct Plate: Decodable, Equatable, Sendable {
        let x, y, w, h: Int
        let text: SkyWords
    }

    /// Blanche in the scene, by her top left cell, and the drawings she
    /// changes to for a moment, in milliseconds of the cycle.
    struct Mascot: Decodable, Equatable, Sendable {
        struct Frame: Decodable, Equatable, Sendable {
            let name: String
            let from, to: Int
        }
        let pose: String
        let x, y: Int
        let frames: [Frame]

        /// The drawing to show. Its frames are those of the scene's own pose,
        /// and only a scene that repeats plays them.
        func drawing(at time: TimeInterval, play: SkyPlay, pose other: String?) -> String {
            if let other, other != pose { return other }
            guard play == .repeats else { return pose }
            let now = SkyDrawing.milliseconds(time)
            return frames.first { Double($0.from) <= now && now < Double($0.to) }?.name ?? pose
        }
    }

    /// A line of the key: a shape and its word. `name` is a pictogram's.
    struct KeyEntry: Decodable, Equatable, Sendable {
        let kind: SkyKind
        let name: String?
        let words: SkyWords

        private enum CodingKeys: CodingKey { case kind, name }

        init(from decoder: any Decoder) throws {
            let values = try decoder.container(keyedBy: CodingKeys.self)
            kind = try values.decode(SkyKind.self, forKey: .kind)
            name = try values.decodeIfPresent(String.self, forKey: .name)
            words = try SkyWords(from: decoder)
        }
    }

    let id: String
    let key: [KeyEntry]
    let plates: [Plate]
    let mascot: Mascot?
    let drawing: SkyDrawing
    /// When something changes in a cycle that repeats: the story, then the
    /// stars that twinkle and Blanche's blinks, on the whole cycle.
    let cycleInstants: [TimeInterval]
    private let title, desc: SkyWords

    private enum CodingKeys: CodingKey { case id, title, desc, key, layouts }
    private enum LayoutKeys: CodingKey { case compact }
    private enum PartKeys: CodingKey { case plates, mascot }

    init(from decoder: any Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        id = try values.decode(String.self, forKey: .id)
        title = try values.decode(SkyWords.self, forKey: .title)
        desc = try values.decode(SkyWords.self, forKey: .desc)
        key = try values.decode([KeyEntry].self, forKey: .key)
        let layouts = try values.nestedContainer(keyedBy: LayoutKeys.self, forKey: .layouts)
        drawing = try layouts.decode(SkyDrawing.self, forKey: .compact)
        let parts = try layouts.nestedContainer(keyedBy: PartKeys.self, forKey: .compact)
        plates = try parts.decode([Plate].self, forKey: .plates)
        mascot = try parts.decodeIfPresent(Mascot.self, forKey: .mascot)
        var instants = Set(drawing.instants)
        for star in drawing.twinkles { instants.formUnion([SkyDrawing.seconds(star.on), SkyDrawing.seconds(star.off)]) }
        for frame in mascot?.frames ?? [] {
            instants.formUnion([SkyDrawing.seconds(frame.from), SkyDrawing.seconds(frame.to)])
        }
        cycleInstants = instants.sorted()
    }

    /// Nil when the file is missing or does not read: the screen then shows
    /// its text and its buttons, without a sky.
    static func load(_ id: String, bundle: Bundle = .main) -> SkyScene? {
        do {
            guard let url = bundle.url(forResource: id, withExtension: "json") else { throw CocoaError(.fileNoSuchFile) }
            return try JSONDecoder().decode(SkyScene.self, from: Data(contentsOf: url))
        } catch {
            #if DEBUG
            Logger(subsystem: "barking", category: "sky").error("scene \(id, privacy: .public): \(error, privacy: .public)")
            #endif
            return nil
        }
    }

    /// Each file, read once: for a view drawn again and again.
    @MainActor private static var read: [String: SkyScene?] = [:]

    @MainActor static func kept(_ id: String) -> SkyScene? {
        if let known = read[id] { return known }
        let scene = load(id)
        read[id] = .some(scene)
        return scene
    }

    func title(_ locale: Locale) -> String { title.text(locale) }
    func description(_ locale: Locale) -> String { desc.text(locale) }
}

/// A text of a scene in its languages. `fr-tu` is the French of the app.
struct SkyWords: Decodable, Equatable, Sendable {
    private let en, fr: String
    private let frTu: String?

    private enum CodingKeys: String, CodingKey { case en, fr, frTu = "fr-tu" }

    func text(_ locale: Locale) -> String {
        locale.language.languageCode == .french ? frTu ?? fr : en
    }
}
