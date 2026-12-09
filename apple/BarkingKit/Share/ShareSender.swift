import Foundation
import os

/// The core calls the share extension makes: the app's `DeviceHandle`
/// refines it, so the FFI `Device` and the test fakes conform.
public protocol ShareDevice: AnyObject, Sendable {
    func queueAttachments(contacts: [String], items: [QueuedInput], caption: String) throws -> [Int64]
    func sendText(contact: String, text: String, replyTo: Int64?, ttlSecs: UInt32?) throws
    func quickSync(deadlineMs: UInt64) throws -> SyncSummary
    func shareTargets() throws -> [ShareTarget]
}

public enum ShareOutcome: Sendable, Equatable {
    case sent
}

public enum ShareSendError: Error, Sendable, Equatable {
    /// The core's lock was not obtained in time ("Barking est occupé").
    /// `sent`: the contacts the text already went to, in order; the sheet
    /// drops them from its choice, so a retry never sends twice. Queued
    /// items go in one transaction: nothing was queued, the staged files
    /// are where they were.
    case busy(sent: [String])
    /// No identity to send from (none, not readable before the first
    /// unlock, a wipe under way), or nothing ready to send.
    case notReady
    /// Any other failure of the core; `sent` as for `busy`.
    case failed(sent: [String])
}

/// The share extension's send (spec partie G, ruling "opening the core in
/// the extension"): the staged items are queued with the text as their
/// caption, or, without items, the text goes to each contact (one call and
/// one lock each), then a quick sync of `Budget.shareSyncMs`, whose failure
/// is ignored: the app sends at its next sync. Queued items get none: the
/// app prepares them first, so the sync would have nothing of them to
/// send. Never prepares, uploads, sweeps or runs a full sync. The device
/// calls block (the lock wait), so they run off the caller's thread.
public struct ShareSender: Sendable {
    private static let log = Logger(subsystem: "barking", category: "share-send")

    private let open: @Sendable () throws -> (any ShareDevice)?

    /// `open`: the device to send from, nil without one. The default opens
    /// the existing identity with the attachment directory (the core moves
    /// the staged files into it), waiting `Budget.shareLockMs` for the lock.
    public init(open: @escaping @Sendable () throws -> (any ShareDevice)? = ShareSender.openDevice) {
        self.open = open
    }

    /// Like the notification extension: no content while a wipe is under
    /// way or the database is gone. Unlike it, with the attachment
    /// directory, which `queueAttachments` moves the files into.
    public static func openDevice() throws -> (any ShareDevice)? {
        guard Wipe.allowsContent() else { return nil }
        return try DeviceFactory.openExisting(lockTimeoutMs: Budget.shareLockMs, attachments: true)
    }

    /// Sends `items` (all `.ready`) with `text` as their caption, or `text`
    /// alone, to `contacts`.
    public func send(items: [SharedItem], text: String, to contacts: [String]) async throws -> ShareOutcome {
        let opener = open
        return try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<ShareOutcome, Error>) in
            DispatchQueue.global(qos: .userInitiated).async {
                continuation.resume(with: Result {
                    try Self.run(open: opener, items: items, text: text, contacts: contacts)
                })
            }
        }
    }

    private static func run(open: () throws -> (any ShareDevice)?, items: [SharedItem], text: String,
                            contacts: [String]) throws -> ShareOutcome {
        let inputs = try queuedInputs(items)
        guard !contacts.isEmpty, !inputs.isEmpty || !text.isEmpty else { throw ShareSendError.notReady }

        let device: any ShareDevice
        do {
            guard let opened = try open() else { throw ShareSendError.notReady }
            device = opened
        } catch let error as ShareSendError {
            throw error
        } catch BarkingError.Locked {
            throw ShareSendError.busy(sent: [])
        } catch {
            log.error("share open failed: \((error as NSError).code, privacy: .public)")
            throw ShareSendError.notReady
        }

        var sent: [String] = []
        do {
            if inputs.isEmpty {
                for contact in contacts {
                    try device.sendText(contact: contact, text: text, replyTo: nil, ttlSecs: nil)
                    sent.append(contact)
                }
            } else {
                _ = try device.queueAttachments(contacts: contacts, items: inputs, caption: text)
            }
        } catch BarkingError.Locked {
            throw ShareSendError.busy(sent: sent)
        } catch {
            log.error("share send failed: \((error as NSError).code, privacy: .public)")
            throw ShareSendError.failed(sent: sent)
        }

        guard inputs.isEmpty else { return .sent }
        do {
            _ = try device.quickSync(deadlineMs: Budget.shareSyncMs)
        } catch {
            log.info("share quick sync failed: \((error as NSError).code, privacy: .public)")
        }
        return .sent
    }

    /// What `queueAttachments` takes; `notReady` when an item is still
    /// copying or failed.
    private static func queuedInputs(_ items: [SharedItem]) throws -> [QueuedInput] {
        try items.map { item in
            guard case let .ready(url, _) = item.state else { throw ShareSendError.notReady }
            let (width, height) = item.queuedSize
            return QueuedInput(path: url.path, kind: item.kind, fileName: item.fileName, mime: item.mime,
                               width: width, height: height)
        }
    }
}
