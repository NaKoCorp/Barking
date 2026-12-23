//! Signed formats of a hosted machine: what its agent signs and a server verifies.
//!
//! The crate holds data and signatures only: no network, no storage.

use std::fmt;
use std::net::IpAddr;

use data_encoding::BASE64URL_NOPAD;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};

/// Version of [`Report`].
pub const REPORT_VERSION: u8 = 1;
/// Version of [`Inventory`].
pub const INVENTORY_VERSION: u8 = 1;
/// Request header naming the machine.
pub const MACHINE_HEADER: &str = "barking-machine";
/// Request header carrying the base64url signature of the body.
pub const SIGNATURE_HEADER: &str = "barking-signature";

/// Why a signature was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The signature is not base64url of 64 bytes.
    #[error("malformed signature")]
    Malformed,
    /// The signature does not match the kind, machine and body.
    #[error("signature does not verify")]
    Invalid,
}

/// One minute of a machine. Every field is public: docs/en/server/machine.md lists them.
///
/// Parsing does not judge values (version, percentages): the receiver must.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    /// [`REPORT_VERSION`].
    pub version: u8,
    /// Unix seconds.
    pub sent_at: i64,
    /// 0..=100, over the last minute.
    pub cpu_percent: u8,
    pub memory_percent: u8,
    /// Rounded up.
    pub disk_percent: u8,
    /// Since the previous report.
    pub received_bytes: u64,
    pub sent_bytes: u64,
    pub uptime_secs: u64,
    pub system: System,
    pub services: Services,
    pub checks: Checks,
}

/// The operating system.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct System {
    /// For example "13.6".
    pub debian: String,
    pub security_updates: u32,
    /// When the count last left zero. Always present, `null` when it never left zero.
    #[serde(deserialize_with = "Option::deserialize")]
    pub security_updates_since: Option<i64>,
    pub restart_needed: bool,
}

/// The programs of the machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Services {
    /// Version of the Barking release.
    pub barking: String,
    /// Version of the agent.
    pub agent: String,
    pub node: Service,
    pub gate: Service,
}

/// One service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Service {
    pub running: bool,
    pub restarts: u32,
    /// Restarts in the last 10 minutes.
    pub recent_restarts: u32,
}

/// The machine's own checks of its lock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checks {
    pub no_ssh_server: Check,
    pub no_open_account: Check,
    pub ports_as_expected: Check,
    pub files_unchanged: Check,
    /// Always present, `null` when unknown.
    #[serde(deserialize_with = "Option::deserialize")]
    pub gate_seed_days: Option<u32>,
}

/// The result of one check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Check {
    Ok,
    Alert,
}

/// Once a day and when it changes, to the API only.
///
/// Parsing does not judge values (version, sizes): the receiver must.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inventory {
    /// [`INVENTORY_VERSION`].
    pub version: u8,
    pub sent_at: i64,
    pub running_kernel: String,
    pub packages: Vec<Package>,
}

/// One installed package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub source: String,
    pub source_version: String,
}

/// A machine's request to be known, signed with its own key.
///
/// Parsing does not judge values (number of addresses, key, version strings): the receiver must.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Enrolment {
    /// The one-use token; never shown by `Debug`.
    pub token: String,
    /// Base64url, no padding.
    pub public_key: String,
    pub node_id: String,
    pub gate_id: String,
    /// One or two public addresses; never in a report.
    pub addresses: Vec<IpAddr>,
    pub barking: String,
    pub agent: String,
}

impl fmt::Debug for Enrolment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Enrolment")
            .field("token", &"<redacted>")
            .field("public_key", &self.public_key)
            .field("node_id", &self.node_id)
            .field("gate_id", &self.gate_id)
            .field("addresses", &self.addresses)
            .field("barking", &self.barking)
            .field("agent", &self.agent)
            .finish()
    }
}

/// The answer to an enrolment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Enrolled {
    /// The machine's identifier.
    pub machine: String,
}

/// What a signature covers, so that one cannot stand for another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Enrolment,
    Report,
    Inventory,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Enrolment => "enrolment",
            Kind::Report => "report",
            Kind::Inventory => "inventory",
        }
    }
}

// "barking-machine/<kind>/1", 0, machine, 0, body.
fn signed_bytes(kind: Kind, machine: &str, body: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(32 + machine.len() + body.len());
    m.extend_from_slice(b"barking-machine/");
    m.extend_from_slice(kind.name().as_bytes());
    m.extend_from_slice(b"/1\0");
    m.extend_from_slice(machine.as_bytes());
    m.push(0);
    m.extend_from_slice(body);
    m
}

/// Signs `body` as sent; `machine` is empty for an enrolment. Base64url.
///
/// `machine` must not contain a zero byte, which separates the signed fields:
/// [`verify`] refuses such a machine with [`Error::Invalid`], whatever the signature.
pub fn sign(kind: Kind, machine: &str, body: &[u8], key: &SigningKey) -> String {
    let sig = key.sign(&signed_bytes(kind, machine, body));
    BASE64URL_NOPAD.encode(&sig.to_bytes())
}

/// Checks a signature made by [`sign`] (strict verification).
pub fn verify(
    kind: Kind,
    machine: &str,
    body: &[u8],
    signature: &str,
    key: &VerifyingKey,
) -> Result<(), Error> {
    if machine.contains('\0') {
        return Err(Error::Invalid);
    }
    let raw = BASE64URL_NOPAD
        .decode(signature.as_bytes())
        .map_err(|_| Error::Malformed)?;
    let sig = Signature::from_slice(&raw).map_err(|_| Error::Malformed)?;
    key.verify_strict(&signed_bytes(kind, machine, body), &sig)
        .map_err(|_| Error::Invalid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;

    fn sample() -> Report {
        Report {
            version: REPORT_VERSION,
            sent_at: 1_800_000_000,
            cpu_percent: 12,
            memory_percent: 40,
            disk_percent: 55,
            received_bytes: 1000,
            sent_bytes: 2000,
            uptime_secs: 86_400,
            system: System {
                debian: "13.6".into(),
                security_updates: 2,
                security_updates_since: Some(1_799_000_000),
                restart_needed: false,
            },
            services: Services {
                barking: "0.18.0".into(),
                agent: "0.18.0".into(),
                node: Service {
                    running: true,
                    restarts: 1,
                    recent_restarts: 0,
                },
                gate: Service {
                    running: true,
                    restarts: 0,
                    recent_restarts: 0,
                },
            },
            checks: Checks {
                no_ssh_server: Check::Ok,
                no_open_account: Check::Ok,
                ports_as_expected: Check::Alert,
                files_unchanged: Check::Ok,
                gate_seed_days: Some(30),
            },
        }
    }

    fn key() -> SigningKey {
        SigningKey::from_bytes(&[7; 32])
    }

    #[test]
    fn a_signed_report_verifies() {
        let body = serde_json::to_vec(&sample()).unwrap();
        let sig = sign(Kind::Report, "m1", &body, &key());
        assert_eq!(
            verify(Kind::Report, "m1", &body, &sig, &key().verifying_key()),
            Ok(())
        );
    }

    #[test]
    fn a_changed_body_machine_or_kind_does_not() {
        let body = serde_json::to_vec(&sample()).unwrap();
        let vk = key().verifying_key();
        let sig = sign(Kind::Report, "m1", &body, &key());
        let mut other = body.clone();
        other[0] ^= 1;
        assert!(verify(Kind::Report, "m1", &other, &sig, &vk).is_err());
        assert!(verify(Kind::Report, "m2", &body, &sig, &vk).is_err());
        assert!(verify(Kind::Inventory, "m1", &body, &sig, &vk).is_err());
        assert!(verify(Kind::Report, "m1", &body, "not a signature!", &vk).is_err());
    }

    #[test]
    fn an_unknown_field_is_refused() {
        let mut v = serde_json::to_value(sample()).unwrap();
        v["hostname"] = "x".into();
        assert!(serde_json::from_value::<Report>(v).is_err());
        let mut v = serde_json::to_value(sample()).unwrap();
        v["system"]["hostname"] = "x".into();
        assert!(serde_json::from_value::<Report>(v).is_err());
    }

    fn paths(prefix: &str, v: &serde_json::Value, out: &mut Vec<String>) {
        match v {
            serde_json::Value::Object(m) => {
                for (k, v) in m {
                    paths(&format!("{prefix}{k}."), v, out);
                }
            }
            _ => out.push(prefix.trim_end_matches('.').to_string()),
        }
    }

    #[test]
    fn the_report_has_these_fields_and_no_other() {
        let mut out = vec![];
        paths("", &serde_json::to_value(sample()).unwrap(), &mut out);
        out.sort();
        assert_eq!(
            out,
            [
                "checks.files_unchanged",
                "checks.gate_seed_days",
                "checks.no_open_account",
                "checks.no_ssh_server",
                "checks.ports_as_expected",
                "cpu_percent",
                "disk_percent",
                "memory_percent",
                "received_bytes",
                "sent_at",
                "sent_bytes",
                "services.agent",
                "services.barking",
                "services.gate.recent_restarts",
                "services.gate.restarts",
                "services.gate.running",
                "services.node.recent_restarts",
                "services.node.restarts",
                "services.node.running",
                "system.debian",
                "system.restart_needed",
                "system.security_updates",
                "system.security_updates_since",
                "uptime_secs",
                "version",
            ]
        );
    }

    fn inventory() -> Inventory {
        Inventory {
            version: INVENTORY_VERSION,
            sent_at: 1_800_000_000,
            running_kernel: "6.12.57".into(),
            packages: vec![Package {
                name: "libssl3".into(),
                version: "3.5.1-1".into(),
                source: "openssl".into(),
                source_version: "3.5.1-1".into(),
            }],
        }
    }

    fn enrolment() -> Enrolment {
        Enrolment {
            token: "secret-token".into(),
            public_key: "AAAA".into(),
            node_id: "n".into(),
            gate_id: "g".into(),
            addresses: vec!["192.0.2.1".parse().unwrap(), "2001:db8::1".parse().unwrap()],
            barking: "0.18.0".into(),
            agent: "0.18.0".into(),
        }
    }

    #[test]
    fn the_whole_wire_format_is_pinned() {
        assert_eq!(
            serde_json::to_string(&sample()).unwrap(),
            concat!(
                r#"{"version":1,"sent_at":1800000000,"cpu_percent":12,"memory_percent":40,"#,
                r#""disk_percent":55,"received_bytes":1000,"sent_bytes":2000,"uptime_secs":86400,"#,
                r#""system":{"debian":"13.6","security_updates":2,"security_updates_since":1799000000,"#,
                r#""restart_needed":false},"#,
                r#""services":{"barking":"0.18.0","agent":"0.18.0","#,
                r#""node":{"running":true,"restarts":1,"recent_restarts":0},"#,
                r#""gate":{"running":true,"restarts":0,"recent_restarts":0}},"#,
                r#""checks":{"no_ssh_server":"ok","no_open_account":"ok","#,
                r#""ports_as_expected":"alert","files_unchanged":"ok","gate_seed_days":30}}"#,
            )
        );
        // What is not known is `null`, never left out.
        let mut unknown = sample();
        unknown.system.security_updates_since = None;
        unknown.checks.gate_seed_days = None;
        assert_eq!(
            serde_json::to_string(&unknown).unwrap(),
            concat!(
                r#"{"version":1,"sent_at":1800000000,"cpu_percent":12,"memory_percent":40,"#,
                r#""disk_percent":55,"received_bytes":1000,"sent_bytes":2000,"uptime_secs":86400,"#,
                r#""system":{"debian":"13.6","security_updates":2,"security_updates_since":null,"#,
                r#""restart_needed":false},"#,
                r#""services":{"barking":"0.18.0","agent":"0.18.0","#,
                r#""node":{"running":true,"restarts":1,"recent_restarts":0},"#,
                r#""gate":{"running":true,"restarts":0,"recent_restarts":0}},"#,
                r#""checks":{"no_ssh_server":"ok","no_open_account":"ok","#,
                r#""ports_as_expected":"alert","files_unchanged":"ok","gate_seed_days":null}}"#,
            )
        );
        assert_eq!(
            serde_json::to_string(&inventory()).unwrap(),
            concat!(
                r#"{"version":1,"sent_at":1800000000,"running_kernel":"6.12.57","packages":["#,
                r#"{"name":"libssl3","version":"3.5.1-1","source":"openssl","source_version":"3.5.1-1"}]}"#,
            )
        );
        assert_eq!(
            serde_json::to_string(&enrolment()).unwrap(),
            concat!(
                r#"{"token":"secret-token","public_key":"AAAA","node_id":"n","gate_id":"g","#,
                r#""addresses":["192.0.2.1","2001:db8::1"],"barking":"0.18.0","agent":"0.18.0"}"#,
            )
        );
        assert_eq!(
            serde_json::to_string(&Enrolled {
                machine: "m1".into()
            })
            .unwrap(),
            r#"{"machine":"m1"}"#
        );
    }

    #[test]
    fn a_known_message_of_each_kind_keeps_its_signature() {
        let report = serde_json::to_vec(&sample()).unwrap();
        let inv = serde_json::to_vec(&inventory()).unwrap();
        let enrol = serde_json::to_vec(&enrolment()).unwrap();
        assert_eq!(
            sign(Kind::Report, "m1", &report, &key()),
            "lCk_ERZk1G66d1vDAMPSFVm4CJUtPk5AI7i5VIohIsyYftgkBaZKJ84y5Eb5OfdNFSF04y-Bmc81kJwTW0QMBQ"
        );
        assert_eq!(
            sign(Kind::Inventory, "m1", &inv, &key()),
            "H1u5-Fe6F4PVkQZ9BePOJyZhstOcScIoV-4jhq92CKjYFuSC_cOI5eGaXULDKEWLzK0R6jkdpxYzMGCFixHUCg"
        );
        assert_eq!(
            sign(Kind::Enrolment, "", &enrol, &key()),
            "Z0EJFQr0rqCjamhZ_4CdV9Upk650Az9y2zyl7T0hmBf32j7OkhLOcIoVHI3kX8yLlvTktl90JDWrC8QH1UvcDg"
        );
    }

    #[test]
    fn the_enrolment_token_does_not_leak_through_debug() {
        assert!(!format!("{:?}", enrolment()).contains("secret-token"));
    }

    // Adds an unknown field to the object at each pointer and expects a refusal.
    fn refuses_extra_field_at<T: serde::de::DeserializeOwned + std::fmt::Debug>(
        value: &impl Serialize,
        pointers: &[&str],
    ) {
        let base = serde_json::to_value(value).unwrap();
        serde_json::from_value::<T>(base.clone()).expect("the base value parses");
        for p in pointers {
            let mut v = base.clone();
            v.pointer_mut(p)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .insert("x".into(), 1.into());
            assert!(serde_json::from_value::<T>(v).is_err(), "accepted at {p:?}");
        }
    }

    #[test]
    fn an_unknown_field_is_refused_at_every_level_of_every_message() {
        refuses_extra_field_at::<Report>(
            &sample(),
            &[
                "",
                "/system",
                "/services",
                "/services/node",
                "/services/gate",
                "/checks",
            ],
        );
        refuses_extra_field_at::<Inventory>(&inventory(), &["", "/packages/0"]);
        refuses_extra_field_at::<Enrolment>(&enrolment(), &[""]);
        refuses_extra_field_at::<Enrolled>(
            &Enrolled {
                machine: "m".into(),
            },
            &[""],
        );
    }

    #[test]
    fn an_absent_optional_field_is_refused_but_null_is_accepted() {
        for p in ["/system/security_updates_since", "/checks/gate_seed_days"] {
            let mut v = serde_json::to_value(sample()).unwrap();
            let (parent, field) = p.rsplit_once('/').unwrap();
            let obj = v.pointer_mut(parent).unwrap().as_object_mut().unwrap();
            obj.insert(field.into(), serde_json::Value::Null);
            assert!(
                serde_json::from_value::<Report>(v.clone()).is_ok(),
                "null at {p}"
            );
            v.pointer_mut(parent)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove(field);
            assert!(
                serde_json::from_value::<Report>(v).is_err(),
                "absent at {p}"
            );
        }
    }

    #[test]
    fn a_machine_containing_a_zero_byte_never_verifies() {
        let vk = key().verifying_key();
        // Without the rule, ("a\0b", body) and ("a", "b\0" + body) sign the same bytes.
        let sig = sign(Kind::Report, "a\0b", b"x", &key());
        assert_eq!(
            verify(Kind::Report, "a\0b", b"x", &sig, &vk),
            Err(Error::Invalid)
        );
        let sig = sign(Kind::Report, "a", b"b\0x", &key());
        assert_eq!(sig, sign(Kind::Report, "a\0b", b"x", &key()));
        assert_eq!(verify(Kind::Report, "a", b"b\0x", &sig, &vk), Ok(()));
        assert_eq!(
            verify(Kind::Report, "a\0b", b"x", &sig, &vk),
            Err(Error::Invalid)
        );
    }
}
