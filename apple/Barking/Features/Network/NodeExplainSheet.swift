import SwiftUI

/// The small sheet an ⓘ of the node's detail opens (spec §7.3): a title
/// and one or two sentences in plain words, at medium height. It scrolls,
/// so the longest text is never cut at the largest sizes. Reliability shows
/// a relay going offline above its title, with the key of what is drawn: its
/// sheet is taller, so that the title is in sight.
struct NodeExplainSheet: View {
    let topic: ExplainTopic
    var mismatch = false
    var unknownPushLink = false
    var withdrawn: NodeLabels.Withdrawn = .none
    @Environment(\.dismiss) private var dismiss
    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var typeSize

    /// No scene is drawn at the accessibility text sizes.
    private var showsScene: Bool { Self.scene(for: topic) != nil && !typeSize.isAccessibilitySize }

    // Read once, at the first explanation of reliability: it is a whole file.
    private static let relayDown = SkyScene.load("relay-down")

    static func scene(for topic: ExplainTopic) -> SkyScene? { topic == .reliability ? relayDown : nil }

    var body: some View {
        let lang = NodeLabels.Lang.of(locale)
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: Space.s3) {
                    if let scene = Self.scene(for: topic) { SkyView(scene, play: .repeats, showsKey: true) }
                    // In the content, not the bar: a bar title is cut at large sizes.
                    Text(verbatim: NodeLabels.explainTitle(topic, lang: lang))
                        .font(BarkingFont.mono(.headline, size: 17, weight: .semibold)).foregroundStyle(Color.fg)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityAddTraits(.isHeader)
                    ForEach(NodeLabels.explainText(topic, mismatch: mismatch, unknownPushLink: unknownPushLink,
                                                   withdrawn: withdrawn, lang: lang), id: \.self) { paragraph in
                        Text(verbatim: paragraph).font(.bBody).foregroundStyle(Color.fg)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, Space.gutter)
                .padding(.vertical, Space.s4)
            }
            .background(Color.surface)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Close") { dismiss() }.accessibilityIdentifier("explain.close")
                }
            }
        }
        .presentationDetents([showsScene ? .fraction(0.75) : .medium])
        .presentationBackground(Color.surface)
        .accessibilityIdentifier("explain.\(topic.rawValue)")
    }
}
