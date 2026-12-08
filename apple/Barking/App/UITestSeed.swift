#if BARKING_DEV
import BarkingKit
import CoreMedia
import Foundation
import UIKit

/// Launch arguments of the UI tests that are read after the identity reset.
/// Never compiled into Release.
enum UITestFlags {
    /// `-BarkingUITestNoAnimations`: no animation anywhere, so a test never
    /// waits for one to end.
    static var noAnimations: Bool {
        ProcessInfo.processInfo.arguments.contains("-BarkingUITestNoAnimations")
    }

    /// `-BarkingUITestFakeMic`: the conversation records with `FakeMicEngine`,
    /// access granted, so no simulator microphone is needed.
    static var fakeMic: Bool {
        ProcessInfo.processInfo.arguments.contains("-BarkingUITestFakeMic")
    }

    /// `-BarkingUITestSlowMic`, with `-BarkingUITestFakeMic`: the fake
    /// microphone's clock runs ten times slower, so a short press stays
    /// under the 500 ms minimum however slow the runner is (final review 6).
    static var slowMic: Bool {
        ProcessInfo.processInfo.arguments.contains("-BarkingUITestSlowMic")
    }

    /// `-BarkingUITestVoiceOver`: the microphone takes the VoiceOver path (a
    /// button with two taps) without VoiceOver running.
    static var voiceOver: Bool {
        ProcessInfo.processInfo.arguments.contains("-BarkingUITestVoiceOver")
    }

    /// `-BarkingUITestPickFile`: the "+" menu's File row picks
    /// `UITestFiles.samplePDF()` at once, without the system picker.
    static var pickFile: Bool {
        ProcessInfo.processInfo.arguments.contains("-BarkingUITestPickFile")
    }
}

/// The file the UI tests "pick" (`UITestFlags.pickFile`) and the `file`
/// seed sends: a one-page PDF outside the app's container, as a picked
/// file is.
enum UITestFiles {
    static let name = "Rapport annuel 2026.pdf"

    /// Writes the PDF to `<tmp>/ui-pick/<name>` (again each time) and
    /// returns its URL.
    static func samplePDF() -> URL {
        let dir = FileManager.default.temporaryDirectory.appending(path: "ui-pick")
        let url = dir.appending(path: name)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let page = CGRect(x: 0, y: 0, width: 595, height: 842)
        let data = UIGraphicsPDFRenderer(bounds: page).pdfData { context in
            context.beginPage()
            ("Rapport annuel 2026" as NSString).draw(at: CGPoint(x: 72, y: 72),
                                                     withAttributes: [.font: UIFont.systemFont(ofSize: 24)])
        }
        try? data.write(to: url, options: .atomic)
        return url
    }
}

/// An identity made at launch, so a UI test starts on the chats instead of
/// walking the onboarding: `-BarkingUITestSeed <scenario>` and, for a
/// contact, `-BarkingUITestSeedCard <card>`.
@MainActor
enum UITestSeed {
    enum Error: Swift.Error, Equatable, CustomStringConvertible {
        case unknownScenario(String)
        case missingCard(String)

        var description: String {
            switch self {
            case .unknownScenario(let name): "unknown UI test seed scenario \"\(name)\""
            case .missingCard(let name): "UI test seed scenario \"\(name)\" needs -BarkingUITestSeedCard"
            }
        }
    }

    /// Creates what the arguments ask for; nothing without `-BarkingUITestSeed`.
    /// Every handle is released on return: the core holds a file lock while a
    /// device is open, and `boot()` opens the identity again right after.
    static func apply(_ arguments: [String]) throws {
        guard let scenario = value(of: "-BarkingUITestSeed", in: arguments) else { return }
        switch scenario {
        case "ready": _ = try ready(card: value(of: "-BarkingUITestSeedCard", in: arguments))
        case "deliveries": try deliveries(card: value(of: "-BarkingUITestSeedCard", in: arguments))
        case "history": try history(card: value(of: "-BarkingUITestSeedCard", in: arguments))
        case "album": try album(card: value(of: "-BarkingUITestSeedCard", in: arguments))
        case "video": try video(card: value(of: "-BarkingUITestSeedCard", in: arguments))
        case "voice": try voice(card: value(of: "-BarkingUITestSeedCard", in: arguments))
        case "file": try file(card: value(of: "-BarkingUITestSeedCard", in: arguments))
        default: throw Error.unknownScenario(scenario)
        }
    }

    /// A confirmed identity named Alice, with Sam in the contacts if a card
    /// is given, added as the app adds by default: with an invitation sent
    /// (otherwise his conversation says no invitation reached him); returns
    /// the device and Sam's fingerprint.
    private static func ready(card: String?) throws -> (device: Device, sam: String?) {
        let created = try DeviceFactory.createNew(deviceName: "iPhone")
        try created.device.setDisplayName(name: "Alice")
        let sam = try card.map { try created.device.addContact(card: $0, alias: "Sam") }
        if let sam { try created.device.invite(contact: sam) }
        UserDefaults.standard.set(true, forKey: OnboardingModel.confirmedKey)
        return (created.device, sam)
    }

    /// `ready`, then four real messages to Sam, whose states
    /// `UITestDeliveries` forces (spec Lot M §6.8).
    private static func deliveries(card: String?) throws {
        guard card != nil else { throw Error.missingCard("deliveries") }
        let (device, sam) = try ready(card: card)
        guard let sam else { throw Error.missingCard("deliveries") }
        for body in UITestDeliveries.bodies() { try device.sendText(contact: sam, text: body, replyTo: nil) }
        let ids = try device.messagesWith(contact: sam).filter(\.outgoing).map(\.id)
        UITestDeliveries.Seed(contact: sam, ids: ids, base: UInt64(Date().timeIntervalSince1970)).save()
    }

    /// `ready`, then 40 messages to Sam: more than a screen of history.
    private static func history(card: String?) throws {
        let (device, sam) = try ready(card: card)
        guard let sam else { throw Error.missingCard("history") }
        for n in 1...40 { try device.sendText(contact: sam, text: "History message \(n)", replyTo: nil) }
    }

    /// The caption of the `album` scenario.
    static let albumCaption = "Plage"

    /// The colours of the album's photos, one per photo: the first is
    /// landscape, the others square.
    static let albumColors: [UIColor] = [(0.0, 0.76, 0.82), (1.0, 0.55, 0.16), (1.0, 0.8, 0.0), (0.0, 0.3, 0.55),
                                         (0.2, 0.7, 0.35)].map { UIColor(red: $0.0, green: $0.1, blue: $0.2, alpha: 1) }

    /// `ready`, then an album of five small generated photos with the
    /// caption "Plage" to Sam, prepared as the app prepares a camera photo.
    /// UI tests have no network: it stays `Uploading` (`-BarkingUITestAlbumSent`
    /// shows it sent).
    private static func album(card: String?) throws {
        let (device, sam) = try ready(card: card)
        guard let sam else { throw Error.missingCard("album") }
        let dir = try SharedPaths.preparing
        let photos = try albumColors.enumerated().map { i, color in
            try PhotoPreparer.prepare(cameraImage: albumImage(color, landscape: i == 0), metadata: nil, into: dir)
        }
        _ = try device.sendAttachments(contacts: [sam], items: photos.map(\.input), caption: albumCaption,
                                       replyTo: nil, ttlSecs: nil)
    }

    /// The length of the `video` scenario's video.
    static let videoDurationMs: UInt32 = 3000

    /// `ready`, then a mixed album to Sam captioned "Plage": the album's
    /// first two photos, then a 3 s 1280 x 720 H.264/AAC video (its
    /// BlurHash from its poster frame's colour). It stays
    /// `Uploading`, as `album` does. The video is written by `SampleVideo`,
    /// not prepared: its compression is the unit tests' (F14).
    private static func video(card: String?) throws {
        let (device, sam) = try ready(card: card)
        guard let sam else { throw Error.missingCard("video") }
        let dir = try SharedPaths.preparing
        let photos = try albumColors.prefix(2).enumerated().map { i, color in
            try PhotoPreparer.prepare(cameraImage: albumImage(color, landscape: i == 0), metadata: nil, into: dir).input
        }
        _ = try device.sendAttachments(contacts: [sam], items: photos + [sampleVideo(in: dir)], caption: albumCaption,
                                       replyTo: nil, ttlSecs: nil)
    }

    /// The written video's outcome, handed from the writer's task to the
    /// main thread waiting on it.
    private final class Written: @unchecked Sendable {
        var error: Swift.Error?
    }

    /// The length of the `voice` scenario's voice.
    static let voiceDurationMs: UInt32 = 3000

    /// `ready`, then a 3 s `SampleVoice` to Sam, prepared by `VoicePreparer`
    /// as the app prepares a recording. UI tests have no network: it stays
    /// `Uploading`, so its upload state and Cancel show (pre-flight F17).
    private static func voice(card: String?) throws {
        let (device, sam) = try ready(card: card)
        guard let sam else { throw Error.missingCard("voice") }
        let voice = try sampleVoice(in: SharedPaths.preparing)
        _ = try device.sendAttachments(contacts: [sam], items: [voice.input], caption: "", replyTo: nil,
                                       ttlSecs: nil)
    }

    /// The name the `file` scenario sends: `UITestFiles.name` with a
    /// right-to-left override, which the core removes at send.
    static let fileSentName = "Rapport\u{202E} annuel 2026.pdf"

    /// `ready`, then `UITestFiles.samplePDF()` prepared by `FilePreparer`
    /// as the app prepares a picked file, sent to Sam under `fileSentName`.
    /// UI tests have no network: it stays `Uploading`
    /// (`-BarkingUITestAlbumSent` shows it sent).
    private static func file(card: String?) throws {
        let (device, sam) = try ready(card: card)
        guard let sam else { throw Error.missingCard("file") }
        var input = try samplePDF(in: SharedPaths.preparing).input
        input.fileName = fileSentName
        _ = try device.sendAttachments(contacts: [sam], items: [input], caption: "", replyTo: nil,
                                       ttlSecs: nil)
    }

    /// The prepared file, handed from the preparer's task to the main
    /// thread waiting on it.
    private final class PreparedSample: @unchecked Sendable {
        var result: Result<PreparedFile, Swift.Error>?
    }

    /// Copies the sample PDF into `dir`. The main thread waits:
    /// `FilePreparer` coordinates on a private queue and never needs it
    /// (F24, pre-flight P6).
    private static func samplePDF(in dir: URL) throws -> PreparedFile {
        let picked = UITestFiles.samplePDF()
        let prepared = PreparedSample()
        let done = DispatchSemaphore(value: 0)
        Task.detached {
            do {
                prepared.result = .success(try await FilePreparer.prepare(picked, into: dir))
            } catch {
                prepared.result = .failure(error)
            }
            done.signal()
        }
        done.wait()
        guard let result = prepared.result else { throw FilePreparationError.unreadable }
        return try result.get()
    }

    /// The prepared voice, handed from the preparer's task to the main
    /// thread waiting on it.
    private final class Prepared: @unchecked Sendable {
        var result: Result<PreparedVoice, Swift.Error>?
    }

    /// Writes the scenario's tone to a scratch file and prepares it into
    /// `dir`. The main thread waits: `SampleVoice`, `VoicePreparer` and
    /// `VoiceWaveform` are nonisolated and never need it (F24). The
    /// scratch recording goes once prepared, as the app's draft does.
    private static func sampleVoice(in dir: URL) throws -> PreparedVoice {
        let recording = FileManager.default.temporaryDirectory
            .appendingPathComponent("\(UUID().uuidString).\(VoiceFormat.fileExtension)")
        defer { try? FileManager.default.removeItem(at: recording) }
        let seconds = Double(voiceDurationMs) / 1000
        let prepared = Prepared()
        let done = DispatchSemaphore(value: 0)
        Task.detached {
            do {
                try SampleVoice.write(seconds: seconds, to: recording)
                prepared.result = .success(try await VoicePreparer.prepare(recording, into: dir))
            } catch {
                prepared.result = .failure(error)
            }
            done.signal()
        }
        done.wait()
        guard let result = prepared.result else { throw VoicePreparationError.unreadable }
        return try result.get()
    }

    /// Writes the scenario's video into `dir` and describes it as the app
    /// sends a prepared one. The main thread waits for the writer, which
    /// never needs it: `apply` runs before the first screen.
    private static func sampleVideo(in dir: URL) throws -> AttachmentInput {
        let url = dir.appendingPathComponent("\(UUID().uuidString).mp4")
        var options = SampleVideo.Options()
        options.seconds = Double(videoDurationMs) / 1000
        options.fileType = .mp4
        options.faststart = true
        let written = Written()
        let done = DispatchSemaphore(value: 0)
        Task.detached { [options] in
            do { try await SampleVideo.write(options, to: url) } catch { written.error = error }
            done.signal()
        }
        done.wait()
        if let error = written.error { throw error }
        let bytes = try FileManager.default.attributesOfItem(atPath: url.path)[.size] as? UInt64 ?? 0
        // The BlurHash of the poster frame, as a prepared video's: the
        // colour of the second the poster is taken at.
        let at = VideoPoster.time(duration: CMTime(value: CMTimeValue(videoDurationMs), timescale: 1000))
        let poster = SampleVideo.colourImage(second: Int(at.seconds), size: CGSize(width: 64, height: 36))
        return AttachmentInput(path: url.path, kind: .video, mime: "video/mp4", width: UInt16(options.size.width),
                               height: UInt16(options.size.height), durationMs: videoDurationMs, waveform: nil,
                               fileName: nil, blurhash: poster.flatMap { BlurHash.encode($0) },
                               originalBytes: bytes, stripped: 0)
    }

    /// A plain photo of `color` with a lighter band, so a page of the
    /// viewer and its zoom can be told apart.
    private static func albumImage(_ color: UIColor, landscape: Bool) -> UIImage {
        let size = landscape ? CGSize(width: 640, height: 480) : CGSize(width: 480, height: 480)
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        return UIGraphicsImageRenderer(size: size, format: format).image { context in
            color.setFill()
            context.fill(CGRect(origin: .zero, size: size))
            UIColor.white.withAlphaComponent(0.5).setFill()
            context.fill(CGRect(x: 0, y: size.height * 0.45, width: size.width, height: size.height * 0.1))
        }
    }

    private static func value(of flag: String, in arguments: [String]) -> String? {
        guard let i = arguments.firstIndex(of: flag), i + 1 < arguments.count else { return nil }
        return arguments[i + 1]
    }
}
#else
/// Release has no UI test flags: nothing is turned off by one.
enum UITestFlags {
    static var noAnimations: Bool { false }
    static var fakeMic: Bool { false }
    static var voiceOver: Bool { false }
    static var pickFile: Bool { false }
}
#endif
