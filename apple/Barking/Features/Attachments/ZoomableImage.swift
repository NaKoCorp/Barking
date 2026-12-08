import SwiftUI
import UIKit

/// A photo of the viewer that zooms (plan Decisions "viewer zoom"): a
/// `UIScrollView` from 1x to 4x around an image view the size of the photo
/// fitted to the screen, centred, so the letterbox is never panned. Pinch
/// or double tap (2.5x at the touch point, then back to 1x). `zoomed`
/// follows the scale, so the viewer stops paging and swiping down while
/// zoomed; `onPinch` tells when a pinch starts and ends (at the latest
/// once the scale is back to fitted). A page that is
/// no longer `current` goes back to 1x. A single tap, once it is not a
/// double tap, calls `onTap`.
struct ZoomableImage: UIViewRepresentable {
    let image: CGImage
    @Binding var zoomed: Bool
    var current = true
    var onPinch: (Bool) -> Void = { _ in }
    var onTap: () -> Void = {}

    static let maximumScale: CGFloat = 4
    static let doubleTapScale: CGFloat = 2.5

    func makeCoordinator() -> Coordinator { Coordinator(zoomed: $zoomed, onPinch: onPinch, onTap: onTap) }

    func makeUIView(context: Context) -> UIScrollView {
        let scroll = FittingScrollView()
        scroll.minimumZoomScale = 1
        scroll.maximumZoomScale = Self.maximumScale
        scroll.showsVerticalScrollIndicator = false
        scroll.showsHorizontalScrollIndicator = false
        scroll.contentInsetAdjustmentBehavior = .never
        scroll.decelerationRate = .fast
        scroll.backgroundColor = .clear
        // At 1x nothing to scroll: the swipe down and the paging get the drag.
        scroll.bounces = false
        scroll.bouncesZoom = true
        scroll.delegate = context.coordinator

        let imageView = UIImageView(image: UIImage(cgImage: image))
        imageView.contentMode = .scaleAspectFill
        imageView.isUserInteractionEnabled = false
        scroll.addSubview(imageView)
        scroll.imageView = imageView
        context.coordinator.imageView = imageView

        let double = UITapGestureRecognizer(target: context.coordinator, action: #selector(Coordinator.doubleTapped))
        double.numberOfTapsRequired = 2
        scroll.addGestureRecognizer(double)
        let single = UITapGestureRecognizer(target: context.coordinator, action: #selector(Coordinator.tapped))
        single.require(toFail: double)
        scroll.addGestureRecognizer(single)
        // The viewer's page gives VoiceOver one image element.
        scroll.isAccessibilityElement = false
        scroll.accessibilityElementsHidden = true
        return scroll
    }

    func updateUIView(_ scroll: UIScrollView, context: Context) {
        context.coordinator.zoomed = $zoomed
        context.coordinator.onPinch = onPinch
        context.coordinator.onTap = onTap
        // A sharper decode of the same photo replaces it in place, at the
        // same scale and offset.
        if context.coordinator.imageView?.image?.cgImage !== image {
            context.coordinator.imageView?.image = UIImage(cgImage: image)
        }
        // Paged away while zoomed (VoiceOver can): back to 1x.
        if !current, scroll.zoomScale != 1 {
            scroll.setZoomScale(1, animated: false)
        }
    }

    @MainActor
    final class Coordinator: NSObject, UIScrollViewDelegate {
        var zoomed: Binding<Bool>
        var onPinch: (Bool) -> Void
        var onTap: () -> Void
        weak var imageView: UIImageView?
        /// A pinch was told begun and not yet ended.
        private var pinching = false

        init(zoomed: Binding<Bool>, onPinch: @escaping (Bool) -> Void, onTap: @escaping () -> Void) {
            self.zoomed = zoomed
            self.onPinch = onPinch
            self.onTap = onTap
        }

        func viewForZooming(in scrollView: UIScrollView) -> UIView? { imageView }

        func scrollViewWillBeginZooming(_ scrollView: UIScrollView, with view: UIView?) {
            pinching = true
            onPinch(true)
        }

        func scrollViewDidEndZooming(_ scrollView: UIScrollView, with view: UIView?, atScale scale: CGFloat) {
            endPinch()
        }

        func scrollViewDidZoom(_ scrollView: UIScrollView) {
            (scrollView as? FittingScrollView)?.centre()
            let now = scrollView.zoomScale > 1.01
            scrollView.bounces = now
            if zoomed.wrappedValue != now { zoomed.wrappedValue = now }
            // Back at the fitted size with no finger zooming: the pinch is
            // over even if UIKit never says so (a page reset to 1x).
            if !now, !scrollView.isZooming { endPinch() }
        }

        private func endPinch() {
            guard pinching else { return }
            pinching = false
            onPinch(false)
        }

        @objc func tapped() { onTap() }

        /// 2.5x centred on the touch, or back to 1x.
        @objc func doubleTapped(_ recognizer: UITapGestureRecognizer) {
            guard let scroll = recognizer.view as? UIScrollView, let imageView else { return }
            if scroll.zoomScale > 1.01 {
                scroll.setZoomScale(1, animated: !UIAccessibility.isReduceMotionEnabled)
                return
            }
            let point = recognizer.location(in: imageView)
            let size = CGSize(width: scroll.bounds.width / ZoomableImage.doubleTapScale,
                              height: scroll.bounds.height / ZoomableImage.doubleTapScale)
            let rect = CGRect(x: point.x - size.width / 2, y: point.y - size.height / 2,
                              width: size.width, height: size.height)
            scroll.zoom(to: rect, animated: !UIAccessibility.isReduceMotionEnabled)
        }
    }
}

/// Keeps the image view the size of the photo fitted in the scroll view
/// at 1x, centred: the content is the photo only, never its letterbox.
/// On a rotation or a first layout, the photo is fitted again.
private final class FittingScrollView: UIScrollView {
    weak var imageView: UIImageView?
    private var fittedBounds: CGSize = .zero

    override func layoutSubviews() {
        super.layoutSubviews()
        guard bounds.size != fittedBounds else { return }
        fit()
    }

    private func fit() {
        guard let imageView, let photo = imageView.image?.size, photo.width > 0, photo.height > 0,
              bounds.width > 0, bounds.height > 0
        else { return }
        fittedBounds = bounds.size
        setZoomScale(1, animated: false)
        let scale = min(bounds.width / photo.width, bounds.height / photo.height)
        let fitted = CGSize(width: photo.width * scale, height: photo.height * scale)
        imageView.frame = CGRect(origin: .zero, size: fitted)
        contentSize = fitted
        centre()
    }

    /// The photo in the middle while it is smaller than the screen; once
    /// larger, its edges reach the screen's and no black can be panned in.
    func centre() {
        guard let imageView else { return }
        let x = max((bounds.width - contentSize.width) / 2, 0)
        let y = max((bounds.height - contentSize.height) / 2, 0)
        imageView.center = CGPoint(x: contentSize.width / 2 + x, y: contentSize.height / 2 + y)
    }
}
