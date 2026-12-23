import SwiftUI

/// The scene of an onboarding step: its story once, without a key. It holds
/// the room under it, and both go when it is not drawn (its labels do not
/// fit, or an accessibility text size): place it in a stack without spacing,
/// right above what follows it.
struct StepScene: View {
    private let id: String

    init(_ id: String) { self.id = id }

    var body: some View {
        if let scene = SkyScene.kept(id) {
            SkyView(scene, play: .once, showsKey: false, gap: Space.s4)
        }
    }
}
