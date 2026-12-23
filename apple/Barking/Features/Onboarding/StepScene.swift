import SwiftUI

/// The scene of an onboarding step: its story once, without a key. It holds
/// the room under it, and both go when it is not drawn (its labels do not
/// fit, or an accessibility text size): place it in a stack without spacing,
/// right above what follows it.
struct StepScene: View {
    private let id: String

    init(_ id: String) { self.id = id }

    /// Each scene is a whole file, and a step is drawn at every keystroke:
    /// read once.
    @MainActor private static var read: [String: SkyScene?] = [:]

    @MainActor private static func scene(_ id: String) -> SkyScene? {
        if let known = read[id] { return known }
        let scene = SkyScene.load(id)
        read[id] = .some(scene)
        return scene
    }

    var body: some View {
        if let scene = Self.scene(id) {
            SkyView(scene, play: .once, showsKey: false, gap: Space.s4)
        }
    }
}
