#![no_main]

//! Fuzz target for the x402 facilitator's real request body.
//!
//! `/verify` and `/settle` accept a JSON `VerifyRequest`: bounded-string
//! fields, a nested `PaymentPayload`, and a base64 transaction envelope inside
//! it. This target feeds arbitrary bytes through that whole path, then runs
//! the offline half of `Facilitator::validate` (protocol fields, sponsorship,
//! network routing, envelope decoding, facilitator-address rules). The
//! RPC-dependent half is never reached, so the target needs no network.
//!
//! The contract is only that nothing panics: bad input must be a typed error.

use libfuzzer_sys::fuzz_target;
use sorocharge_x402::fuzzing::fuzz_verify_request_json;

fuzz_target!(|data: &[u8]| {
    let _ = std::hint::black_box(fuzz_verify_request_json(data));
});