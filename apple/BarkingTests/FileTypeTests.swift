import UniformTypeIdentifiers
import XCTest
@testable import Barking

/// A file's type, icon and extension label (plan partie F, Decisions
/// "icons" and "opening"), from the name's extension only; the MIME
/// gives the icon when there is no extension.
final class FileTypeTests: XCTestCase {
    private let code = "code"

    func testIcons() {
        let octet = "application/octet-stream"
        XCTAssertEqual(FileType.icon(name: "a.pdf", mime: octet), "words")
        XCTAssertEqual(FileType.icon(name: "a.zip", mime: octet), "archive")
        XCTAssertEqual(FileType.icon(name: "a.mp3", mime: octet), "wave")
        XCTAssertEqual(FileType.icon(name: "a.mov", mime: octet), "video")
        XCTAssertEqual(FileType.icon(name: "a.xlsx", mime: octet), "table")
        XCTAssertEqual(FileType.icon(name: "a.pptx", mime: octet), "words")
        XCTAssertEqual(FileType.icon(name: "a.html", mime: octet), code)
        XCTAssertEqual(FileType.icon(name: "x.svg", mime: octet), code)
        XCTAssertEqual(FileType.icon(name: "a.txt", mime: octet), "words")
        XCTAssertEqual(FileType.icon(name: "a.unknownext", mime: octet), "words")
        XCTAssertEqual(FileType.icon(name: nil, mime: "image/png"), "photo")
    }

    /// The extension wins over the MIME; the MIME is only the fallback.
    func testExtensionWinsOverMime() {
        XCTAssertEqual(FileType.icon(name: "a.pdf", mime: "text/html"), "words")
        XCTAssertEqual(FileType.icon(name: "report", mime: "application/pdf"), "words")
        XCTAssertEqual(FileType.icon(name: nil, mime: "not a mime"), "words")
    }

    func testWebContent() {
        for name in ["a.html", "a.htm", "a.xhtml", "a.svg", "a.xml", "a.webarchive"] {
            XCTAssertTrue(FileType.isWebContent(name), name)
        }
        // The extension's case never hides web content (F2).
        for name in ["A.HTML", "x.SVG", "a.Xml"] {
            XCTAssertTrue(FileType.isWebContent(name), name)
            XCTAssertTrue(FileType.isWeb(name: name, mime: "application/octet-stream"), name)
            XCTAssertEqual(FileType.icon(name: name, mime: "application/octet-stream"), code, name)
        }
        for name in ["a.pdf", "a.txt", "a.zip", "html", "a"] {
            XCTAssertFalse(FileType.isWebContent(name), name)
        }
    }

    /// The files iOS acts on (a pass, a profile, a link, an event, a
    /// contact) go to the share sheet, never into Quick Look: by extension,
    /// whatever its case, and by MIME when the name has no extension.
    func testActionableFilesAreShared() {
        let octet = "application/octet-stream"
        for name in ["a.pkpass", "a.mobileconfig", "a.webloc", "a.ics", "a.vcf", "A.PKPASS", "b.MobileConfig", "c.VCF"] {
            XCTAssertTrue(FileType.isWebContent(name), name)
            XCTAssertTrue(FileType.isWeb(name: name, mime: octet), name)
            XCTAssertEqual(FileType.icon(name: name, mime: octet), code, name)
        }
        for mime in ["application/vnd.apple.pkpass", "application/x-apple-aspen-config", "text/calendar",
                     "text/vcard", "text/x-vcard", "Text/Calendar"] {
            XCTAssertTrue(FileType.isWeb(name: "invite", mime: mime), mime)
            XCTAssertTrue(FileType.isWeb(name: nil, mime: mime), mime)
        }
        XCTAssertFalse(FileType.isWeb(name: "a.pdf", mime: "application/pdf"))
        XCTAssertFalse(FileType.isWeb(name: "notes", mime: "text/plain"))
    }

    func testTypeFromExtensionOnly() {
        XCTAssertEqual(FileType.type(of: "a.pdf"), .pdf)
        XCTAssertEqual(FileType.type(of: "a.PDF"), .pdf)
        XCTAssertNil(FileType.type(of: "pdf"))
        XCTAssertNil(FileType.type(of: ".pdf"))
    }

    func testExtensionLabel() {
        XCTAssertEqual(FileType.extensionLabel("a.pdf"), "PDF")
        XCTAssertEqual(FileType.extensionLabel("a.tar.gz"), "GZ")
        XCTAssertNil(FileType.extensionLabel("a"))
        XCTAssertNil(FileType.extensionLabel(".bashrc"))
        XCTAssertNil(FileType.extensionLabel(nil))
    }
}
