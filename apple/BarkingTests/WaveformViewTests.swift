import XCTest
@testable import Barking

/// The waveform's geometry (plan Decisions "voice bubble", pre-flight F19):
/// 64 bars with 1 pt gaps, floored to whole points, never under 1 pt; 32
/// bars (the max of each pair) where 64 would not fit.
final class WaveformViewTests: XCTestCase {
    func testBarWidth() {
        XCTAssertEqual(WaveformView.barWidth(available: 192), 2, "floored from 2.016")
        XCTAssertEqual(WaveformView.barWidth(available: 100), 1, "never under 1 pt")
        XCTAssertEqual(WaveformView.barWidth(available: 400), 2, "the width stops at 192 pt")
        XCTAssertEqual(WaveformView.barWidth(available: 100, bars: 32), 2, "floor((100 − 31) / 32)")
        XCTAssertEqual(WaveformView.barWidth(available: 40, bars: 32), 1)
    }

    func testBarCount() {
        XCTAssertEqual(WaveformView.bars(available: 100), 32)
        XCTAssertEqual(WaveformView.bars(available: 126), 32)
        XCTAssertEqual(WaveformView.bars(available: 127), 64)
        XCTAssertEqual(WaveformView.bars(available: 192), 64)
    }

    /// Fewer values than bars are right-aligned (the locked row's live
    /// meter); 32 bars keep the louder of each pair.
    func testSlots() {
        let full = (0..<64).map { UInt8($0 % 16) }
        XCTAssertEqual(WaveformView.slots(full, bars: 64), full.map { Optional($0) })
        let halved = WaveformView.slots(full, bars: 32)
        XCTAssertEqual(halved.count, 32)
        XCTAssertEqual(halved[0], 1)
        XCTAssertEqual(halved[7], 15)

        let live: [UInt8] = [3, 9]
        let shown = WaveformView.slots(live, bars: 64)
        XCTAssertEqual(shown.count, 64)
        XCTAssertEqual(shown.compactMap { $0 }, [3, 9])
        XCTAssertNil(shown[61])
        XCTAssertEqual(shown[63], 9)
        XCTAssertEqual(WaveformView.slots(live, bars: 32).suffix(1), [9])
        XCTAssertEqual(WaveformView.slots([20], bars: 64).last, 15, "clamped to 15")
    }
}
