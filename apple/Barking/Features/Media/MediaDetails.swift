import SwiftUI

/// What the provider says about a GIF: its title, its author and its tags.
/// Read in memory only (the picker's result, or the bubble's loaded GIF),
/// never stored and never sent. Klipy gives a title; it names no author and
/// usually no tags, so those rows only show when it does.
struct MediaDetails: Equatable {
    let title: String
    let author: String?
    let tags: [String]

    init(title: String, author: String? = nil, tags: [String] = []) {
        self.title = title.trimmingCharacters(in: .whitespacesAndNewlines)
        let author = author?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        self.author = author.isEmpty ? nil : author
        self.tags = tags.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
    }

    /// Nothing to show: no title, no author, no tags.
    var isEmpty: Bool { title.isEmpty && author == nil && tags.isEmpty }
}

/// The GIF's facts: one row per field the provider gave, label above value
/// (Fira Code label, the system font for what is read), so a long title
/// wraps instead of being cut. Rows the provider left empty are not drawn.
struct MediaDetailsCard: View {
    let details: MediaDetails

    var body: some View {
        FormCard {
            if !details.title.isEmpty {
                row("Title", identifier: "gifDetails.title") {
                    Text(verbatim: details.title).font(.bBody).foregroundStyle(Color.fg)
                }
            }
            if let author = details.author {
                row("Author", identifier: "gifDetails.author") {
                    Text(verbatim: author).font(.bBody).foregroundStyle(Color.fg)
                }
            }
            if !details.tags.isEmpty {
                row("Tags", identifier: "gifDetails.tags") {
                    FlowLayout(spacing: 6) {
                        ForEach(details.tags, id: \.self) { tag in
                            Text(verbatim: tag).font(.bTag).foregroundStyle(Color.fgSoft)
                                .padding(.horizontal, Space.s2).padding(.vertical, Space.s1)
                                .background(Color.surfaceAlt, in: .rect(cornerRadius: Radius.tag))
                        }
                    }
                    // Read as one list, not as many small elements.
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(Text(verbatim: details.tags.joined(separator: ", ")))
                }
            }
        }
    }

    private func row(_ label: LocalizedStringKey, identifier: String,
                     @ViewBuilder value: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: Space.s1) {
            Text(label).font(.bMeta).foregroundStyle(Color.fgMuted)
            value().fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, minHeight: FormRowMetrics.minHeight(hasSubtitle: true), alignment: .leading)
        .padding(.horizontal, FormRowMetrics.inset)
        .padding(.vertical, Space.s3)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier(identifier)
    }
}
