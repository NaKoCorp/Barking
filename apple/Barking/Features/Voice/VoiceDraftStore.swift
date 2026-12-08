import BarkingKit
import Foundation
import OSLog

/// A voice message stopped into review: its recording and how long it is,
/// kept per contact until it is sent or deleted (plan Decisions "drafts").
struct VoiceDraft: Equatable, Codable {
    let id: UUID
    let contact: String
    let durationMs: UInt32
    var file: URL

    /// The JSON is exactly `{"contact", "durationMs"}` (pre-flight F21): the
    /// id is the file name, and the recording's URL is rebuilt from it.
    enum CodingKeys: String, CodingKey {
        case contact, durationMs
    }

    init(id: UUID, contact: String, durationMs: UInt32, file: URL) {
        self.id = id
        self.contact = contact
        self.durationMs = durationMs
        self.file = file
    }

    /// Decodes with `VoiceDraft.idKey` and `VoiceDraft.dirKey` in the
    /// decoder's `userInfo`, which the store sets.
    init(from decoder: any Decoder) throws {
        guard let id = decoder.userInfo[Self.idKey] as? UUID,
              let dir = decoder.userInfo[Self.dirKey] as? URL
        else {
            throw DecodingError.dataCorrupted(.init(codingPath: [], debugDescription: "no draft id"))
        }
        let values = try decoder.container(keyedBy: CodingKeys.self)
        self.init(id: id,
                  contact: try values.decode(String.self, forKey: .contact),
                  durationMs: try values.decode(UInt32.self, forKey: .durationMs),
                  file: VoiceDraftStore.recording(id, in: dir))
    }

    static let idKey = CodingUserInfoKey(rawValue: "barking.voiceDraft.id")!
    static let dirKey = CodingUserInfoKey(rawValue: "barking.voiceDraft.dir")!
}

/// The voice drafts on disk: `<dir>/<id>.m4a` and `<dir>/<id>.json`, one
/// draft per contact. Main actor use only, as its model.
final class VoiceDraftStore {
    private let dir: () throws -> URL

    init(dir: @escaping () throws -> URL = { try SharedPaths.voiceDrafts }) {
        self.dir = dir
    }

    /// Moves `recording` in as the contact's draft, replacing an older one
    /// unless its id is in `keeping` (a draft being sent, or one whose send
    /// failed and that has not come back yet).
    func save(recording: URL, contact: String, durationMs: UInt32,
              keeping: Set<UUID> = []) throws -> VoiceDraft {
        let folder = try dir()
        let older = drafts(in: folder).filter { $0.contact == contact && !keeping.contains($0.id) }
        let id = UUID()
        let made = VoiceDraft(id: id, contact: contact, durationMs: durationMs,
                              file: Self.recording(id, in: folder))
        try FileManager.default.moveItem(at: recording, to: made.file)
        do {
            try JSONEncoder().encode(made).write(to: Self.record(made.id, in: folder), options: .atomic)
        } catch {
            try? FileManager.default.removeItem(at: made.file)
            throw error
        }
        for old in older { remove(old.id, in: folder) }
        return made
    }

    /// The contact's draft, the newest when several were left, leaving out
    /// the ids in `excluding` (drafts being sent).
    func draft(for contact: String, excluding: Set<UUID> = []) -> VoiceDraft? {
        guard let folder = try? dir() else { return nil }
        return drafts(in: folder).first { $0.contact == contact && !excluding.contains($0.id) }
    }

    func remove(_ id: UUID) {
        guard let folder = try? dir() else { return }
        remove(id, in: folder)
    }

    /// Removes the drafts of contacts not in `contacts`, and every file that
    /// is not one half of a readable draft.
    func prune(keeping contacts: Set<String>) {
        guard let folder = try? dir(),
              let names = try? FileManager.default.contentsOfDirectory(atPath: folder.path)
        else { return }
        let kept = Set(drafts(in: folder).filter { contacts.contains($0.contact) }.map(\.id.uuidString))
        for name in names {
            let stem = (name as NSString).deletingPathExtension
            let ext = (name as NSString).pathExtension
            guard !(kept.contains(stem) && (ext == "m4a" || ext == "json")) else { continue }
            do {
                try FileManager.default.removeItem(at: folder.appending(path: name))
            } catch {
                Self.log.error("draft not pruned: \((error as NSError).code, privacy: .public)")
            }
        }
    }

    static func recording(_ id: UUID, in dir: URL) -> URL {
        dir.appending(path: "\(id.uuidString).m4a")
    }

    private static func record(_ id: UUID, in dir: URL) -> URL {
        dir.appending(path: "\(id.uuidString).json")
    }

    private func remove(_ id: UUID, in folder: URL) {
        for url in [Self.recording(id, in: folder), Self.record(id, in: folder)] {
            try? FileManager.default.removeItem(at: url)
        }
    }

    /// The readable drafts whose recording exists, newest first.
    private func drafts(in folder: URL) -> [VoiceDraft] {
        let keys: [URLResourceKey] = [.contentModificationDateKey]
        guard let urls = try? FileManager.default.contentsOfDirectory(
            at: folder, includingPropertiesForKeys: keys)
        else { return [] }
        var found: [(VoiceDraft, Date)] = []
        for url in urls where url.pathExtension == "json" {
            guard let id = UUID(uuidString: url.deletingPathExtension().lastPathComponent),
                  let data = try? Data(contentsOf: url)
            else { continue }
            let decoder = JSONDecoder()
            decoder.userInfo = [VoiceDraft.idKey: id, VoiceDraft.dirKey: folder]
            guard let draft = try? decoder.decode(VoiceDraft.self, from: data),
                  FileManager.default.fileExists(atPath: draft.file.path)
            else { continue }
            let date = (try? url.resourceValues(forKeys: Set(keys)).contentModificationDate) ?? .distantPast
            found.append((draft, date))
        }
        return found.sorted { $0.1 > $1.1 }.map(\.0)
    }

    private static let log = Logger(subsystem: "barking", category: "voice-drafts")
}
