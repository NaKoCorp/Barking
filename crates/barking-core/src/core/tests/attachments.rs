//! Attachment contents (spec partie B, "Référence dans le message"): the
//! largest album still fits tier L.

use super::*;
use crate::attachment::crypto::{chunk_count, padded_size};
use crate::attachment::{HOLDERS, MAX_ALBUM, MAX_ATTACHMENT_BYTES};
use crate::content::{
    MAX_BLURHASH_LEN, MAX_FILE_NAME_LEN, MAX_MIME_LEN, MAX_TTL_SECS, MAX_VOICE_MS,
};
use crate::envelope::MAX_TEXT_LEN;
use crate::media::{AttachmentRef, HolderNode, MediaKind, MediaRef, MediaSource};

/// An attachment of `kind` with every field at its largest encoding.
fn largest(kind: MediaKind) -> MediaRef {
    let size = MAX_ATTACHMENT_BYTES;
    let padded = padded_size(size);
    let holders = (0..HOLDERS)
        .map(|i| HolderNode {
            id: [0xff - u8::try_from(i).unwrap(); 32],
            addr: format!("[ffff:ffff:ffff:ffff:ffff:ffff:ffff:fff{i}]:65535")
                .parse()
                .unwrap(),
        })
        .collect();
    let mut a = AttachmentRef {
        key: [0xff; 32],
        chunks: chunk_count(padded),
        padded_size: padded,
        size,
        mime: "m".repeat(MAX_MIME_LEN),
        duration_ms: None,
        waveform: None,
        file_name: None,
        blurhash: None,
        holders,
        expires_at: u64::MAX,
    };
    match kind {
        MediaKind::Photo => a.blurhash = Some("~".repeat(MAX_BLURHASH_LEN)),
        MediaKind::Video => {
            a.duration_ms = Some(u32::MAX);
            a.blurhash = Some("~".repeat(MAX_BLURHASH_LEN));
        }
        MediaKind::Voice => {
            a.duration_ms = Some(MAX_VOICE_MS);
            a.waveform = Some([0xff; 32]);
        }
        _ => a.file_name = Some("\u{e9}".repeat(MAX_FILE_NAME_LEN / 2) + "n"),
    }
    MediaRef {
        kind: kind.as_u8(),
        source: MediaSource::Attachment(Box::new(a)),
        width: u16::MAX,
        height: u16::MAX,
    }
}

#[test]
fn album_of_ten_with_max_caption_fits_tier_l() {
    let (_d, mut a, mut t, b, _v1, mut rng) = alice_tablet_bob();
    answer_own_session(&mut a, &mut t, &mut rng);
    let mut items = vec![
        largest(MediaKind::Photo),
        largest(MediaKind::Video),
        largest(MediaKind::Voice),
    ];
    items.resize_with(MAX_ALBUM, || largest(MediaKind::File));
    let caption = "c".repeat(MAX_TEXT_LEN);
    let reply_to = Some(MessageRef {
        id: [0xff; 16],
        by_sender: true,
    });
    let message = ExtContent::Attachments {
        items: items.clone(),
        caption: caption.clone(),
        reply_to,
        ttl_secs: Some(MAX_TTL_SECS),
    };
    let copy = ExtContent::SyncAttachments {
        to: b.fingerprint(),
        items,
        caption,
        reply_to,
        ttl_secs: Some(MAX_TTL_SECS),
    };
    // Both are valid as they stand: the receiver would take them.
    for c in [&message, &copy] {
        let Body::Ext { kind, data, .. } = c.to_body() else {
            panic!("Ext expected")
        };
        assert_eq!(ExtContent::decode(kind, &data).unwrap().as_ref(), Some(c));
    }
    for (content, target, id) in [
        (&message, send::Target::Contact(b.fingerprint()), 0x53),
        (&copy, send::Target::OwnDevices, 0x54),
    ] {
        let sealed = seal_body(
            &mut a,
            &target,
            &content.to_body(),
            MessageId([id; 16]),
            &mut rng,
        );
        assert!(!sealed.is_empty());
        for (packet, _) in sealed {
            assert_eq!(packet.tier, Tier::L, "{content:?}");
        }
    }
}
