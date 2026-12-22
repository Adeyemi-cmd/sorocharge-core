//! `sorocharge-mpp`: the client and server sides of MPP's
//! `draft-stellar-charge-00` `"stellar"`/`"charge"` payment method, built
//! on `sorocharge-signer`.
//!
//! MPP session/channel mode — a different signing primitive entirely (a raw
//! ed25519 signature over a `one-way-channel` contract's
//! `prepare_commitment` output, no `SorobanAuthorizationEntry` involved) —
//! is out of scope for this crate.

#![deny(unsafe_code)]

mod client;
mod error;
mod header;
mod network;
mod rpc;
mod server;
mod time;
mod tx;
mod types;

#[cfg(test)]
mod test_util;

pub use client::{MppClient, MppPaymentMode, MppResponse};
pub use error::{MppError, MppErrorResponse, MppResponseSnapshot, ProblemDetails};
pub use header::encode_receipt_header;
pub use server::{ConsumedHashStore, InMemoryConsumedHashStore, MppServer, MppServerConfig};
pub use types::{
    Challenge, ChargeRequest, Credential, MethodDetails, Payload, PendingSettlement, Receipt,
    SettlementOutcome, SettlementStatus, MAX_DESCRIPTION_LEN, MAX_REALM_LEN, MAX_TRANSACTION_LEN,
};

/// Internal wire-format entry points exposed on a public path solely so this
/// crate's out-of-workspace `fuzz/` cargo-fuzz target can reach them.
///
/// Gated behind the `fuzzing` feature, which no normal dependent enables, so
/// the crate's default public surface is unaffected.
#[cfg(feature = "fuzzing")]
#[doc(hidden)]
pub mod fuzzing {
    pub use crate::header::{
        build_www_authenticate_header as build_challenge_header, parse_payment_auth_params,
    };
    pub use crate::tx::{parse_payment_transaction, TransferArgs};

    /// Maximum raw XDR bytes accepted by the transaction-envelope decoder.
    pub const MAX_TRANSACTION_XDR_BYTES: usize = crate::types::MAX_TRANSACTION_XDR_BYTES;

    /// Returns the same bounded limits used for transaction settlement.
    pub fn transaction_envelope_limits() -> stellar_xdr::Limits {
        crate::types::transaction_xdr_limits()
    }
}
