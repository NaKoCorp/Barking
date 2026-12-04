#![no_main]

use barking_core::contact::ContactCard;
use libfuzzer_sys::fuzz_target;

// The card decoders: the shared text form, the network bytes (v3 only) and
// the stored bytes (v3, or v1/v2 converted after their root signature).
fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = ContactCard::from_text(text);
    }
    let _ = ContactCard::decode(data);
    let _ = ContactCard::decode_stored(data);
});
