import Accelerate
import UIKit

/// What a view shows, decoded: the red, green, blue and alpha of each pixel,
/// from 0 to 255. Two renderings of one content need not be equal to the bit:
/// the order of the dots in a path, that of a `Set`, is enough to move some
/// edges by a level or two for good. So pictures are compared by how far apart
/// they are, in the same levels.
struct ScreenPixels {
    let width, height: Int
    var levels: [Float]

    /// Nil when nothing can be drawn.
    @MainActor
    init?(_ view: UIView) {
        let image = UIGraphicsImageRenderer(bounds: view.bounds).image { _ in
            view.drawHierarchy(in: view.bounds, afterScreenUpdates: true)
        }
        guard let picture = image.cgImage, let space = CGColorSpace(name: CGColorSpace.sRGB) else { return nil }
        let (width, height) = (picture.width, picture.height)
        var bytes = [UInt8](repeating: 0, count: width * height * 4)
        let drawn = bytes.withUnsafeMutableBytes { buffer -> Bool in
            guard let context = CGContext(data: buffer.baseAddress, width: width, height: height, bitsPerComponent: 8,
                                          bytesPerRow: width * 4, space: space,
                                          bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return false }
            context.draw(picture, in: CGRect(x: 0, y: 0, width: width, height: height))
            return true
        }
        guard drawn else { return nil }
        self.width = width
        self.height = height
        levels = vDSP.integerToFloatingPoint(bytes, floatingPointType: Float.self)
    }

    /// The root mean square of the differences: a true distance, in which a
    /// slight noise everywhere weighs less than a few dots of another colour.
    /// Infinite between pictures of two sizes.
    func distance(to other: ScreenPixels) -> Float {
        guard width == other.width, height == other.height else { return .infinity }
        return vDSP.rootMeanSquare(vDSP.subtract(levels, other.levels))
    }

    /// The largest difference of all: a single dot is enough.
    func peak(to other: ScreenPixels) -> Float {
        guard width == other.width, height == other.height else { return .infinity }
        return vDSP.maximumMagnitude(vDSP.subtract(levels, other.levels))
    }
}

/// Which of two references a picture is, and the distances that say so.
struct ScreenLook: CustomStringConvertible {
    enum Answer { case first, last, neither }

    let toFirst, toLast: Float
    /// Between the references.
    let apart: Float

    init(_ picture: ScreenPixels, first: ScreenPixels, last: ScreenPixels) {
        toFirst = picture.distance(to: first)
        toLast = picture.distance(to: last)
        apart = first.distance(to: last)
    }

    /// A picture is a reference when it is within a third of what separates
    /// the two: it is then at least twice as far from the other. A blank or
    /// foreign picture is near none, and equal references answer nothing.
    var answer: Answer {
        guard apart.isFinite else { return .neither }
        if toFirst < apart / 3 { return .first }
        if toLast < apart / 3 { return .last }
        return .neither
    }

    var description: String { "\(answer): \(toFirst) from the first, \(toLast) from the last, \(apart) between them" }
}
