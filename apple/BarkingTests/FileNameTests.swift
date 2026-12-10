import XCTest
@testable import BarkingKit

/// A file's name, cleaned like the core's `clean_file_name` (plan partie F,
/// Decisions "one name rule"), split into base and extension, and turned
/// into the one confined path component of an export copy (Decisions "no
/// path from a received name, except one confined component").
final class FileNameTests: XCTestCase {
    private let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}"

    private func rep(_ s: String, _ n: Int) -> String {
        String(repeating: s, count: n)
    }

    /// The core's table (`attachment/name.rs`, `clean_vectors`), same
    /// outputs, and the same two properties: at most 255 bytes, and a
    /// second clean changes nothing.
    func testVectorsMatchCore() {
        let long17 = rep("a", 250) + ".abcdefghijklmnopq"
        let vectors: [(String, String?)] = [
            ("rapport final.pdf", "rapport final.pdf"),
            ("a\nb.txt", "a b.txt"),
            ("a\tb  \r\n c.txt", "a b c.txt"),
            ("invoice\u{202E}fdp.exe", "invoicefdp.exe"),
            ("\u{2066}x\u{2069}.pdf", "x.pdf"),
            ("a\u{200B}b\u{FEFF}c\u{00AD}.txt", "abc.txt"),
            ("  \u{202E}\u{2066} ", nil),
            ("", nil),
            ("\u{7}bell\u{85}.txt", "bell .txt"),
            (rep("\u{E9}", 200) + ".pdf", rep("\u{E9}", 125) + ".pdf"),
            (rep("a", 300), rep("a", 255)),
            (rep(family, 30) + ".png", rep(family, 13) + ".png"),
            (long17, String(decoding: Array(long17.utf8)[..<255], as: UTF8.self)),
            (".bashrc", ".bashrc"),
            ("a \u{301}b.txt", "a \u{301}b.txt"),
            ("a\u{200C}b.txt", "ab.txt"),
            ("\r\n x.txt", "x.txt"),
            (rep("a", 254) + " b", rep("a", 254)),
            (rep("a", 250) + " bcdef.pdf", rep("a", 250) + ".pdf"),
        ]
        for (raw, want) in vectors {
            let got = FileName.clean(raw)
            // Compared on scalars: `==` on String would hide a decomposed é.
            XCTAssertEqual(got.map { Array($0.unicodeScalars) }, want.map { Array($0.unicodeScalars) }, raw.debugDescription)
            if let name = got {
                XCTAssertLessThanOrEqual(name.utf8.count, FileName.maxBytes, raw.debugDescription)
                XCTAssertEqual(FileName.clean(name).map { Array($0.unicodeScalars) }, Array(name.unicodeScalars), raw.debugDescription)
            }
        }
        // The byte counts the plan gives.
        XCTAssertEqual(FileName.clean(vectors[9].0)?.utf8.count, 254)
        XCTAssertEqual(FileName.clean(vectors[11].0)?.utf8.count, 238)
        XCTAssertEqual(FileName.clean(vectors[18].0)?.utf8.count, 254)
    }

    /// The core's `removed_set_and_grapheme_cut`: each listed character
    /// goes, the other White_Space ones become a space, ZWJ stays, and a
    /// cut never splits a grapheme.
    func testRemovedSetAndGraphemeCut() {
        let removed: [Unicode.Scalar] = [
            "\u{0}", "\u{1F}", "\u{7F}", "\u{9F}", "\u{AD}", "\u{61C}", "\u{180E}", "\u{200B}",
            "\u{200C}", "\u{200E}", "\u{200F}", "\u{202A}", "\u{202E}", "\u{2060}", "\u{2064}",
            "\u{2066}", "\u{206F}", "\u{FEFF}", "\u{FFF9}", "\u{FFFB}",
        ]
        for c in removed {
            XCTAssertEqual(FileName.clean("a\(Character(c))b"), "ab", c.debugDescription)
        }
        for c: Unicode.Scalar in ["\u{2028}", "\u{2029}", "\u{A0}", "\u{3000}"] {
            XCTAssertEqual(FileName.clean("a\(Character(c))b"), "a b", c.debugDescription)
        }
        XCTAssertEqual(FileName.clean("a\u{200D}b"), "a\u{200D}b")
        // One grapheme of 1 + 2 × 200 bytes: nothing fits but the extension.
        let accents = rep("\u{301}", 200)
        XCTAssertEqual(FileName.clean("e" + accents + ".pdf"), ".pdf")
        // Without an extension, nothing is left.
        XCTAssertNil(FileName.clean("e" + accents))
    }

    /// The blank fillers go too (the core's list, kept identical): each
    /// one, and the ends of each range. U+FE0F and ZWJ stay.
    func testBlankFillersRemoved() {
        let removed: [Unicode.Scalar] = [
            "\u{34F}", "\u{115F}", "\u{1160}", "\u{17B4}", "\u{17B5}", "\u{180B}", "\u{180C}", "\u{180D}",
            "\u{180F}", "\u{2800}", "\u{3164}", "\u{FE00}", "\u{FE0E}", "\u{FFA0}", "\u{FFFC}",
            "\u{1BCA0}", "\u{1BCA3}", "\u{1D173}", "\u{1D17A}", "\u{E0000}", "\u{E0001}", "\u{E0020}",
            "\u{E007F}", "\u{E0FFF}",
        ]
        for c in removed {
            XCTAssertEqual(FileName.clean("a\(Character(c))b"), "ab", c.debugDescription)
        }
        XCTAssertEqual(FileName.clean("\u{2764}\u{FE0F}.png"), "\u{2764}\u{FE0F}.png")
        XCTAssertEqual(FileName.clean("\u{E1000}"), "\u{E1000}", "past the tags' block")
        // A fake extension padded out of sight with Hangul fillers.
        let padding = rep("\u{3164}", 60) + rep("\u{FFA0}", 60)
        XCTAssertEqual(FileName.clean("photo.jpg" + padding + ".exe"), "photo.jpg.exe")
        // Tag characters (an invisible "pdf") and a braille blank name.
        XCTAssertEqual(FileName.clean("invoice\u{E0070}\u{E0064}\u{E0066}.exe"), "invoice.exe")
        XCTAssertNil(FileName.clean("\u{2800}\u{2800}"))
        XCTAssertNil(FileName.clean("\u{115F}\u{1160} \u{3164}"))
    }

    /// `/` and `\` never reach a receiver; `.` and `..` alone are no name.
    func testPathCharactersAndDots() {
        XCTAssertEqual(FileName.clean("../../etc/passwd"), ".._.._etc_passwd")
        XCTAssertEqual(FileName.clean("a\\b.txt"), "a_b.txt")
        XCTAssertEqual(FileName.clean("/"), "_")
        XCTAssertNil(FileName.clean("."))
        XCTAssertNil(FileName.clean(".."))
        XCTAssertNil(FileName.clean(" \u{200B}.. "))
        XCTAssertEqual(FileName.clean("..."), "...")
        XCTAssertEqual(FileName.clean(".bashrc"), ".bashrc")
    }

    func testParts() {
        XCTAssertTrue(FileName.parts("a.tar.gz") == ("a.tar", "gz"))
        XCTAssertTrue(FileName.parts(".bashrc") == (".bashrc", nil))
        XCTAssertTrue(FileName.parts("x.") == ("x.", nil))
        XCTAssertTrue(FileName.parts("x.abcdefghijklmnopq") == ("x.abcdefghijklmnopq", nil))
        // 16 bytes is still an extension; the case is kept.
        XCTAssertTrue(FileName.parts("x.abcdefghijklmnoP") == ("x", "abcdefghijklmnoP"))
        XCTAssertTrue(FileName.parts("Rapport.PDF") == ("Rapport", "PDF"))
    }

    func testExportComponent() {
        let octet = "application/octet-stream"
        let pdf = "application/pdf"
        XCTAssertEqual(FileName.exportComponent("../../etc/passwd", mime: octet), "_._.._etc_passwd")
        XCTAssertEqual(FileName.exportComponent("a:b\\c.pdf", mime: octet), "a_b_c.pdf")
        XCTAssertEqual(FileName.exportComponent(".hidden", mime: octet), "_hidden")
        XCTAssertEqual(FileName.exportComponent(nil, mime: octet), "File")
        XCTAssertEqual(FileName.exportComponent("", mime: octet), "File")
        XCTAssertEqual(FileName.exportComponent("..", mime: octet), "File")
        XCTAssertEqual(FileName.exportComponent(".", mime: octet), "File")
        XCTAssertEqual(FileName.exportComponent(nil, mime: pdf), "File.pdf")
        let long = FileName.exportComponent(rep("a", 255), mime: pdf)
        XCTAssertEqual(long, rep("a", 251) + ".pdf")
        XCTAssertEqual(long.utf8.count, 255)
        XCTAssertEqual(FileName.exportComponent("report", mime: pdf), "report.pdf")
        XCTAssertEqual(FileName.exportComponent("report", mime: "text/html"), "report")
        XCTAssertEqual(FileName.exportComponent("a.pdf", mime: "text/html"), "a.pdf")
        // A hostile name is cleaned first.
        XCTAssertEqual(FileName.exportComponent("Facture\u{202E}fdp.exe", mime: pdf), "Facturefdp.exe")
        // A base that is one grapheme too long for the added extension
        // never leaves a hidden file.
        XCTAssertEqual(FileName.exportComponent("e" + rep("\u{301}", 127), mime: pdf), "File.pdf")
    }

    /// Every component is one non-empty path component of at most 255 bytes.
    func testExportComponentIsOneComponent() {
        let names: [String?] = [
            nil, "", ".", "..", "/", "//", "a/../b", "\\..\\", ":", "~/x", ".../",
            rep("\u{E9}", 200), rep(family, 30), rep("a", 255) + ".abcdefghijklmnopq",
        ]
        for name in names {
            for mime in ["application/pdf", "application/octet-stream", "text/html"] {
                let c = FileName.exportComponent(name, mime: mime)
                XCTAssertFalse(c.isEmpty)
                XCTAssertFalse(c.hasPrefix("."), c)
                XCTAssertFalse(c.contains("/") || c.contains("\\") || c.contains(":"), c)
                XCTAssertLessThanOrEqual(c.utf8.count, FileName.maxBytes, c)
            }
        }
    }

    func testMimeAllowlist() {
        XCTAssertEqual(FileName.mimeExtensions, [
            "application/pdf": "pdf",
            "image/jpeg": "jpg",
            "image/png": "png",
            "image/heic": "heic",
            "text/plain": "txt",
            "video/mp4": "mp4",
            "audio/mp4": "m4a",
        ])
    }
}
