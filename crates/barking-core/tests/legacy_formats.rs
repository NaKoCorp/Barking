//! Containers of `PrekeyBundle` keep their serialized form: bytes encoded by
//! the code of commit 1367dd8 (before versioned bundles) still decode to
//! the same values. The `.hex` files in `tests/data/legacy-1367dd8` were
//! produced at that commit from the fixture below (seed 10).

use barking_core::contact::{ContactAvatar, ContactCard};
use barking_core::core::ContactsBackup;
use barking_core::envelope::SyncOp;
use barking_core::handshake::{PrekeyBundle, PrekeySecrets, VersionedBundle};
use barking_core::identity::{
    DeviceCertificate, DeviceId, DeviceKeys, DeviceList, Fingerprint, RescueCert, RescueKeys,
    RootIdentity,
};
use barking_core::store::ContactClock;
use rand::SeedableRng;
use rand::rngs::StdRng;

struct Fixture {
    root: RootIdentity,
    bundle: PrekeyBundle,
    list: DeviceList,
}

fn fixture() -> Fixture {
    let mut rng = StdRng::seed_from_u64(10);
    let (root, _) = RootIdentity::generate(&mut rng);
    let dev = DeviceKeys::generate(&mut rng);
    let secrets = PrekeySecrets::generate(&mut rng, 2);
    let cert = DeviceCertificate::issue(&root, &dev, "tel", 1).unwrap();
    let list = DeviceList::sign(&root, 1, vec![cert]).unwrap();
    let bundle = secrets.bundle(&dev, false);
    Fixture { root, bundle, list }
}

fn legacy(hex: &str) -> Vec<u8> {
    data_encoding::HEXLOWER
        .decode(hex.trim().as_bytes())
        .unwrap()
}

#[test]
fn rescue_cert_decodes_from_main_bytes() {
    let f = fixture();
    let bytes = legacy(include_str!("data/legacy-1367dd8/rescue-cert.hex"));
    let cert: RescueCert = postcard::from_bytes(&bytes).unwrap();
    let expected = RescueKeys::from_seed(&[7u8; 32]).unwrap().cert(&f.root);
    assert_eq!(cert, expected);
    cert.verify(&f.root.public()).unwrap();
    assert_eq!(postcard::to_allocvec(&cert).unwrap(), bytes);
}

#[test]
fn linked_bundles_decode_from_main_bytes() {
    let f = fixture();
    let bytes = legacy(include_str!("data/legacy-1367dd8/linked-bundles.hex"));
    let linked: Vec<PrekeyBundle> = postcard::from_bytes(&bytes).unwrap();
    assert_eq!(linked, vec![f.bundle.clone()]);
    linked[0].verify().unwrap();
    assert_eq!(postcard::to_allocvec(&linked).unwrap(), bytes);
}

#[test]
fn contacts_backup_decodes_from_main_bytes() {
    let f = fixture();
    let bytes = legacy(include_str!("data/legacy-1367dd8/backup.hex"));
    let backup: ContactsBackup = postcard::from_bytes(&bytes).unwrap();
    assert_eq!(backup.version, 1);
    assert_eq!(backup.written_at, 5);
    assert_eq!(backup.blocked, vec![Fingerprint([4; 32])]);
    assert_eq!(backup.removed, vec![(Fingerprint([5; 32]), 8)]);
    let [c] = backup.contacts.as_slice() else {
        panic!("one contact expected");
    };
    // The v1 card inside is read as stored (`decode_stored`): converted.
    assert_eq!(c.card.display_name, "Alice");
    assert_eq!(c.card.devices, f.list);
    assert_eq!(c.card.bundles, vec![legacy_bundle(&f.bundle)]);
    assert_eq!(c.alias, "al");
    assert!(c.verified);
    assert_eq!(
        c.clock,
        ContactClock {
            at: 3,
            removed: false,
            writer: DeviceId([9; 16])
        }
    );
    let cert = c.rescue_cert.as_ref().unwrap();
    assert_eq!(
        *cert,
        RescueKeys::from_seed(&[7u8; 32]).unwrap().cert(&f.root)
    );
    // Written again, it carries the card in v3 and reads back.
    let again: ContactsBackup =
        postcard::from_bytes(&postcard::to_allocvec(&backup).unwrap()).unwrap();
    assert_eq!(again, backup);
}

/// A bundle of a card stored before versioning, as `decode_stored` gives it.
fn legacy_bundle(b: &PrekeyBundle) -> VersionedBundle {
    VersionedBundle {
        bundle: b.clone(),
        r#gen: 0,
        issued_at: 0,
        sig: [0; 64],
    }
}

#[test]
fn sync_ops_decode_from_main_bytes() {
    let fp = Fingerprint([3; 32]);
    let cases = [
        ("sync-remove", SyncOp::Remove(fp)),
        (
            "sync-block",
            SyncOp::Block {
                fp,
                blocked: true,
                at: 4,
                since: 2,
            },
        ),
        (
            "sync-avatar",
            SyncOp::Avatar {
                contact: fp,
                avatar: Some(ContactAvatar::Emoji("x".into())),
                at: 6,
            },
        ),
    ];
    let files = [
        include_str!("data/legacy-1367dd8/sync-remove.hex"),
        include_str!("data/legacy-1367dd8/sync-block.hex"),
        include_str!("data/legacy-1367dd8/sync-avatar.hex"),
    ];
    for ((name, op), hex) in cases.into_iter().zip(files) {
        let bytes = legacy(hex);
        assert_eq!(
            postcard::from_bytes::<SyncOp>(&bytes).unwrap(),
            op,
            "{name}"
        );
        assert_eq!(postcard::to_allocvec(&op).unwrap(), bytes, "{name}");
    }
    // An operation carrying a v1 card comes from the network: refused (v3
    // only), the variant layout being unchanged.
    let upsert = legacy(include_str!("data/legacy-1367dd8/sync-upsert-v2.hex"));
    assert!(postcard::from_bytes::<SyncOp>(&upsert).is_err());
    let f = fixture();
    let card = ContactCard::decode_stored(&legacy(include_str!("data/legacy-1367dd8/card-v1.hex")))
        .unwrap();
    assert_eq!(card.devices, f.list);
}
