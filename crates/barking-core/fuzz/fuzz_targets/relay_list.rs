#![no_main]

use barking_proto::relay_list::verify;
use ed25519_dalek::SigningKey;
use libfuzzer_sys::fuzz_target;

// An arbitrary relay list file must never panic. The key is fixed so that
// parsing runs up to the signature check, as it does for a real file.
fuzz_target!(|data: &[u8]| {
    let key = SigningKey::from_bytes(&[9; 32]).verifying_key();
    let _ = verify(data, &[key], None, 1_700_000_000, false);
});
