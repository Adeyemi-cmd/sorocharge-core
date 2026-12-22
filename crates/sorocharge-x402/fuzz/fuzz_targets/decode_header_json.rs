#![no_main]

//! Fuzz target for `sorocharge-x402`'s other untrusted-input boundary on the
//! payer side: the `PAYMENT-REQUIRED` header a resource server returns on a
//! `402`.
//!
//! `decode_header_json` base64-decodes, then JSON-parses, a header straight
//! from an untrusted server into `PaymentRequired`, using its custom
//! bounded-string deserializers (see `types.rs`). `select_requirements_and_params`
//! is the very next thing the client does with that decoded value — picking
//! an `accepts[]` entry and parsing its `asset`/`amount`/`payTo` fields —
//! so both are driven here rather than splitting them across two targets:
//! together they are everything that happens to a header before any
//! signing occurs.
//!
//! This is the first code that touches attacker-controlled input on the
//! payer side (`parse_payment_transaction`, this crate's other fuzz target,
//! covers the facilitator side instead). The fuzz contract is the same as
//! that target's: whatever the bytes are, decoding and selection return a
//! typed `Result`, never a panic.

use libfuzzer_sys::fuzz_target;
use sorocharge_x402::fuzzing::{
    decode_header_json_fuzz, select_requirements_and_params_fuzz, Address,
};
use stellar_xdr::{AccountId, PublicKey, ScAddress, Uint256};

/// A fixed, arbitrary payer address — `select_requirements_and_params_fuzz`
/// needs one to build `ChargeParams`, but which address is used has no
/// bearing on the property under test (decoding/selection never panicking),
/// so a constant avoids spending fuzzer-controlled bytes on it.
fn fixed_payer() -> Address {
    ScAddress::Account(AccountId(PublicKey::PublicKeyTypeEd25519(Uint256(
        [0x42u8; 32],
    ))))
}

/// Likewise fixed: a real client always knows its own network passphrase
/// ahead of time, it is never attacker-controlled.
const NETWORK_PASSPHRASE: &str = "Test SDF Network ; September 2015";

fuzz_target!(|data: &[u8]| {
    // A `PAYMENT-REQUIRED` header is an HTTP header value, which `reqwest`
    // (and every other HTTP stack) requires to be valid UTF-8 before this
    // crate ever sees it as `&str`; invalid UTF-8 bytes could never reach
    // `decode_header_json` as a header value, so skip them here exactly as
    // the real transport would.
    let Ok(header_value) = std::str::from_utf8(data) else {
        return;
    };

    let Ok(payment_required) = std::hint::black_box(decode_header_json_fuzz(header_value)) else {
        // Malformed base64 or JSON is expected and must stay an `Err`.
        return;
    };

    // A decoded-but-adversarial `PaymentRequired` (bad `accepts[]` shape,
    // unparseable asset/amount/payTo) must also return `Err`, never panic.
    let _ = std::hint::black_box(select_requirements_and_params_fuzz(
        &payment_required,
        NETWORK_PASSPHRASE,
        fixed_payer(),
    ));
});
