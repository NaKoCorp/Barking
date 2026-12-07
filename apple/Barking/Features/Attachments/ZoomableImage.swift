import SwiftUI
import UIKit

/// A photo of the viewer that zooms (plan Decisions "viewer zoom"): a
/// `UIScrollView` from 1x to 4x around an aspect-fit image view, pinch or
/// double tap (2.5x at the touch point, then back to 1x). `zoomed` follows
/// the scale, so the viewer stops paging and swiping down while zoomed. A
/// single tap, once it is not a double tap, calls `onTap`.
struct ZoomableImage: UIViewRepresentable {
    let image: CGImage
    @Binding var zoomed: Bool
    var onTap: () -> Void = {}

    static let maximumScale: CGFloat = 4
    static let doubleTapScale: CGFloat = 2.5

    func makeCoordinator() -> Coordinator { Coordinator(zoomed: $zoomed, onTap: onTap) }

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
        imageView.contentMode = .scaleAspectFit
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
        context.coordinator.onTap = onTap
        // A sharper decode of the same photo replaces it in place, at the
        // same scale and offset.
        if context.coordinator.imageView?.image?.cgImage !== image {
            context.coordinator.imageView?.image = UIImage(cgImage: image)
        }
    }

    @MainActor
    final class Coordinator: NSObject, UIScrollViewDelegate {
        var zoomed: Binding<Bool>
        var onTap: () -> Void
        weak var imageView: UIImageView?

        init(zoomed: Binding<Bool>, onTap: @escaping () -> Void) {
            self.zoomed = zoomed
            self.onTap = onTap
        }

        func viewForZooming(in scrollView: UIScrollView) -> UIView? { imageView }

        func scrollViewDidZoom(_ scrollView: UIScrollView) {
            let now = scrollView.zoomScale > 1.01
            scrollView.bounces = now
            if zoomed.wrappedValue != now { zoomed.wrappedValue = now }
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

/// Keeps the image view the size of the scroll view at 1x: on a rotation
/// or a first layout, the photo is fitted again.
private final class FittingScrollView: UIScrollView {
    weak var imageView: UIImageView?
    private var fittedSize: CGSize = .zero

    override func layoutSubviews() {
        super.layoutSubviews()
        guard let imageView, bounds.size != fittedSize else { return }
        fittedSize = bounds.size
        setZoomScale(1, animated: false)
        imageView.frame = CGRect(origin: .zero, size: bounds.size)
        contentSize = bounds.size
    }
}
