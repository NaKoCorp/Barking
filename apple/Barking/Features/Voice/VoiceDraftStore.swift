import BarkingKit
import Foundation
import Observation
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
/// draft per contact. One for the whole app (final review I1), made beside
/// the sender and the player: every conversation's recorder shares what is
/// being sent and what was refused, so a conversation opened again while a
/// long voice prepares neither shows that draft again (a second send) nor
/// replaces it.
@MainActor
@Observable
final class VoiceDraftStore {
    @ObservationIgnored private let dir: () throws -> URL
    /// Drafts whose send has not returned: never shown again nor replaced
    /// meanwhile, by any conversation.
    @ObservationIgnored private(set) var sending: Set<UUID> = []
    /// Drafts whose send was refused while another recording or draft was
    /// on screen: kept on disk, not replaced, until they come back.
    @ObservationIgnored private(set) var refused: Set<UUID> = []
    /// Counts the refused sends: the screen on show brings its draft back.
    private(set) var refusals = 0

    init(dir: @escaping () throws -> URL = { try SharedPaths.voiceDrafts }) {
        self.dir = dir
    }

    /// `draft` was handed to a send.
    func sendBegan(_ draft: VoiceDraft) {
        sending.insert(draft.id)
    }

    /// The send of `draft` returned: sent, its files go; refused, it is
    /// kept until a screen brings it back.
    func sendEnded(_ draft: VoiceDraft, sent: Bool) {
        sending.remove(draft.id)
        if sent {
            remove(draft.id)
        } else {
            refused.insert(draft.id)
            refusals += 1
        }
    }

    /// The contact's draft back in review: shown, so no longer held aside.
    func restore(for contact: String) -> VoiceDraft? {
        guard let draft = draft(for: contact) else { return nil }
        refused.remove(draft.id)
        return draft
    }

    /// Moves `recording` in as the contact's draft, replacing an older one
    /// unless it is being sent, was refused, or its id is in `keeping`.
    func save(recording: URL, contact: String, durationMs: UInt32,
              keeping: Set<UUID> = []) throws -> VoiceDraft {
        let folder = try dir()
        let held = keeping.union(sending).union(refused)
        let older = drafts(in: folder).filter { $0.contact == contact && !held.contains($0.id) }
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
    /// the drafts being sent and the ids in `excluding`.
    func draft(for contact: String, excluding: Set<UUID> = []) -> VoiceDraft? {
        guard let folder = try? dir() else { return nil }
        let hidden = excluding.union(sending)
        return drafts(in: folder).first { $0.contact == contact && !hidden.contains($0.id) }
    }

    func remove(_ id: UUID) {
        guard let folder = try? dir() else { return }
        remove(id, in: folder)
    }

    /// No voice draft outlives its contact (plan Decisions "drafts"): those
    /// of contacts no longer listed go. Nothing goes when the list cannot
    /// be read.
    func prune(using core: CoreService) async {
        guard let contacts = try? await core.contacts() else { return }
        prune(keeping: Set(contacts.map(\.fingerprint)))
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

    nonisolated static func recording(_ id: UUID, in dir: URL) -> URL {
        dir.appending(path: "\(id.uuidString).m4a")
    }

    nonisolated private static func record(_ id: UUID, in dir: URL) -> URL {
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
