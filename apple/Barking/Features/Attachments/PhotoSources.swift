import AVFoundation
import BarkingKit
import CoreTransferable
import PhotosUI
import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// A photo chosen in the system picker (spec partie C, plan Decisions
/// "images only in C"), as a file of ours: the system's file only lives
/// during the import, so it is copied into `SharedPaths.preparing` first.
/// The sender deletes that copy once its preparation has succeeded or
/// failed (`AttachmentSender`).
struct PickedImage: Transferable {
    let url: URL

    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(importedContentType: .image) { received in
            PickedImage(url: try copy(received.file, into: SharedPaths.preparing))
        }
    }

    /// Copies `file` into `dir` under a fresh name: never the picked file's
    /// name, only its extension when it is a plain one (ImageIO reads the
    /// content either way).
    static func copy(_ file: URL, into dir: URL) throws -> URL {
        let ext = file.pathExtension.lowercased()
        let plain = !ext.isEmpty && ext.count <= 5 && ext.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber) }
        var target = dir.appending(path: "picked-\(UUID().uuidString)")
        if plain { target.appendPathExtension(ext) }
        try FileManager.default.copyItem(at: file, to: target)
        return target
    }
}

/// What the system camera handed back.
enum CameraResult {
    case photo(UIImage, metadata: [String: Any]?)
    case movie(URL)
}

/// Whether the camera row can open the camera, ask for it, or only lead to
/// Settings; `unavailable` (no camera, as in the Simulator) hides the row
/// (plan Decisions "camera menu row hidden when no camera").
enum CameraAccess {
    case allowed, ask, denied, unavailable

    @MainActor static func current() -> CameraAccess {
        guard UIImagePickerController.isSourceTypeAvailable(.camera) else { return .unavailable }
        return of(AVCaptureDevice.authorizationStatus(for: .video))
    }

    static func of(_ status: AVAuthorizationStatus) -> CameraAccess {
        switch status {
        case .authorized: .allowed
        case .notDetermined: .ask
        case .denied, .restricted: .denied
        @unknown default: .denied
        }
    }
}

/// The system camera (`UIImagePickerController`), photos only until partie D
/// passes `.movie` too. `onResult(nil)` when cancelled.
struct CameraCapture: UIViewControllerRepresentable {
    var mediaTypes: [UTType] = [.image]
    let onResult: (CameraResult?) -> Void

    func makeUIViewController(context: Context) -> UIImagePickerController {
        let picker = UIImagePickerController()
        picker.sourceType = .camera
        picker.mediaTypes = mediaTypes.map(\.identifier)
        picker.delegate = context.coordinator
        return picker
    }

    func updateUIViewController(_ picker: UIImagePickerController, context: Context) {
        context.coordinator.onResult = onResult
    }

    func makeCoordinator() -> Coordinator { Coordinator(onResult: onResult) }

    final class Coordinator: NSObject, UIImagePickerControllerDelegate, UINavigationControllerDelegate {
        var onResult: (CameraResult?) -> Void

        init(onResult: @escaping (CameraResult?) -> Void) { self.onResult = onResult }

        func imagePickerController(_ picker: UIImagePickerController,
                                   didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]) {
            if let movie = info[.mediaURL] as? URL {
                onResult(.movie(movie))
            } else if let image = info[.originalImage] as? UIImage {
                onResult(.photo(image, metadata: info[.mediaMetadata] as? [String: Any]))
            } else {
                onResult(nil)
            }
        }

        func imagePickerControllerDidCancel(_ picker: UIImagePickerController) { onResult(nil) }
    }
}

extension View {
    /// The "+" menu's two sources: the system photo picker (up to
    /// `remaining`, in the order tapped) and the system camera in a full
    /// screen cover, with the alert that leads to Settings when the camera
    /// was refused (plan Decisions: never a dead tap).
    func photoSources(picking: Binding<Bool>, selection: Binding<[PhotosPickerItem]>, remaining: Int,
                      capturing: Binding<Bool>, cameraDenied: Binding<Bool>,
                      onCapture: @escaping (CameraResult) -> Void) -> some View {
        modifier(PhotoSourcesModifier(picking: picking, selection: selection, remaining: remaining,
                                      capturing: capturing, cameraDenied: cameraDenied, onCapture: onCapture))
    }
}

private struct PhotoSourcesModifier: ViewModifier {
    @Binding var picking: Bool
    @Binding var selection: [PhotosPickerItem]
    let remaining: Int
    @Binding var capturing: Bool
    @Binding var cameraDenied: Bool
    let onCapture: (CameraResult) -> Void
    @Environment(\.openURL) private var openURL

    func body(content: Content) -> some View {
        content
            .photosPicker(isPresented: $picking, selection: $selection, maxSelectionCount: max(remaining, 1),
                          selectionBehavior: .ordered, matching: .images, preferredItemEncoding: .current)
            .fullScreenCover(isPresented: $capturing) {
                CameraCapture { result in
                    capturing = false
                    if let result { onCapture(result) }
                }
                .ignoresSafeArea()
            }
            .alert(Text("Barking can’t use the camera. Allow it in Settings."), isPresented: $cameraDenied) {
                Button("Open Settings") {
                    if let url = URL(string: UIApplication.openSettingsURLString) { openURL(url) }
                }
                Button("Cancel", role: .cancel) {}
            }
    }
}
