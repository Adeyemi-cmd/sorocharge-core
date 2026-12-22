#![no_main]

//! Fuzz target for the MPP server's first contact with untrusted input.
//!
//! The server decodes the client's `Credential` (JSON) and the base64url
//! `ChargeRequest` the credential echoes back from the challenge, both with
//! bounded-length fields. This target feeds arbitrary bytes to both decoders
//! and, whenever a credential parses, also decodes the request it carries.
//!
//! The contract is only that nothing panics: malformed input must come back
//! as an `Err`.

use libfuzzer_sys::fuzz_target;
use sorocharge_mpp::fuzzing::{decode_charge_request, decode_credential};

fuzz_target!(|data: &[u8]| {
    if let Ok(credential) = decode_credential(data) {
        let _ = std::hint::black_box(decode_charge_request(&credential.challenge.request));
    }
    if let Ok(encoded) = std::str::from_utf8(data) {
        let _ = std::hint::black_box(decode_charge_request(encoded));
    }
});