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

    /// A copy `copy` made in `SharedPaths.preparing`: only those are removed
    /// once prepared.
    static func isCopy(_ url: URL) -> Bool {
        guard url.isFileURL, url.lastPathComponent.hasPrefix("picked-"),
              let dir = try? SharedPaths.preparing else { return false }
        return url.deletingLastPathComponent().standardizedFileURL.path == dir.standardizedFileURL.path
    }

    /// Hands over the picked items as files of ours, in the order given;
    /// `failed` counts those the system could not hand over.
    static func load(_ items: [PhotosPickerItem]) async -> (files: [URL], failed: Int) {
        var files: [URL] = []
        var failed = 0
        for item in items {
            if let image = try? await item.loadTransferable(type: PickedImage.self) {
                files.append(image.url)
            } else {
                failed += 1
            }
        }
        return (files, failed)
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
    /// The shot, handed on once the camera has gone: what it opens (the
    /// preview sheet) cannot be presented while the camera still is.
    @State private var shot: CameraResult?

    func body(content: Content) -> some View {
        content
            .photosPicker(isPresented: $picking, selection: $selection, maxSelectionCount: max(remaining, 1),
                          selectionBehavior: .ordered, matching: .images, preferredItemEncoding: .current)
            .fullScreenCover(isPresented: $capturing, onDismiss: {
                if let shot { onCapture(shot) }
                shot = nil
            }) {
                CameraCapture { result in
                    shot = result
                    capturing = false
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

/// A screen's dismissal under way, as `PresentedScreens.settled` waits for it.
@MainActor
protocol DismissalTransition: AnyObject {
    /// Calls `completion` when the dismissal ends; false when no transition
    /// runs, so that `completion` will never be called.
    func whenDone(_ completion: @escaping @Sendable () -> Void) -> Bool
}

/// UIKit's coordinator of a dismissal: its completion runs at the end.
private final class CoordinatedDismissal: DismissalTransition {
    let coordinator: any UIViewControllerTransitionCoordinator

    init(_ coordinator: any UIViewControllerTransitionCoordinator) { self.coordinator = coordinator }

    func whenDone(_ completion: @escaping @Sendable () -> Void) -> Bool {
        coordinator.animate(alongsideTransition: nil) { _ in completion() }
    }
}

/// The screens UIKit presents over the app (the system photo picker).
@MainActor
enum PresentedScreens {
    /// Returns once no presented screen is being dismissed: presenting the
    /// next one during a dismissal leaves it without its safe area. It
    /// waits 1 s at most: a dismissal that never reports its end does not
    /// hold the photos back. Timing: it looks once, when called; a
    /// dismissal not started yet is not waited for (the picked files load
    /// after the picker began to go, so it has started by then).
    static func settled() async {
        await settled(timeout: .seconds(1)) { leaving().map(CoordinatedDismissal.init) }
    }

    /// `settled` with the dismissals `dismissing` reports, in turn, until
    /// it reports none or `timeout` has passed.
    static func settled(timeout: Duration, dismissing: () -> (any DismissalTransition)?) async {
        let deadline = ContinuousClock.now + timeout
        while ContinuousClock.now < deadline, let transition = dismissing() {
            guard await ended(transition, before: deadline) else { return }
        }
    }

    /// Waits for `transition`'s end: false when none will come (no
    /// transition runs) or `deadline` passed first. Resumes once, however
    /// many times the completion is called.
    private static func ended(_ transition: any DismissalTransition,
                              before deadline: ContinuousClock.Instant) async -> Bool {
        await withCheckedContinuation { (done: CheckedContinuation<Bool, Never>) in
            let once = Once(done, deadline: deadline)
            if !transition.whenDone({ once.resume(true) }) { once.resume(false) }
        }
    }

    /// A continuation resumed by whichever comes first: the end, or false
    /// at the deadline.
    private final class Once: @unchecked Sendable {
        private let lock = NSLock()
        private var continuation: CheckedContinuation<Bool, Never>?
        private var timer: Task<Void, Never>?

        init(_ continuation: CheckedContinuation<Bool, Never>, deadline: ContinuousClock.Instant) {
            self.continuation = continuation
            let timer = Task {
                try? await Task.sleep(until: deadline, clock: .continuous)
                self.resume(false)
            }
            lock.withLock { self.timer = timer }
        }

        func resume(_ value: Bool) {
            let (taken, timer) = lock.withLock {
                defer { (continuation, self.timer) = (nil, nil) }
                return (continuation, self.timer)
            }
            timer?.cancel()
            taken?.resume(returning: value)
        }
    }

    /// The topmost presented screen while it is being dismissed.
    private static func dismissing() -> UIViewController? {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        guard var top = scenes.flatMap(\.windows).first(where: \.isKeyWindow)?.rootViewController else { return nil }
        while let next = top.presentedViewController { top = next }
        return top.isBeingDismissed ? top : nil
    }

    /// The coordinator of the screen being dismissed, if any.
    private static func leaving() -> (any UIViewControllerTransitionCoordinator)? {
        dismissing()?.transitionCoordinator
    }
}
