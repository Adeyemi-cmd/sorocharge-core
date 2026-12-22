# Running an x402 facilitator

This is the facilitator side: you sponsor transaction fees and settle payments on behalf
of a resource server. `Facilitator` is a set of plain async functions, not a bound HTTP
server — you wire `/verify`, `/settle`, and `/supported` to whatever framework you already
run. See
[`examples/resource_server_x402.rs`](https://github.com/sorocharge/sorocharge-core/blob/main/crates/sorocharge-x402/examples/resource_server_x402.rs)
for a complete reference implementation using `axum`.

## Set up

```rust
use sorocharge_x402::{Facilitator, FacilitatorConfig};

let facilitator = Facilitator::new(
    &rpc,                                     // &stellar_rpc_client::Client
    &facilitator_signer,                      // your fee-sponsoring key, impl Signer
    "Test SDF Network ; September 2015".to_string(),
    FacilitatorConfig::default(),
)?;
```

`new` fails with `UnsupportedNetwork` for any passphrase other than pubnet's or testnet's.

To serve several networks from one facilitator, pass `(network, RPC, signer)` entries to
`Facilitator::with_networks` using `NetworkConfig`. `verify` and `settle` route each
request by `paymentRequirements.network` and reject unknown networks; `supported()` lists
every configured network and signer. Duplicate networks return `DuplicateNetwork`.

```rust
use sorocharge_x402::{Facilitator, FacilitatorConfig, NetworkConfig};

let facilitator = Facilitator::with_networks(
    [
        NetworkConfig {
            network_passphrase: "Public Global Stellar Network ; September 2015".to_string(),
            rpc: &pubnet_rpc,
            signer: &pubnet_signer,
        },
        NetworkConfig {
            network_passphrase: "Test SDF Network ; September 2015".to_string(),
            rpc: &testnet_rpc,
            signer: &testnet_signer,
        },
    ],
    FacilitatorConfig::default(),
)?;
```

Build one `Facilitator` and share it between requests: it holds the record of settled
payments and the sequence counter. An instance created per request loses both.

`FacilitatorConfig` has two stroop amounts and a timeout:
`max_transaction_fee_stroops` (default `50_000`) is a safety ceiling on the
settlement-time simulation-derived fee — a circuit breaker against fee-exhaustion
attacks, not a protocol constant, since the spec doesn't mandate a specific number.
`inclusion_buffer_stroops` (default `100`, the spec's required minimum) is added on top
of the simulated resource fee. `rpc_timeout` (default 30 seconds) bounds each Stellar RPC
call; a non-submission timeout returns `X402Error::RpcTimeout`, while a polling timeout
after submission returns `X402Error::SettlementUnknown` because the transaction may still
land.

## Verify, then settle

```rust
let verify_response = facilitator.verify(&verify_request).await?;
if !verify_response.is_valid {
    // respond 402 with verify_response.invalid_reason
}

let settlement = facilitator.settle(&settle_request).await?;
if !settlement.success {
    // respond 402 with settlement.error_reason — "settlement-failed", not
    // "verification-failed": the credential was valid but the on-chain
    // submission didn't go through
}
```

`verify` and `settle` share the same validation path internally — `settle` does not trust
a prior `verify` call, and re-checks everything itself, per the spec's "`/settle` MUST
perform full verification independently."

## Repeated and concurrent settles

You pay a fee for every submission, so `settle` submits each payment (identified by the
authorization entry's payer and nonce) at most once. A repeat returns the original
outcome, and a concurrent duplicate waits for the call already settling it. The same
nonce with different terms is refused.

This also means a repeated `settle` reports `success` for a payment that was settled
earlier. If each payment should unlock a resource only once, track the returned
`transaction` hash in your resource server.

The default record is in memory. To deduplicate across processes or restarts, implement
`SettlementStore` over shared storage:

```rust
let facilitator = facilitator.with_settlement_store(Arc::new(my_store));
```

Stellar accepts one pending transaction per source account, so a single account settles
about one payment per ledger and further calls queue. Add funded channel accounts, used by
nothing else, to settle that many more payments at once:

```rust
let facilitator = facilitator.with_channel_accounts([&channel_1 as &dyn Signer, &channel_2]);
```

## What gets checked

Both calls run, in order: protocol fields (`x402Version`, `scheme`, matching `network`,
`extra.areFeesSponsored` being `true`),
transaction structure (exactly one `invokeHostFunction`, a bare `transfer(from, to,
amount)`, no sub-invocations), the credential type (legacy or `AddressV2` only — never
`AddressWithDelegates`), the facilitator-safety checks (your own address can't appear as
source, operation source, `from`, or in any authorization entry), signature and expiry
verification via `sorocharge_signer::verify_entry`, and a re-simulation checked with
`sorocharge_signer::verify_transfer_effects` to confirm it moves *only* the expected
balance.

`settle` additionally rebuilds the transaction with your account as source, derives a
fresh fee from a settlement-time simulation (capped by `max_transaction_fee_stroops`),
signs it, submits via `sendTransaction`, and polls until `SUCCESS` or `FAILED`.

## Advertise what you support

```rust
let supported = facilitator.supported();
```

Returns a `SupportedResponse` naming the `exact` scheme on every network you configured,
and your own signer addresses — wire this to a `/supported` route if your resource servers
(or anyone else) need to discover it.
