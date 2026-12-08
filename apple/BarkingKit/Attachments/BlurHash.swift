import CoreGraphics
import Foundation

/// BlurHash (spec partie C): a 28-character summary of a photo (4 x 3 DCT
/// components) that draws a blurred preview, so a bubble keeps its size before
/// the photo arrives. Public algorithm (base 83, sRGB <-> linear), written here
/// without a package. Both sides sample at pixel centres (orthogonal basis, so a
/// solid colour has no AC energy). A hash comes from the contact: `decode` never trusts it.
public enum BlurHash {
    private static let alphabet = Array("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz#$%*+,-.:;=?@[]^_{|}~".utf8)
    private static let digits: [UInt8: Int] = {
        var table: [UInt8: Int] = [:]
        for (index, byte) in alphabet.enumerated() { table[byte] = index }
        return table
    }()
    /// Side of the thumbnail the encoder draws; enough for a blur, cheap to sum.
    private static let thumbnailSide = 32

    // MARK: Validation

    /// Whether `hash` is only base-83 characters and has the length its size
    /// byte announces.
    static func isValid(_ hash: String) -> Bool {
        components(of: hash) != nil
    }

    /// The (x, y) component counts a hash announces, or nil if it is malformed.
    private static func components(of hash: String) -> (x: Int, y: Int)? {
        let bytes = Array(hash.utf8)
        guard let first = bytes.first, let size = digits[first] else { return nil }
        let x = size % 9 + 1
        let y = size / 9 + 1
        guard bytes.count == 4 + 2 * x * y, bytes.allSatisfy({ digits[$0] != nil }) else { return nil }
        return (x, y)
    }

    // MARK: Encode

    /// The hash of `image`, drawn first as a 32 px sRGB thumbnail; nil if a
    /// component count is outside 1...9 or the thumbnail cannot be drawn.
    public static func encode(_ image: CGImage, componentsX: Int = 4, componentsY: Int = 3) -> String? {
        guard (1...9).contains(componentsX), (1...9).contains(componentsY) else { return nil }
        let side = thumbnailSide
        var pixels = [UInt8](repeating: 0, count: side * side * 4)
        let drawn = pixels.withUnsafeMutableBytes { buffer -> Bool in
            guard let space = CGColorSpace(name: CGColorSpace.sRGB),
                  let context = CGContext(
                    data: buffer.baseAddress, width: side, height: side, bitsPerComponent: 8,
                    bytesPerRow: side * 4, space: space,
                    bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
            else { return false }
            context.interpolationQuality = .medium
            context.draw(image, in: CGRect(x: 0, y: 0, width: side, height: side))
            return true
        }
        guard drawn else { return nil }

        var factors: [(Float, Float, Float)] = []
        for j in 0..<componentsY {
            for i in 0..<componentsX {
                let normalisation: Float = (i == 0 && j == 0) ? 1 : 2
                var r: Float = 0, g: Float = 0, b: Float = 0
                for y in 0..<side {
                    for x in 0..<side {
                        let basis = normalisation
                            * cos(Float.pi * Float(i) * (Float(x) + 0.5) / Float(side))
                            * cos(Float.pi * Float(j) * (Float(y) + 0.5) / Float(side))
                        let p = (y * side + x) * 4
                        r += basis * sRGBToLinear(pixels[p])
                        g += basis * sRGBToLinear(pixels[p + 1])
                        b += basis * sRGBToLinear(pixels[p + 2])
                    }
                }
                let scale = 1 / Float(side * side)
                factors.append((r * scale, g * scale, b * scale))
            }
        }

        let dc = factors[0]
        let ac = factors.dropFirst()
        var hash = base83((componentsX - 1) + (componentsY - 1) * 9, length: 1)
        let maximum: Float
        if ac.isEmpty {
            maximum = 1
            hash += base83(0, length: 1)
        } else {
            let actual = ac.reduce(Float(0)) { max($0, abs($1.0), abs($1.1), abs($1.2)) }
            let quantised = max(0, min(82, Int(actual * 166 - 0.5)))
            maximum = Float(quantised + 1) / 166
            hash += base83(quantised, length: 1)
        }
        hash += base83(encodeDC(dc), length: 4)
        for factor in ac { hash += base83(encodeAC(factor, maximum: maximum), length: 2) }
        return hash
    }

    // MARK: Decode

    /// A `width` x `height` sRGB image drawn from `hash`, or nil if the hash has
    /// a bad length or a character outside the base-83 alphabet.
    public static func decode(_ hash: String, width: Int = 32, height: Int = 32, punch: Float = 1) -> CGImage? {
        guard width > 0, height > 0, let (cx, cy) = components(of: hash) else { return nil }
        let bytes = Array(hash.utf8)
        func value(_ range: Range<Int>) -> Int {
            bytes[range].reduce(0) { $0 * 83 + (digits[$1] ?? 0) }
        }
        let maximum = Float(value(1..<2) + 1) / 166 * punch
        var colours: [(Float, Float, Float)] = []
        for index in 0..<(cx * cy) {
            if index == 0 {
                colours.append(decodeDC(value(2..<6)))
            } else {
                let start = 4 + index * 2
                colours.append(decodeAC(value(start..<(start + 2)), maximum: maximum))
            }
        }

        var pixels = [UInt8](repeating: 255, count: width * height * 4)
        for y in 0..<height {
            for x in 0..<width {
                var r: Float = 0, g: Float = 0, b: Float = 0
                for j in 0..<cy {
                    for i in 0..<cx {
                        let basis = cos(Float.pi * Float(i) * (Float(x) + 0.5) / Float(width))
                            * cos(Float.pi * Float(j) * (Float(y) + 0.5) / Float(height))
                        let colour = colours[i + j * cx]
                        r += colour.0 * basis
                        g += colour.1 * basis
                        b += colour.2 * basis
                    }
                }
                let p = (y * width + x) * 4
                pixels[p] = linearToSRGB(r)
                pixels[p + 1] = linearToSRGB(g)
                pixels[p + 2] = linearToSRGB(b)
            }
        }
        guard let space = CGColorSpace(name: CGColorSpace.sRGB),
              let provider = CGDataProvider(data: Data(pixels) as CFData)
        else { return nil }
        return CGImage(
            width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: width * 4,
            space: space, bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue),
            provider: provider, decode: nil, shouldInterpolate: true, intent: .defaultIntent)
    }

    // MARK: Colour maths

    private static func sRGBToLinear(_ byte: UInt8) -> Float {
        let v = Float(byte) / 255
        return v <= 0.04045 ? v / 12.92 : pow((v + 0.055) / 1.055, 2.4)
    }

    private static func linearToSRGB(_ value: Float) -> UInt8 {
        let v = max(0, min(1, value))
        let s = v <= 0.0031308 ? v * 12.92 : 1.055 * pow(v, 1 / 2.4) - 0.055
        return UInt8(max(0, min(255, s * 255 + 0.5)))
    }

    private static func signPow(_ value: Float, _ exponent: Float) -> Float {
        copysign(pow(abs(value), exponent), value)
    }

    private static func encodeDC(_ c: (Float, Float, Float)) -> Int {
        Int(linearToSRGB(c.0)) << 16 | Int(linearToSRGB(c.1)) << 8 | Int(linearToSRGB(c.2))
    }

    private static func decodeDC(_ value: Int) -> (Float, Float, Float) {
        (sRGBToLinear(UInt8(value >> 16 & 255)), sRGBToLinear(UInt8(value >> 8 & 255)), sRGBToLinear(UInt8(value & 255)))
    }

    private static func encodeAC(_ c: (Float, Float, Float), maximum: Float) -> Int {
        func quantise(_ v: Float) -> Int {
            max(0, min(18, Int(floor(signPow(v / maximum, 0.5) * 9 + 9.5))))
        }
        return quantise(c.0) * 19 * 19 + quantise(c.1) * 19 + quantise(c.2)
    }

    private static func decodeAC(_ value: Int, maximum: Float) -> (Float, Float, Float) {
        func channel(_ q: Int) -> Float { signPow((Float(q) - 9) / 9, 2) * maximum }
        return (channel(value / (19 * 19)), channel(value / 19 % 19), channel(value % 19))
    }

    private static func base83(_ value: Int, length: Int) -> String {
        var result = ""
        var divisor = 1
        for _ in 1..<length { divisor *= 83 }
        for _ in 0..<length {
            result.append(Character(UnicodeScalar(alphabet[value / divisor % 83])))
            divisor = max(divisor / 83, 1)
        }
        return result
    }
}
