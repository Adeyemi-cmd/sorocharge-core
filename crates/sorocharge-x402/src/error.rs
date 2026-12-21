use core::fmt;

use sorocharge_signer::SorochargeError;

/// Every failure `sorocharge-x402` can produce, on either the client or the
/// facilitator side. Each variant names one specific, actionable failure —
/// no bare `String` or `anyhow::Error` at this boundary, and no catch-all.
///
/// ## `Facilitator::verify` and `Facilitator::settle` never return `Err`
///
/// Every variant of this enum that originates inside `Facilitator::verify`
/// or `Facilitator::settle` (rejected payloads, RPC failures, a fee above
/// the configured ceiling, a failed submission — everything reachable from
/// `Facilitator::validate`, plus settlement-specific failures) is caught at
/// the boundary and converted into the spec-shaped wire response instead:
/// `verify` into `VerifyResponse { is_valid: false, invalid_reason, .. }`,
/// `settle` into `SettlementResponse { success: false, error_reason, .. }`.
/// An embedding server mapping only the `Ok` branch of either call to its
/// HTTP response therefore never silently turns one of these failures into
/// a `500`. In practice both methods always return `Ok`; the `Result`
/// signature is kept only so a future, genuinely unrecoverable failure
/// (one with no sensible wire-response shape) has somewhere to go without
/// a breaking signature change.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum X402Error {
    /// An HTTP request to the resource server was attempted and failed at
    /// the transport level (connection, TLS, timeout) — no HTTP response
    /// was received. Returned for the initial unpaid `GET` (after its
    /// bounded retries are exhausted) and for the payment-bearing retry.
    ///
    /// A failure on the payment-bearing retry means the signed credential
    /// may already have reached the server; see
    /// [`X402Error::UnexpectedStatusAfterPayment`] for why a caller must not
    /// blindly re-sign and resend.
    HttpRequestFailed { reason: String },
    /// The HTTP client itself could not be constructed (for example, the
    /// TLS backend failed to initialise). No request was ever attempted.
    ///
    /// Distinct from [`X402Error::HttpRequestFailed`] because it is a local,
    /// non-transient configuration failure: retrying the same call will not
    /// succeed, whereas a failed request may.
    HttpClientBuildFailed { reason: String },
    /// The initial, unpaid request to the resource responded with neither
    /// `402` (payment required) nor `200` (already paid / free), which this
    /// client does not know how to continue from. No payment credential has
    /// been built or sent when this is returned.
    UnexpectedStatus { status: u16 },
    /// The payment-bearing retry (the request carrying `PAYMENT-SIGNATURE`)
    /// responded with something other than `200`. A `402` here means the
    /// server rejected the credential; any other status (e.g. a `5xx`) is
    /// ambiguous.
    ///
    /// Distinct from [`X402Error::UnexpectedStatus`] because a signed
    /// credential *has* been sent: the server may have settled it before
    /// failing. A caller must not blindly re-sign and resend on this error
    /// without first confirming on-chain whether the payment settled.
    ///
    /// When the retry's status was itself `402`, the server's own
    /// `PAYMENT-REQUIRED` header is decoded and carried in `reason` (its
    /// `error` field, when present) so a caller can tell an expired or
    /// insufficient payment apart from a pointless-to-retry rejection,
    /// rather than only seeing a bare status code. `body` carries the first
    /// bytes of the response body (bounded, and only when decodable as
    /// UTF-8) for diagnostics when no such header is present or it doesn't
    /// decode.
    UnexpectedStatusAfterPayment {
        status: u16,
        reason: Option<String>,
        body: Option<String>,
    },
    /// A `402` response carried no `PAYMENT-REQUIRED` header.
    MissingPaymentRequiredHeader,
    /// The server's payment terms in the `PAYMENT-REQUIRED` header were
    /// malformed. Specifically, one of:
    ///
    /// - the header value was not visible ASCII (so it cannot be base64);
    /// - it did not base64-decode;
    /// - the decoded bytes were not valid `PaymentRequired` JSON;
    /// - the `accepts[]` entry selected for this network had an `asset` or
    ///   `payTo` that is not a valid Stellar address, or an `amount` that is
    ///   not a positive `i128` base-unit integer.
    ///
    /// The last case is a deliberate fold-in rather than its own variant:
    /// the JSON decoded, but the terms it carries are equally unusable, and
    /// the caller's only correct action is identical in every case — do not
    /// pay, the server's challenge is broken. `reason` names which check
    /// failed for diagnostics.
    InvalidPaymentRequired { reason: String },
    /// None of the server's `accepts[]` entries name the `exact` scheme on
    /// a Stellar network this client supports (`stellar:pubnet` /
    /// `stellar:testnet`, matched against the network passphrase given).
    ///
    /// Audited: the only return site is `X402Client`'s requirement selection
    /// in `client.rs`, when no `accepts[]` entry has `scheme == "exact"` and
    /// a `network` equal to the CAIP-2 identifier of the given passphrase.
    /// That matches this description exactly; no mismatch found.
    NoAcceptablePaymentRequirements,
    /// A network identifier this crate does not have a CAIP-2 mapping for.
    ///
    /// Audited return sites:
    /// - `network::caip2_for_passphrase` (reached from `client.rs` and
    ///   `facilitator.rs`), when the passphrase is neither mainnet's nor
    ///   testnet's; `network` is that passphrase. Matches this description.
    /// - The facilitator's request validation in `facilitator.rs`, when
    ///   `paymentRequirements.network` is not the CAIP-2 identifier of the
    ///   facilitator's own configured network; `network` is the requested
    ///   identifier. This is a deliberate fold-in: a well-formed identifier
    ///   such as `stellar:testnet` sent to a mainnet facilitator is reported
    ///   here too, because in both cases this facilitator cannot settle on
    ///   the requested network and the caller's correct action is the same.
    UnsupportedNetwork { network: String },
    /// `paymentRequirements.maxTimeoutSeconds` was `0`.
    ///
    /// A zero timeout would make the derived `valid_until_ledger` equal to
    /// `currentLedger`, an authorization that is already expired by the time
    /// `verify_entry` checks it — effectively a no-op challenge that can
    /// never be satisfied, rather than a deliberately short one.
    ///
    /// Audited: the only return site is the facilitator's request
    /// validation in `facilitator.rs`, before any `valid_until_ledger` is
    /// computed from `maxTimeoutSeconds`.
    RequestedTimeoutIsZero,
    /// `paymentRequirements.maxTimeoutSeconds` exceeded this facilitator's
    /// own configured ceiling (`FacilitatorConfig::max_timeout_seconds`).
    ///
    /// The facilitator does not trust `maxTimeoutSeconds` as an unbounded
    /// input: a resource server (or anyone calling `/verify` directly) could
    /// otherwise request an authorization valid for years of ledgers, which
    /// `verify_entry`'s `ExpirationExceedsAllowance` check exists specifically
    /// to prevent.
    ///
    /// Audited: the only return site is the facilitator's request
    /// validation in `facilitator.rs`, when `maxTimeoutSeconds` exceeds the
    /// configured ceiling, before any `valid_until_ledger` is computed.
    RequestedTimeoutExceedsCeiling {
        requested_seconds: u64,
        ceiling_seconds: u64,
    },
    /// `sorocharge-signer` failed to build or sign the charge entry.
    ///
    /// Audited return sites:
    /// - `?` on `build_charge_entry` / `sign_entry` in `client.rs`, via the
    ///   `From<SorochargeError>` impl below. Matches this description.
    /// - `?` on `Signer::sign_preimage` in `tx::sign_transaction`, used by
    ///   the facilitator to sign the settlement transaction rather than a
    ///   charge entry. A deliberate fold-in: it is the same signer interface
    ///   failing, so it is reported the same way.
    /// - `network::caip2_for_passphrase`, for any `SorochargeError` from
    ///   `sorocharge_signer::caip2_for_passphrase` other than
    ///   `UnsupportedNetwork` (which maps to [`X402Error::UnsupportedNetwork`]).
    ///   That function returns no other variant today, so this arm is
    ///   unreachable in practice and only keeps the mapping total.
    Signing(SorochargeError),
    /// Building the wrapping `TransactionEnvelope` failed (a value did not
    /// fit its XDR-constrained shape).
    ///
    /// Audited return sites: every bounded-XDR conversion in `tx.rs` (the
    /// `transfer` symbol, transfer args, auth entries, operations, signature
    /// bytes and the signatures vector), the transaction hash in
    /// `tx::sign_transaction`, and the base64 XDR encoding of the payment
    /// envelope in `client.rs` — all match this description. One deliberate
    /// fold-in: `tx::sign_transaction` also returns this variant when the
    /// facilitator's signer address is not an Ed25519 account, because the
    /// envelope's `DecoratedSignature` hint cannot be built from any other
    /// address shape.
    XdrEncodingFailed { reason: String },
    /// The `PAYMENT-SIGNATURE` (or `/verify` / `/settle` request) payload's
    /// JSON did not deserialize into the expected shape.
    ///
    /// Audited return sites. No site in this crate deserializes JSON into
    /// this variant (request bodies arrive already typed), so every site is
    /// a fold-in, documented here as deliberate:
    /// - The facilitator's request validation in `facilitator.rs`, shared by
    ///   `verify` and `settle`: an `x402Version` other than `2`; a scheme
    ///   other than `exact`; `payload.accepted.network` differing from
    ///   `paymentRequirements.network`; an unparseable `asset`, `amount` or
    ///   `payTo`; a transfer that does not match `paymentRequirements`; a
    ///   `verify_entry` failure on the auth entry; a simulation error; and
    ///   simulated transfer events that do not match. Each means the payer's
    ///   payload is unusable against these requirements, the caller's action
    ///   is the same (reject it), and `reason` names the failed check.
    /// - `encode_header_json` in `client.rs`, when serializing the client's
    ///   own `PaymentPayload` to JSON fails. It is the same payload on the
    ///   encode side; in practice `serde_json` cannot fail on these types.
    InvalidPaymentPayload { reason: String },
    /// The submitted transaction's XDR failed to decode.
    ///
    /// Audited return sites, both in `facilitator.rs`: decoding the payer's
    /// base64 `TransactionEnvelope` from the payment payload, which matches
    /// this description; and, in `settle`, decoding the
    /// `SorobanTransactionData` returned by RPC simulation. The latter is a
    /// deliberate fold-in: the XDR comes from the RPC node rather than the
    /// payer, but it is the same decode failure and blocks settlement the
    /// same way.
    XdrDecodingFailed { reason: String },
    /// The transaction does not authorize a single, bare SEP-41
    /// `transfer(from, to, amount)` call — wrong operation count, wrong
    /// function, wrong argument count/types, or a smuggled sub-invocation.
    ///
    /// Returned by `parse_payment_transaction` in `tx.rs`. All call sites
    /// strictly enforce this exact shape constraint. Audited; no mismatch found.
    UnexpectedTransactionShape { reason: String },
    /// An authorization entry used a credential type the `exact` scheme on
    /// Stellar forbids (`sorobanCredentialsSourceAccount` or
    /// `sorobanCredentialsAddressWithDelegates`).
    ///
    /// Returned by `parse_payment_transaction` in `tx.rs` when an authorization
    /// entry carries either `sorobanCredentialsSourceAccount` or
    /// `sorobanCredentialsAddressWithDelegates`. Audited; matches condition exactly.
    ForbiddenCredentialType,
    /// The facilitator's own address appeared where the spec's safety
    /// checks forbid it (transaction source, operation source, `from`
    /// argument, or an authorization entry) — a sign of an attempt to trick
    /// the fee-sponsoring facilitator into an unintended transfer.
    ///
    /// Audited: all four return sites are in the facilitator's request
    /// validation in `facilitator.rs` (shared by `verify` and `settle`), one
    /// per location listed above — the operation's source account, the
    /// transaction's source account, the transfer's `from` argument, and the
    /// authorization entry's credential address. Each matches this
    /// description exactly; no mismatch found.
    FacilitatorAddressConflict,
    /// A call to Stellar RPC (simulate, send, get-transaction, get-ledger)
    /// failed.
    ///
    /// Return sites, all in `facilitator.rs`: `getLatestLedger` and
    /// `simulateTransaction` during request validation, and `getAccount`
    /// (the facilitator's sequence number) and `simulateTransaction` during
    /// `settle`. Each wraps a failed RPC call, matching this description.
    /// Note that a failed `sendTransaction` or `getTransaction` poll is not
    /// reported here: once verification has passed, `settle` reports those
    /// as [`X402Error::SettlementFailed`] instead. Per this enum's
    /// top-level doc, this variant never escapes `Facilitator::verify` or
    /// `Facilitator::settle` as an `Err` — both surface it as a `false`/
    /// `error_reason` wire response instead.
    RpcFailed { reason: String },
    /// The settlement-time simulation-derived fee exceeded the configured
    /// safety ceiling.
    ///
    /// Return site: `settle` in `facilitator.rs`, when the settlement
    /// simulation's `min_resource_fee` plus
    /// `FacilitatorConfig::inclusion_buffer_stroops` exceeds
    /// `FacilitatorConfig::max_transaction_fee_stroops`. Per this enum's
    /// top-level doc, this never escapes `settle` as an `Err` — it is
    /// surfaced as `SettlementResponse { success: false, error_reason, .. }`.
    FeeExceedsCeiling {
        fee_stroops: i64,
        ceiling_stroops: i64,
    },
    /// Verification succeeded but on-chain settlement failed.
    ///
    /// Return site: `settle` in `facilitator.rs`, when submission via
    /// `sendTransaction` and polling via `getTransaction` fails outright
    /// (not merely resolves to a non-`SUCCESS` status) after every
    /// verification check has passed. A transaction that is submitted but
    /// ends in a status other than `SUCCESS` does not return this variant:
    /// `settle` reports that case with a `SettlementResponse` whose
    /// `success` is `false` and whose `error_reason` carries that status
    /// directly, per the x402 `/settle` response shape. Per this enum's
    /// top-level doc, this variant never escapes `settle` as an `Err`
    /// either — both cases converge on the same `Ok(SettlementResponse)`
    /// shape, just with different `error_reason` text.
    SettlementFailed { reason: String },
}

impl fmt::Display for X402Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HttpRequestFailed { reason } => write!(f, "HTTP request failed: {reason}"),
            Self::HttpClientBuildFailed { reason } => {
                write!(f, "failed to build HTTP client: {reason}")
            }
            Self::UnexpectedStatus { status } => {
                write!(f, "unexpected HTTP status {status} (expected 402 or 200)")
            }
            Self::UnexpectedStatusAfterPayment {
                status,
                reason,
                body,
            } => {
                write!(
                    f,
                    "unexpected HTTP status {status} on the payment-bearing retry (expected 200); \
                     the credential was sent and may have settled"
                )?;
                if let Some(reason) = reason {
                    write!(f, "; server reason: {reason}")?;
                } else if let Some(body) = body {
                    write!(f, "; response body: {body}")?;
                }
                Ok(())
            }
            Self::MissingPaymentRequiredHeader => {
                write!(f, "402 response is missing the PAYMENT-REQUIRED header")
            }
            Self::InvalidPaymentRequired { reason } => {
                write!(f, "invalid PAYMENT-REQUIRED header: {reason}")
            }
            Self::NoAcceptablePaymentRequirements => write!(
                f,
                "no accepts[] entry names the exact scheme on a supported Stellar network"
            ),
            Self::UnsupportedNetwork { network } => {
                write!(f, "unsupported network: {network}")
            }
            Self::RequestedTimeoutIsZero => {
                write!(f, "maxTimeoutSeconds is 0, which produces an instantly expired authorization window")
            }
            Self::RequestedTimeoutExceedsCeiling {
                requested_seconds,
                ceiling_seconds,
            } => write!(
                f,
                "maxTimeoutSeconds {requested_seconds} exceeds this facilitator's ceiling of {ceiling_seconds} seconds"
            ),
            Self::Signing(e) => write!(f, "signing failed: {e}"),
            Self::XdrEncodingFailed { reason } => write!(f, "XDR encoding failed: {reason}"),
            Self::InvalidPaymentPayload { reason } => {
                write!(f, "invalid payment payload: {reason}")
            }
            Self::XdrDecodingFailed { reason } => write!(f, "XDR decoding failed: {reason}"),
            Self::UnexpectedTransactionShape { reason } => {
                write!(f, "unexpected transaction shape: {reason}")
            }
            Self::ForbiddenCredentialType => write!(
                f,
                "authorization entry uses a credential type the exact scheme on Stellar forbids"
            ),
            Self::FacilitatorAddressConflict => write!(
                f,
                "facilitator's own address appears where the safety checks forbid it"
            ),
            Self::RpcFailed { reason } => write!(f, "Stellar RPC call failed: {reason}"),
            Self::FeeExceedsCeiling {
                fee_stroops,
                ceiling_stroops,
            } => write!(
                f,
                "settlement fee {fee_stroops} stroops exceeds ceiling {ceiling_stroops} stroops"
            ),
            Self::SettlementFailed { reason } => write!(f, "settlement failed: {reason}"),
        }
    }
}

impl std::error::Error for X402Error {}

impl From<SorochargeError> for X402Error {
    fn from(e: SorochargeError) -> Self {
        Self::Signing(e)
    }
}
