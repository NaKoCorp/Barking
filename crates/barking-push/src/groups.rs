//! Peer groups of the relay (spec B1): each resource is counted per IPv4
//! address and per IPv4 /24, per IPv6 /64, /56 and /48, and per calling
//! node. A peer is in every group that applies to it, and the tightest one
//! decides.

use std::net::{IpAddr, Ipv4Addr};

use barking_proto::NodeId;

/// One group a peer is counted in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Group {
    /// An IPv4 address (IPv4-mapped IPv6 unwrapped).
    V4(Ipv4Addr),
    /// An IPv4 /24: its first three bytes.
    V4Net24([u8; 3]),
    /// An IPv6 /64, /56 and /48: their leading bytes.
    V6Net64([u8; 8]),
    V6Net56([u8; 7]),
    V6Net48([u8; 6]),
    /// The node of the connection's client certificate.
    Node(NodeId),
}

/// Every group of a peer at `ip`, connected as `node` if it presented a
/// node certificate: finest address group first, the node last.
pub fn groups(ip: IpAddr, node: Option<NodeId>) -> Vec<Group> {
    let mut out = Vec::with_capacity(4);
    match ip.to_canonical() {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            out.push(Group::V4(v4));
            out.push(Group::V4Net24([o[0], o[1], o[2]]));
        }
        IpAddr::V6(v6) => {
            let o = v6.octets();
            out.push(Group::V6Net64(prefix(&o)));
            out.push(Group::V6Net56(prefix(&o)));
            out.push(Group::V6Net48(prefix(&o)));
        }
    }
    out.extend(node.map(Group::Node));
    out
}

/// The first `N` bytes of an IPv6 address.
fn prefix<const N: usize>(o: &[u8; 16]) -> [u8; N] {
    std::array::from_fn(|i| o[i])
}

#[cfg(test)]
mod tests {
    use std::net::Ipv6Addr;

    use super::*;

    #[test]
    fn ipv4_by_address_and_24() {
        let ip = IpAddr::from([192, 0, 2, 7]);
        assert_eq!(
            groups(ip, None),
            vec![
                Group::V4(Ipv4Addr::new(192, 0, 2, 7)),
                Group::V4Net24([192, 0, 2])
            ]
        );
        // IPv4-mapped IPv6 is the same peer.
        let mapped = IpAddr::V6(Ipv4Addr::new(192, 0, 2, 7).to_ipv6_mapped());
        assert_eq!(groups(mapped, None), groups(ip, None));
    }

    #[test]
    fn ipv6_by_64_56_48_and_node() {
        let ip = IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 1, 0x2345, 6, 7, 8, 9));
        let node = NodeId([3; 32]);
        assert_eq!(
            groups(ip, Some(node)),
            vec![
                Group::V6Net64([0x20, 0x01, 0x0d, 0xb8, 0, 1, 0x23, 0x45]),
                Group::V6Net56([0x20, 0x01, 0x0d, 0xb8, 0, 1, 0x23]),
                Group::V6Net48([0x20, 0x01, 0x0d, 0xb8, 0, 1]),
                Group::Node(node),
            ]
        );
    }
}
