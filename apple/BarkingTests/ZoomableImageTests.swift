import SwiftUI
import UIKit
import XCTest
@testable import Barking

/// The viewer's zoom (plan Decisions "viewer zoom"): a pinch that UIKit
/// never reports ended is ended anyway once the photo is back at its
/// fitted size, so the viewer pages and closes again.
@MainActor
final class ZoomableImageTests: XCTestCase {
    func testPinchEndsWhenTheScaleIsBackToFitted() {
        var zoomed = false
        var pinches: [Bool] = []
        let coordinator = ZoomableImage.Coordinator(zoomed: Binding(get: { zoomed }, set: { zoomed = $0 }),
                                                    onPinch: { pinches.append($0) }, onTap: {})
        let scroll = UIScrollView(frame: CGRect(x: 0, y: 0, width: 100, height: 100))
        scroll.minimumZoomScale = 1
        scroll.maximumZoomScale = ZoomableImage.maximumScale
        let image = UIImageView(frame: scroll.bounds)
        scroll.addSubview(image)
        scroll.contentSize = image.frame.size
        coordinator.imageView = image
        scroll.delegate = coordinator

        coordinator.scrollViewWillBeginZooming(scroll, with: image)
        scroll.setZoomScale(2, animated: false)
        XCTAssertEqual(pinches, [true], "still zoomed: the pinch goes on")
        XCTAssertTrue(zoomed)
        // Back to 1x without `scrollViewDidEndZooming`.
        scroll.setZoomScale(1, animated: false)
        XCTAssertEqual(pinches, [true, false])
        XCTAssertFalse(zoomed)
        // A late end is not told twice.
        coordinator.scrollViewDidEndZooming(scroll, with: image, atScale: 1)
        XCTAssertEqual(pinches, [true, false])
    }

    /// A pinch reported ended the usual way is told once.
    func testPinchEndedByUIKitIsToldOnce() {
        var pinches: [Bool] = []
        let coordinator = ZoomableImage.Coordinator(zoomed: .constant(false), onPinch: { pinches.append($0) },
                                                    onTap: {})
        let scroll = UIScrollView(frame: CGRect(x: 0, y: 0, width: 100, height: 100))
        coordinator.scrollViewWillBeginZooming(scroll, with: nil)
        coordinator.scrollViewDidEndZooming(scroll, with: nil, atScale: 2)
        XCTAssertEqual(pinches, [true, false])
    }
}
