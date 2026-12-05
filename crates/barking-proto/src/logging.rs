//! The log filter shared by the relay and the node: transport logs never
//! carry an address.
//!
//! - `quinn`, `quinn_proto`: `warn` and above, whose messages do not
//!   contain addresses (checked in the sources of quinn 0.11.12 and
//!   quinn-proto 0.11.19);
//! - `quinn_udp`: **off**, `log_sendmsg_error` writes the destination and
//!   source addresses there at `warn` level;
//! - `barking_proto`: `warn`; everything else off. Each binary adds its own
//!   target on top.

use tracing_subscriber::filter::{LevelFilter, Targets};

/// Everything off except the quinn and `barking_proto` warnings, with
/// `quinn_udp` explicitly off.
pub fn transport_log_filter() -> Targets {
    Targets::new()
        .with_default(LevelFilter::OFF)
        .with_target("barking_proto", LevelFilter::WARN)
        .with_target("quinn", LevelFilter::WARN)
        .with_target("quinn_proto", LevelFilter::WARN)
        .with_target("quinn_udp", LevelFilter::OFF)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quinn_udp_is_off_and_quinn_warns() {
        let f = transport_log_filter();
        assert!(!f.would_enable("quinn_udp", &tracing::Level::ERROR));
        assert!(!f.would_enable("quinn_udp::unix", &tracing::Level::ERROR));
        assert!(f.would_enable("quinn_proto::connection", &tracing::Level::WARN));
        assert!(!f.would_enable("quinn", &tracing::Level::INFO));
        assert!(!f.would_enable("rustls", &tracing::Level::ERROR));
    }
}
