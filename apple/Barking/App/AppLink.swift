import Foundation

/// The universal links of the app: `https://www.nakocorp.com/card/#<card>`
/// and `https://www.nakocorp.com/node/#<id>@<ip:port>`, the web form of
/// `barking://card#…` and `barking://node#…`. With the app installed, iOS
/// opens it for them (the Associated Domains entitlement and the site's
/// `.well-known/apple-app-site-association`); without it, the site's page
/// offers the `barking://` link. The card or relay stays in the fragment,
/// which a browser never sends to the server.
enum AppLink {
    static let site = "https://www.nakocorp.com"

    /// The link shared for a card.
    static func card(_ text: String) -> URL? {
        URL(string: "\(site)/card/#\(text)")
    }

    /// The link shared for a relay. Its QR code keeps `barking://node#…`
    /// (`NetworkModel.relayLink`), which every build of the app scans.
    static func relay(id: String, addr: String) -> URL? {
        URL(string: "\(site)/node/#\(id)@\(addr)")
    }

    /// A universal link rewritten as its `barking://` form, which the parsers
    /// read; any other string is returned as it is.
    static func appScheme(_ s: String) -> String {
        for kind in ["card", "node"] {
            for path in ["/\(kind)/#", "/\(kind)#"] where s.hasPrefix(site + path) {
                return "barking://\(kind)#" + s.dropFirst(site.count + path.count)
            }
        }
        return s
    }
}
