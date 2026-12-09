import SwiftUI
import UniformTypeIdentifiers

extension View {
    /// The "+" menu's File row (spec partie F): the system document picker,
    /// one file of any type, opened in place (progress OQ3: the size is
    /// read before anything is copied). A cancel or a failure does nothing.
    /// Under `-BarkingUITestPickFile` (DEV only) no picker shows: the UI
    /// tests' sample PDF is handed over at once.
    func fileSources(picking: Binding<Bool>, onPicked: @escaping (URL) -> Void) -> some View {
        modifier(FileSourcesModifier(picking: picking, onPicked: onPicked))
    }
}

private struct FileSourcesModifier: ViewModifier {
    @Binding var picking: Bool
    let onPicked: (URL) -> Void

    func body(content: Content) -> some View {
        content
            .fileImporter(isPresented: systemPicker, allowedContentTypes: [.data],
                          allowsMultipleSelection: false) { result in
                if case .success(let urls) = result, let url = urls.first { onPicked(url) }
            }
            #if BARKING_DEV
            .onChange(of: picking) { _, now in
                guard now, UITestFlags.pickFile else { return }
                picking = false
                // A sample that could not be written is no pick, as a
                // failed system pick.
                if let url = try? UITestFiles.samplePDF() { onPicked(url) }
            }
            #endif
    }

    /// `picking`, except under the UI tests' pick, which never shows it.
    private var systemPicker: Binding<Bool> {
        Binding(get: { picking && !UITestFlags.pickFile }, set: { picking = $0 })
    }
}
