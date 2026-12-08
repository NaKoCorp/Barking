import BarkingKit
import SwiftUI

/// The confirmation before deleting one message (spec Lot M §7.4): which
/// case, from the delivery shown, and its texts. Always a
/// `confirmationDialog` whose cancel button is "Keep".
enum DeleteConfirmation: Equatable {
    case pending, onNetwork, received, notDelivered
    /// Left for `left` of the contact's `total` devices, still here for the others.
    case mixed(left: Int, total: Int)
    /// A received message.
    case receivedMessage
    /// A message I sent from another of my devices: no delivery here, so
    /// nothing is said about the contact.
    case sentElsewhere

    /// §7.4 "Choix du cas": Pending if nothing left and something waits
    /// here; Mixed if some left and some wait; otherwise the combined state.
    /// `awaitsUpload`: my album not sent yet (`Item.awaitsUpload`). It has
    /// no delivery until the core seals it, and is still on this iPhone
    /// alone: pending, not sent from another of my devices.
    init(outgoing: Bool, delivery: Delivery?, awaitsUpload: Bool = false) {
        guard outgoing else {
            self = .receivedMessage
            return
        }
        guard let d = delivery else {
            self = awaitsUpload ? .pending : .sentElsewhere
            return
        }
        // A pending packet whose deposit was tried may be on a node (§14.1):
        // it counts as left, and only the untried rest can be cancelled.
        let mayHaveLeft = d.devicesLeft + d.devicesTried
        let cancellable = d.devicesPending > d.devicesTried ? d.devicesPending - d.devicesTried : 0
        if d.devicesPending > 0 && mayHaveLeft == 0 {
            self = .pending
        } else if d.devicesPending > 0 && cancellable == 0 {
            self = .onNetwork
        } else if d.devicesPending > 0 {
            self = .mixed(left: Int(mayHaveLeft), total: Int(d.devices))
        } else {
            switch d.state {
            case .pending: self = .pending
            // A rescued message left too: it is never said not to arrive.
            case .onNetwork, .rescued: self = .onNetwork
            case .received: self = .received
            case .notDelivered: self = .notDelivered
            }
        }
    }

    /// The case for a row of the conversation.
    init(_ item: ConversationModel.Item) {
        self.init(outgoing: item.outgoing, delivery: item.delivery, awaitsUpload: item.awaitsUpload)
    }

    /// `otherDevices`: how many of my other devices are linked. The deletion
    /// goes to all of them, so the title says "all your devices" (spec
    /// "Suppression sur tous mes appareils"); alone, it says "this iPhone".
    func title(otherDevices: Int, bundle: Bundle = .main, locale: Locale = .current) -> String {
        let all = otherDevices > 0
        switch self {
        case .pending, .notDelivered:
            return String(localized: "Delete this message?", bundle: bundle, locale: locale)
        case .onNetwork, .received, .mixed:
            return all
                ? String(localized: "Delete from all your devices?", bundle: bundle, locale: locale)
                : String(localized: "Delete from this iPhone?", bundle: bundle, locale: locale)
        case .receivedMessage, .sentElsewhere:
            return all
                ? String(localized: "Delete this message from all your devices?", bundle: bundle, locale: locale)
                : String(localized: "Delete this message from this iPhone?", bundle: bundle, locale: locale)
        }
    }

    /// `name`: the contact's alias, otherwise display name.
    func message(name: String, bundle: Bundle = .main, locale: Locale = .current) -> String {
        switch self {
        case .pending:
            String(localized: "It hasn’t left this iPhone. \(name) won’t receive it.", bundle: bundle, locale: locale)
        case .onNetwork:
            String(localized: "It’s already on the network: \(name) will still receive it.", bundle: bundle, locale: locale)
        case .received:
            String(localized: "\(name) already received it and keeps it.", bundle: bundle, locale: locale)
        case .notDelivered:
            String(localized: "No device of theirs ever received it.", bundle: bundle, locale: locale)
        case .mixed(let left, let total):
            String(localized: "It already left for \(left) of \(name)’s \(total) devices: that one keeps it. The rest is cancelled.",
                   bundle: bundle, locale: locale)
        case .receivedMessage, .sentElsewhere:
            String(localized: "\(name) keeps their copy.", bundle: bundle, locale: locale)
        }
    }

    var button: LocalizedStringKey {
        switch self {
        case .pending: "Delete and cancel"
        case .mixed: "Delete and cancel the rest"
        case .onNetwork, .received, .notDelivered, .receivedMessage, .sentElsewhere: "Delete"
        }
    }
}
