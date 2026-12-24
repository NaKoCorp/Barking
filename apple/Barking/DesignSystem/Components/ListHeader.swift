import SwiftUI

/// The header of a tab's list (screen 3): its title, one round action and
/// the search field, on the card surface above a hairline. Shared by Chats
/// and Contacts so the two tabs read as one app.
struct ListHeader: View {
    let title: LocalizedStringKey
    let icon: String
    let actionLabel: LocalizedStringKey
    @Binding var query: String
    let action: () -> Void

    var body: some View {
        VStack(spacing: 12) {
            HStack {
                Text(title).font(BarkingFont.mono(.largeTitle, size: 30, weight: .semibold))
                    .tracking(-0.5).foregroundStyle(Color.fg)
                    // One word: smaller at the largest sizes, never cut in two.
                    .lineLimit(1).minimumScaleFactor(0.5)
                    .accessibilityAddTraits(.isHeader)
                Spacer()
                Button(action: action) {
                    PixelIcon(icon)
                        .foregroundStyle(Color.accent)
                        .frame(width: 44, height: 44)
                        .background(Color.wash, in: .circle)
                }
                .accessibilityLabel(Text(actionLabel))
            }
            HStack(spacing: 8) {
                PixelIcon("search").foregroundStyle(Color.fgSoft)
                TextField(text: $query, prompt: Text("Search").foregroundStyle(Color.fgSoft)) { Text("Search") }
                    .font(.bBody).foregroundStyle(Color.fg)
                    .submitLabel(.search)
            }
            .padding(.horizontal, 12)
            .frame(minHeight: 40)
            .fieldGround(.field, in: .rect(cornerRadius: 10))
        }
        .padding(.horizontal, 20)
        .padding(.top, 8)
        .padding(.bottom, 12)
        .background(Color.surfaceCard)
        .overlay(alignment: .bottom) { Rectangle().fill(Color.border).frame(height: 1) }
    }
}
