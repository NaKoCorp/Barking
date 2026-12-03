import BarkingKit
import SafariServices
import SwiftUI

/// What a provider receives, before anything reaches it (spec §9.5, spec
/// GIF §9.2), for every kind it serves:
/// the warning's text and its privacy link, without buttons. Shared by the
/// warning sheet and by a sheet tab whose provider is off (spec §9.3),
/// each with its own "Not now" and "Use".
struct ProviderWarningContent: View {
    /// The provider: its name and privacy link.
    let provider: MediaProviderInfo
    /// My other devices: the consent applies to them too. No line at 0.
    let linkedDevices: Int
    /// The warning changed since the version accepted: "Updated" under the title.
    let updated: Bool
    @State private var showsPolicy = false

    var body: some View {
        let name = provider.name
        ScrollView {
            VStack(alignment: .leading, spacing: Space.s3) {
                VStack(alignment: .leading, spacing: Space.s2) {
                    ScreenTitle("Use \(name)?", size: 22)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityIdentifier("providerWarning")
                    if updated {
                        Tag("Updated", style: .accent).accessibilityIdentifier("providerWarning.updated")
                    }
                }
                paragraph("To search and show GIFs, stickers, clips and memes, this phone connects directly to \(name), a US company. \(name) will receive:")
                VStack(alignment: .leading, spacing: Space.s1) {
                    bullet("your IP address, which reveals your approximate location")
                    bullet("your searches")
                    bullet("which items you send and show, and when")
                }
                paragraph("By matching requests, \(name) can work out who you exchange GIFs, stickers, clips and memes with. Your messages and contacts stay encrypted and are never sent to \(name). Barking doesn't control what \(name) does with this data.")
                VStack(alignment: .leading, spacing: Space.s1) {
                    if linkedDevices > 0 {
                        paragraph("Applies to your \(linkedDevices) linked devices.")
                    }
                    paragraph("You can turn it off anytime in Settings › GIFs & stickers.")
                }
                if let url = URL(string: provider.privacyUrl), url.scheme == "https" {
                    Button { showsPolicy = true } label: {
                        Text("\(name) privacy policy ›").font(.bBody.weight(.semibold)).foregroundStyle(Color.accent)
                            .frame(minHeight: 44, alignment: .leading)
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("providerWarning.privacy")
                    .sheet(isPresented: $showsPolicy) { SafariView(url: url).ignoresSafeArea() }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, Space.gutter)
            .padding(.top, Space.s4)
            .padding(.bottom, Space.s3)
        }
    }

    private func paragraph(_ text: LocalizedStringKey) -> some View {
        Text(text).font(.bBody).foregroundStyle(Color.fg)
            .fixedSize(horizontal: false, vertical: true)
    }

    private func bullet(_ text: LocalizedStringKey) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: Space.s2) {
            Text(verbatim: "•").font(.bBody).foregroundStyle(Color.fgMuted).accessibilityHidden(true)
            paragraph(text)
        }
    }
}

/// The provider's page in the in-app browser (`SFSafariViewController`).
private struct SafariView: UIViewControllerRepresentable {
    let url: URL

    func makeUIViewController(context: Context) -> SFSafariViewController { SFSafariViewController(url: url) }
    func updateUIViewController(_ controller: SFSafariViewController, context: Context) {}
}
