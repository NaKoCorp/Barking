import SwiftUI
import UIKit

/// The scenes whose story was told since the app opened: in memory only, so a
/// new process tells them again. Coming back from the background does not:
/// the app was not opened again, only shown.
@MainActor
final class DataSceneMemory {
    static let shared = DataSceneMemory()
    private var told: Set<String> = []

    func hasTold(_ id: String) -> Bool { told.contains(id) }

    fileprivate func binding(_ id: String) -> Binding<Bool> {
        Binding { self.told.contains(id) } set: { now in if now { self.told.insert(id) } }
    }
}

/// The small scene of a screen that explains what happens to a person's data:
/// its labels and no key, its story the first time since the app opened, then
/// its still. `gap` is the room under it, which goes with it: place it in a
/// stack without spacing, right above what follows.
///
/// `shown` is the screen's condition. Nil, not known yet: its room is kept
/// and nothing is drawn, so that the screen does not move when it is. Once
/// false, the scene is gone for this visit, even if the condition changes
/// again: coming in, it would push down what the person is reading.
///
/// `fits`: the screen has room for it beside what matters more. Nil, not
/// measured yet, is as a condition not known yet; false, it is not drawn.
struct DataScene: View {
    private let id: String
    private let shown: Bool?
    private let fits: Bool?
    private let gap: CGFloat
    private let memory: DataSceneMemory
    @State private var gone = false
    @State private var place = ScrollPlace()

    init(_ id: String, shown: Bool?, fits: Bool? = true, gap: CGFloat = Space.s4, memory: DataSceneMemory = .shared) {
        self.id = id
        self.shown = shown
        self.fits = fits
        self.gap = gap
        self.memory = memory
    }

    /// The room a scene takes with its `gap`, where its labels fit.
    static func room(_ id: String, gap: CGFloat) -> CGFloat {
        SkyScene.kept(id).map { CGFloat($0.drawing.rows) * DotSky.pitch + gap } ?? 0
    }

    private var isOut: Bool { gone || shown == false || fits == false }
    private var waits: Bool { shown == nil || fits == nil }

    var body: some View {
        VStack(spacing: 0) {
            if !isOut, let scene = SkyScene.kept(id) {
                SkyView(scene, play: .once, showsKey: false, waits: waits, gap: gap, told: memory.binding(id))
                    .opacity(waits ? 0 : 1)
                    .accessibilityHidden(waits)
            }
        }
        .frame(maxWidth: .infinity)
        .background(ScrollProbe(place: place))
        .onGeometryChange(for: ScrollPlace.Spot.self) {
            ScrollPlace.Spot(height: $0.size.height, past: $0.bounds(of: .scrollView)?.minY ?? 0)
        } action: { old, new in
            if isOut { place.keep(from: old, to: new) }
        }
        .onChange(of: shown, initial: true) { _, now in if now == false { gone = true } }
    }
}

/// Keeps what is on the screen where it is when a scene above it goes: the
/// scroll goes up by as much, as far as it can.
@MainActor
private final class ScrollPlace {
    struct Spot: Equatable {
        let height: CGFloat
        /// How far the top of what is visible is below the scene's.
        let past: CGFloat
    }

    weak var probe: UIView?

    func keep(from old: Spot, to new: Spot) {
        let lost = old.height - new.height
        guard lost > 0, old.past > 0, let scroll else { return }
        let top = -scroll.adjustedContentInset.top
        let y = scroll.contentOffset.y + (old.past - lost) - new.past
        scroll.contentOffset.y = max(top, y)
    }

    private var scroll: UIScrollView? {
        var view = probe?.superview
        while let now = view {
            if let scroll = now as? UIScrollView { return scroll }
            view = now.superview
        }
        return nil
    }
}

/// An empty view that knows the scroll view around it.
private struct ScrollProbe: UIViewRepresentable {
    let place: ScrollPlace

    func makeUIView(context: Context) -> UIView {
        let view = UIView()
        view.isUserInteractionEnabled = false
        place.probe = view
        return view
    }

    func updateUIView(_ view: UIView, context: Context) {}
}

#if DEBUG
#Preview("A data scene, once its story is told") {
    VStack(alignment: .leading, spacing: 0) {
        DataScene("wake-up", shown: true)
        Text(verbatim: "What follows").font(.bBody)
    }
    .padding(Space.gutter).background(Color.surface, ignoresSafeAreaEdges: [])
}
#endif
