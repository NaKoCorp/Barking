import SwiftUI

/// Blanche, the samoyed: 64 pt wide, or 128 pt where a larger drawing exists
/// (`locked`). She never grows with the text, is never smoothed nor inverted.
/// A decoration for VoiceOver, unless she is given a label.
struct Blanche: View {
    enum Pose: String, CaseIterable { case sitting, attentive, worried, sleeping, standing, locked }

    private let pose: Pose
    private let large: Bool
    private let label: LocalizedStringKey?

    init(_ pose: Pose, large: Bool = false, label: LocalizedStringKey? = nil) {
        self.pose = pose
        self.large = large
        self.label = label
    }

    static func asset(_ pose: Pose, large: Bool) -> String { "blanche-\(large ? "large-" : "")\(pose.rawValue)" }

    var body: some View {
        let asset = Self.asset(pose, large: large)
        (label.map { Image(asset, label: Text($0)) } ?? Image(decorative: asset))
            .interpolation(.none)
            .accessibilityIgnoresInvertColors()
    }
}
