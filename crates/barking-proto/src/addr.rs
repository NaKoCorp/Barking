//! Address forms shared by node records, the wake sender and the DHT.

use std::net::Ipv6Addr;

/// True if `ip` carries an IPv4 address: `::ffff:0:0/96` (mapped), `::/96`
/// (IPv4-compatible, obsolete, unspecified address included), `64:ff9b::/96`
/// (NAT64), `64:ff9b:1::/48` (local-use NAT64), `2002::/16` (6to4) and
/// `2001::/32` (Teredo). `::1` (loopback) is not one.
///
/// An IPv4 written so would count in an IPv6 block instead of its /24 and
/// would hide the IPv4 it reaches from the routable filter.
pub fn embeds_ipv4(ip: &Ipv6Addr) -> bool {
    let s = ip.segments();
    let low_zero = s[..5] == [0; 5];
    // ::ffff:0:0/96 and ::/96 (not ::1).
    (low_zero && (s[5] == 0xffff || (s[5] == 0 && !ip.is_loopback())))
        // 64:ff9b::/96 and 64:ff9b:1::/48.
        || (s[0] == 0x64 && s[1] == 0xff9b && (s[2..6] == [0; 4] || s[2] == 1))
        // 2002::/16 and 2001::/32.
        || s[0] == 0x2002
        || (s[0] == 0x2001 && s[1] == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(s: &str) -> bool {
        embeds_ipv4(&s.parse().unwrap())
    }

    #[test]
    fn recognises_every_embedding_form() {
        for a in [
            "::ffff:10.0.0.1",
            "::10.0.0.1",
            "::",
            "64:ff9b::a00:1",
            "64:ff9b:1::1",
            "64:ff9b:1:ffff::1",
            "2002:a00:1::1",
            "2001:0:a00:1::1",
        ] {
            assert!(e(a), "{a}");
        }
        for a in [
            "::1",
            "2001:db8::1",
            "2001:1::1",
            "2606:4700::1",
            "64:ff9b:2::1",
            "64:ff9a::1",
            "2003::1",
        ] {
            assert!(!e(a), "{a}");
        }
    }
}
