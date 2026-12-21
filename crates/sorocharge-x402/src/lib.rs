#![deny(unsafe_code)]

mod client;
mod error;
mod facilitator;
mod network;
mod tx;
mod types;

#[cfg(test)]
mod test_util;

pub use client::X402Client;
pub use error::X402Error;
pub use facilitator::{Facilitator, FacilitatorConfig};
pub use types::{
    PaymentPayload, PaymentRequired, PaymentRequirements, ResourceInfo, SettleRequest,
    SettlementResponse, StellarExtra, StellarPayload, SupportedKind, SupportedResponse,
    VerifyRequest, VerifyResponse, MAX_AMOUNT_LEN, MAX_DESCRIPTION_LEN, MAX_ERROR_MESSAGE_LEN,
    MAX_MIME_TYPE_LEN, MAX_NETWORK_LEN, MAX_SCHEME_LEN, MAX_STRKEY_LEN, MAX_URL_LEN,
};

/// Internal wire-format entry points exposed on a public path solely so this
/// crate's out-of-workspace `fuzz/` cargo-fuzz target can reach them.
///
/// Gated behind the `fuzzing` feature, which no normal dependent enables, so
/// the crate's default public surface is unaffected.
#[cfg(feature = "fuzzing")]
#[doc(hidden)]
pub mod fuzzing {
    pub use crate::tx::{parse_payment_transaction, TransferArgs};

    /// `sorocharge_signer::Address` is re-exported here (rather than
    /// requiring the fuzz crate to depend on `sorocharge-signer` directly)
    /// so `decode_header_json_fuzz` and `select_requirements_and_params_fuzz`
    /// have a concrete type to build a fixed payer address from.
    pub use sorocharge_signer::Address;
    pub use crate::types::PaymentRequired;

    /// Decodes a `PAYMENT-REQUIRED` header value exactly as the client does
    /// — base64, then JSON, into [`PaymentRequired`] — on a public path so
    /// the out-of-workspace `fuzz/` cargo-fuzz target can drive it with
    /// arbitrary header bytes. The payer side of x402 is the first code to
    /// touch a resource server's attacker-controlled response, so the fuzz
    /// contract is: malformed input returns `Err`, never panics.
    pub fn decode_header_json_fuzz(header_value: &str) -> Result<PaymentRequired, String> {
        crate::client::decode_header_json::<PaymentRequired>(header_value)
    }

    /// Runs `X402Client`'s `accepts[]` selection and `ChargeParams`
    /// construction over an already-decoded `PaymentRequired`, on a public
    /// path for the same reason as [`decode_header_json_fuzz`]: a malformed
    /// but JSON-valid payload (bad asset/amount/payTo strings, no matching
    /// `accepts[]` entry) must return `Err`, never panic.
    pub fn select_requirements_and_params_fuzz(
        payment_required: &PaymentRequired,
        network_passphrase: &str,
        payer: Address,
    ) -> Result<(), crate::error::X402Error> {
        crate::client::X402Client::select_requirements_and_params(
            payment_required,
            network_passphrase,
            payer,
        )
        .map(|_| ())
    }
}
