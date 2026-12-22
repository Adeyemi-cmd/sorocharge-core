#![deny(unsafe_code)]

mod client;
mod error;
mod facilitator;
mod network;
mod settlement;
mod tx;
mod types;

#[cfg(test)]
mod test_util;

pub use client::{
    PaymentRequestBuilder, PaymentResponse, X402Client, PAYMENT_REQUIRED_HEADER,
    PAYMENT_RESPONSE_HEADER, PAYMENT_SIGNATURE_HEADER,
};
pub use error::X402Error;
// The payer-side spending policy is shared with the MPP client, so it lives in
// sorocharge-signer; re-exported so x402 callers need no direct dependency.
pub use facilitator::{Facilitator, FacilitatorConfig, NetworkConfig, DEFAULT_RPC_TIMEOUT};
pub use settlement::{
    InMemorySettlementStore, SettlementKey, SettlementRecord, SettlementState, SettlementStore,
};
pub use sorocharge_signer::{PolicyViolation, SpendingPolicy};
pub use types::{
    PaymentPayload, PaymentRequired, PaymentRequirements, ResourceInfo, SettleRequest,
    SettlementResponse, StellarExtra, StellarPayload, SupportedKind, SupportedResponse,
    VerifyRequest, VerifyResponse, MAX_AMOUNT_LEN, MAX_DESCRIPTION_LEN, MAX_ERROR_MESSAGE_LEN,
    MAX_MIME_TYPE_LEN, MAX_NETWORK_LEN, MAX_SCHEME_LEN, MAX_STRKEY_LEN, MAX_TRANSACTION_LEN,
    MAX_URL_LEN,
};

/// Internal wire-format entry points exposed on a public path solely so this
/// crate's out-of-workspace `fuzz/` cargo-fuzz target can reach them.
///
/// Gated behind the `fuzzing` feature, which no normal dependent enables, so
/// the crate's default public surface is unaffected.
#[cfg(feature = "fuzzing")]
#[doc(hidden)]
pub mod fuzzing {
    pub use crate::facilitator::fuzz_verify_request_json;
    pub use crate::tx::{
        parse_payment_transaction, payment_transaction_xdr_limits, TransferArgs,
        PAYMENT_TRANSACTION_XDR_MAX_DEPTH, PAYMENT_TRANSACTION_XDR_MAX_LEN,
    };
}
