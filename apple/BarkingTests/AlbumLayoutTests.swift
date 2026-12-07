import XCTest
import SwiftUI
@testable import Barking

/// The album's geometry (plan, Decisions "album geometry" and "nested radii").
final class AlbumLayoutTests: XCTestCase {
    private let w: CGFloat = 280
    private let c: CGFloat = 139

    func testOne() {
        XCTAssertEqual(AlbumLayout.make(ratios: [4.0 / 3.0], width: w).size.height, 210, accuracy: 0.01)
        XCTAssertEqual(AlbumLayout.make(ratios: [4.0 / 3.0], width: w).size.width, 280)
        // Portrait clamps to 0.75: height 4W/3.
        XCTAssertEqual(AlbumLayout.make(ratios: [9.0 / 16.0], width: w).size.height, 373.33, accuracy: 0.01)
        // Panorama clamps to 2.0: height W/2.
        XCTAssertEqual(AlbumLayout.make(ratios: [3], width: w).size.height, 140, accuracy: 0.01)
        XCTAssertEqual(AlbumLayout.ratio(width: 0, height: 0), 1)
        XCTAssertEqual(AlbumLayout.ratio(width: 400, height: 300), 4.0 / 3.0, accuracy: 0.0001)
    }

    func testTwo() {
        let l = AlbumLayout.make(ratios: [1, 1], width: w)
        XCTAssertEqual(l.frames, [CGRect(x: 0, y: 0, width: c, height: c),
                                  CGRect(x: c + 2, y: 0, width: c, height: c)])
        XCTAssertEqual(l.size, CGSize(width: 280, height: c))
        XCTAssertEqual(l.overflow, 0)
    }

    func testThree() {
        let l = AlbumLayout.make(ratios: [1, 1, 1], width: w)
        XCTAssertEqual(l.frames, [CGRect(x: 0, y: 0, width: 280, height: c),
                                  CGRect(x: 0, y: c + 2, width: c, height: c),
                                  CGRect(x: c + 2, y: c + 2, width: c, height: c)])
        XCTAssertEqual(l.size, CGSize(width: 280, height: 280))
    }

    func testFourAndMore() {
        let four = AlbumLayout.make(ratios: Array(repeating: 1, count: 4), width: w)
        XCTAssertEqual(four.frames, [CGRect(x: 0, y: 0, width: c, height: c),
                                     CGRect(x: c + 2, y: 0, width: c, height: c),
                                     CGRect(x: 0, y: c + 2, width: c, height: c),
                                     CGRect(x: c + 2, y: c + 2, width: c, height: c)])
        XCTAssertEqual(four.size, CGSize(width: 280, height: 280))
        XCTAssertEqual(four.overflow, 0)
        XCTAssertEqual(AlbumLayout.make(ratios: Array(repeating: 1, count: 5), width: w).overflow, 1)
        let ten = AlbumLayout.make(ratios: Array(repeating: 1, count: 10), width: w)
        XCTAssertEqual(ten.overflow, 6)
        XCTAssertEqual(ten.frames.count, 4)
    }

    func testCorners() {
        let r = Radius.tag
        XCTAssertEqual(AlbumLayout.corners(index: 0, count: 1), RectangleCornerRadii())
        XCTAssertEqual(AlbumLayout.corners(index: 0, count: 2),
                       RectangleCornerRadii(topLeading: 0, bottomLeading: 0, bottomTrailing: r, topTrailing: r))
        XCTAssertEqual(AlbumLayout.corners(index: 1, count: 2),
                       RectangleCornerRadii(topLeading: r, bottomLeading: r, bottomTrailing: 0, topTrailing: 0))
        XCTAssertEqual(AlbumLayout.corners(index: 0, count: 3),
                       RectangleCornerRadii(topLeading: 0, bottomLeading: r, bottomTrailing: r, topTrailing: 0))
        XCTAssertEqual(AlbumLayout.corners(index: 1, count: 3),
                       RectangleCornerRadii(topLeading: r, bottomLeading: 0, bottomTrailing: r, topTrailing: r))
        XCTAssertEqual(AlbumLayout.corners(index: 2, count: 3),
                       RectangleCornerRadii(topLeading: r, bottomLeading: r, bottomTrailing: 0, topTrailing: r))
        XCTAssertEqual(AlbumLayout.corners(index: 3, count: 4),
                       RectangleCornerRadii(topLeading: r, bottomLeading: r, bottomTrailing: 0, topTrailing: r))
        XCTAssertEqual(AlbumLayout.corners(index: 0, count: 10),
                       RectangleCornerRadii(topLeading: 0, bottomLeading: r, bottomTrailing: r, topTrailing: r))
        XCTAssertEqual(AlbumLayout.corners(index: 1, count: 5),
                       RectangleCornerRadii(topLeading: r, bottomLeading: r, bottomTrailing: r, topTrailing: 0))
        XCTAssertEqual(AlbumLayout.corners(index: 2, count: 5),
                       RectangleCornerRadii(topLeading: r, bottomLeading: 0, bottomTrailing: r, topTrailing: r))
    }

    func testNarrowWidth() {
        let l = AlbumLayout.make(ratios: [1, 1], width: 200)
        XCTAssertEqual(l.frames.map(\.size), [CGSize(width: 99, height: 99), CGSize(width: 99, height: 99)])
        XCTAssertEqual(l.size.width, 200)
    }
}
