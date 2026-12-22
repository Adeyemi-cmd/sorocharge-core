//! Test-only doubles for `X402Client`'s orchestration tests: a mock x402
//! resource server (402 with `PAYMENT-REQUIRED`, then 200 on the signed
//! retry) and a deterministic signer.
//!
//! The client is a `reqwest::Client` with no trait seam, so the resource
//! server is stood in for at the HTTP boundary rather than behind a trait —
//! the real transport and header shapes are exercised without changing any
//! public signature.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, post};
use axum::{Json, Router};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use ed25519_dalek::{Signer as DalekSigner, SigningKey};
use serde_json::{json, Value};
use sorocharge_signer::{Address, Signer, SorochargeError};
use stellar_xdr::{
    AccountEntry, AccountId, ContractEvent, ContractEventBody, ContractEventType, ContractEventV0,
    ContractId, DiagnosticEvent, ExtensionPoint, Int128Parts, LedgerEntryData, Limits, PublicKey,
    ScAddress, ScSymbol, ScVal, SequenceNumber, SorobanTransactionData, TransactionResult,
    TransactionResultExt, TransactionResultResult, Uint256, VecM, WriteXdr,
};

use crate::client::{PAYMENT_REQUIRED_HEADER, PAYMENT_RESPONSE_HEADER, PAYMENT_SIGNATURE_HEADER};
use crate::types::PaymentRequired;

/// A deterministic ed25519 signer whose reported address is derived from its
/// own key.
pub(crate) struct TestSigner {
    signing_key: SigningKey,
    address: Address,
}

impl TestSigner {
    pub(crate) fn from_seed(seed: [u8; 32]) -> Self {
        let signing_key = SigningKey::from_bytes(&seed);
        let public_key = signing_key.verifying_key().to_bytes();
        let address = ScAddress::Account(AccountId(PublicKey::PublicKeyTypeEd25519(Uint256(
            public_key,
        ))));
        Self {
            signing_key,
            address,
        }
    }
}

impl Signer for TestSigner {
    fn sign_preimage(&self, preimage: &[u8]) -> Result<[u8; 64], SorochargeError> {
        Ok(self.signing_key.sign(preimage).to_bytes())
    }

    fn address(&self) -> Address {
        self.address.clone()
    }
}

/// A mock x402 resource server: `402` with a `PAYMENT-REQUIRED` header when
/// no `PAYMENT-SIGNATURE` is present, `200` (capturing the header) when it
/// is.
pub(crate) struct MockResource {
    pub(crate) url: String,
    pub(crate) state: Arc<MockResourceState>,
}

/// One request the mock resource server received, recorded before any
/// response is chosen so both the unpaid probe and the paid retry are visible.
#[derive(Clone)]
pub(crate) struct CapturedRequest {
    pub(crate) method: Method,
    pub(crate) headers: HeaderMap,
    pub(crate) body: Vec<u8>,
}

pub(crate) struct MockResourceState {
    payment_required: PaymentRequired,
    captured: Mutex<Option<String>>,
    requests: Mutex<Vec<CapturedRequest>>,
    payment_response: Mutex<Option<String>>,
}

impl MockResource {
    pub(crate) async fn spawn(payment_required: PaymentRequired) -> Self {
        let state = Arc::new(MockResourceState {
            payment_required,
            captured: Mutex::new(None),
            requests: Mutex::new(Vec::new()),
            payment_response: Mutex::new(None),
        });
        let router = Router::new()
            .route("/resource", any(handle_resource))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind an ephemeral localhost port");
        let addr = listener.local_addr().expect("read the bound address");
        tokio::spawn(async move {
            axum::serve(listener, router).await.expect("mock server");
        });
        Self {
            url: format!("http://{addr}/resource"),
            state,
        }
    }

    /// The `PAYMENT-SIGNATURE` header value the client sent on its retry.
    pub(crate) fn captured_signature(&self) -> String {
        self.state
            .captured
            .lock()
            .expect("captured lock")
            .clone()
            .expect("the client should have sent a PAYMENT-SIGNATURE header")
    }

    /// How many requests the resource received (1 = only the challenge).
    pub(crate) fn request_count(&self) -> u32 {
        u32::try_from(self.state.requests.lock().expect("requests lock").len())
            .expect("request count fits u32")
    }

    /// Every request received so far, in order.
    pub(crate) fn requests(&self) -> Vec<CapturedRequest> {
        self.state.requests.lock().expect("requests lock").clone()
    }

    /// Makes the paid 200 response carry this `PAYMENT-RESPONSE` header value.
    pub(crate) fn set_payment_response_header(&self, value: impl Into<String>) {
        *self
            .state
            .payment_response
            .lock()
            .expect("payment response lock") = Some(value.into());
    }
}

async fn handle_resource(
    State(state): State<Arc<MockResourceState>>,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    state
        .requests
        .lock()
        .expect("requests lock")
        .push(CapturedRequest {
            method,
            headers: headers.clone(),
            body: body.to_vec(),
        });

    if let Some(signature) = headers.get(PAYMENT_SIGNATURE_HEADER) {
        *state.captured.lock().expect("captured lock") =
            Some(signature.to_str().expect("header is ASCII").to_string());
        let mut response = (StatusCode::OK, "paid resource body\n").into_response();
        if let Some(value) = state
            .payment_response
            .lock()
            .expect("payment response lock")
            .clone()
        {
            response.headers_mut().insert(
                PAYMENT_RESPONSE_HEADER,
                HeaderValue::from_str(&value).expect("settlement header value is ASCII"),
            );
        }
        return response;
    }

    let encoded = BASE64
        .encode(serde_json::to_vec(&state.payment_required).expect("serialize PaymentRequired"));
    let mut out = HeaderMap::new();
    out.insert(
        PAYMENT_REQUIRED_HEADER,
        HeaderValue::from_str(&encoded).expect("base64 is a valid header value"),
    );
    (StatusCode::PAYMENT_REQUIRED, out).into_response()
}

/// A valid 64-hex transaction hash the mock RPC echoes back for
/// `sendTransaction` / `getTransaction`.
const MOCK_TX_HASH: &str = "abababababababababababababababababababababababababababababababab";

/// A mock Stellar RPC JSON-RPC endpoint for the facilitator's tests.
///
/// `Facilitator` holds a concrete `stellar_rpc_client::Client`, so the only
/// seam without changing its public signature is the HTTP endpoint the client
/// talks to: this serves the handful of methods `validate`/`settle` call and
/// records what was submitted, exercising the real transport and JSON shapes.
pub(crate) struct MockRpc {
    pub(crate) url: String,
    pub(crate) state: Arc<MockRpcState>,
}

pub(crate) struct MockRpcState {
    latest_ledger: u32,
    account_seq_num: AtomicI64,
    bad_sequence_replies: AtomicU32,
    transaction_status: Mutex<&'static str>,
    min_resource_fee: u64,
    events: Vec<String>,
    /// The diagnostic events `getTransaction` reports for the landed
    /// transaction. Defaults (via `MockRpc::spawn`) to the same events as
    /// the simulation, so existing tests exercising the happy path are
    /// unaffected; `MockRpc::set_landed_events` overrides it to exercise a
    /// simulation/landed-transaction mismatch.
    landed_events: Mutex<Vec<String>>,
    methods: Mutex<Vec<String>>,
    submitted: Mutex<Vec<String>>,
    failing_method: Mutex<Option<String>>,
    hang_after: Mutex<HashMap<String, usize>>,
}

impl MockRpc {
    /// `min_resource_fee` is what every `simulateTransaction` reports;
    /// `events` is returned verbatim as the simulation's diagnostic events
    /// (the facilitator checks them with `verify_transfer_effects`).
    pub(crate) async fn spawn(
        latest_ledger: u32,
        account_seq_num: i64,
        min_resource_fee: u64,
        events: Vec<String>,
    ) -> Self {
        let state = Arc::new(MockRpcState {
            latest_ledger,
            account_seq_num: AtomicI64::new(account_seq_num),
            bad_sequence_replies: AtomicU32::new(0),
            transaction_status: Mutex::new("SUCCESS"),
            min_resource_fee,
            landed_events: Mutex::new(events.clone()),
            events,
            methods: Mutex::new(Vec::new()),
            submitted: Mutex::new(Vec::new()),
            failing_method: Mutex::new(None),
            hang_after: Mutex::new(HashMap::new()),
        });
        let router = Router::new()
            .route("/", post(handle_rpc))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind an ephemeral localhost port");
        let addr = listener.local_addr().expect("read the bound address");
        tokio::spawn(async move {
            axum::serve(listener, router)
                .await
                .expect("mock rpc server");
        });
        Self {
            url: format!("http://{addr}/"),
            state,
        }
    }

    /// Changes the sequence number the ledger reports for every account.
    pub(crate) fn set_account_seq_num(&self, seq_num: i64) {
        self.state.account_seq_num.store(seq_num, Ordering::SeqCst);
    }

    /// Makes the next `count` submissions fail with `txBadSeq`.
    pub(crate) fn reject_sequence(&self, count: u32) {
        self.state
            .bad_sequence_replies
            .store(count, Ordering::SeqCst);
    }

    /// Sets the status `getTransaction` reports from now on.
    pub(crate) fn set_transaction_status(&self, status: &'static str) {
        *self.state.transaction_status.lock().expect("status lock") = status;
    }

    /// Makes every later call to `method` answer with a JSON-RPC error
    /// instead of its normal result, so tests can exercise RPC failure paths.
    pub(crate) fn fail_method(&self, method: &str) {
        *self.state.failing_method.lock().expect("failing lock") = Some(method.to_string());
    }

    /// Makes every call to `method` hang, so the caller's RPC timeout can be
    /// observed without the mock ever answering.
    pub(crate) fn hang_method(&self, method: &str) {
        self.hang_method_after(method, 0);
    }

    /// Lets `allowed_calls` calls to `method` answer normally, then hangs
    /// every later call. Used to reach the settle-time simulation after the
    /// validation-time simulation has already succeeded.
    pub(crate) fn hang_method_after(&self, method: &str, allowed_calls: usize) {
        self.state
            .hang_after
            .lock()
            .expect("hang lock")
            .insert(method.to_string(), allowed_calls);
    }

    /// The JSON-RPC methods the facilitator called, in order.
    pub(crate) fn methods(&self) -> Vec<String> {
        self.state.methods.lock().expect("methods lock").clone()
    }

    /// The base64 `TransactionEnvelope`s handed to `sendTransaction`, in
    /// order — i.e. exactly what the facilitator broadcast.
    pub(crate) fn submitted_transactions(&self) -> Vec<String> {
        self.state.submitted.lock().expect("submitted lock").clone()
    }
}

async fn handle_rpc(
    State(state): State<Arc<MockRpcState>>,
    Json(request): Json<Value>,
) -> Json<Value> {
    let method = request
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    state
        .methods
        .lock()
        .expect("methods lock")
        .push(method.clone());

    let should_hang = {
        let mut hang = state.hang_after.lock().expect("hang lock");
        match hang.get_mut(&method) {
            Some(remaining) if *remaining == 0 => true,
            Some(remaining) => {
                *remaining -= 1;
                false
            }
            None => false,
        }
    };
    if should_hang {
        tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
    }

    let failing = state
        .failing_method
        .lock()
        .expect("failing lock")
        .as_deref()
        == Some(method.as_str());
    if failing {
        return Json(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32000, "message": format!("mock RPC forced {method} failure") }
        }));
    }
    let result = match method.as_str() {
        "getLatestLedger" => json!({
            "id": "mock-ledger",
            "protocolVersion": 28,
            "sequence": state.latest_ledger,
        }),
        "getLedgerEntries" => {
            let account = AccountEntry {
                seq_num: SequenceNumber(state.account_seq_num.load(Ordering::SeqCst)),
                ..Default::default()
            };
            let xdr = LedgerEntryData::Account(account)
                .to_xdr_base64(Limits::none())
                .expect("encode a ledger entry");
            json!({
                "entries": [{
                    "key": "",
                    "xdr": xdr,
                    "lastModifiedLedgerSeq": state.latest_ledger,
                }],
                "latestLedger": i64::from(state.latest_ledger),
            })
        }
        "simulateTransaction" => {
            let transaction_data = SorobanTransactionData::default()
                .to_xdr_base64(Limits::none())
                .expect("encode transaction data");
            json!({
                "minResourceFee": state.min_resource_fee.to_string(),
                "transactionData": transaction_data,
                "events": state.events,
                "latestLedger": state.latest_ledger,
            })
        }
        "sendTransaction" => {
            if let Some(tx) = request
                .get("params")
                .and_then(|params| params.get("transaction"))
                .and_then(Value::as_str)
            {
                state
                    .submitted
                    .lock()
                    .expect("submitted lock")
                    .push(tx.to_string());
            }
            // Long enough for concurrent settlements to overlap.
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            let reject = state
                .bad_sequence_replies
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok();
            if reject {
                let result = TransactionResult {
                    fee_charged: 0,
                    result: TransactionResultResult::TxBadSeq,
                    ext: TransactionResultExt::V0,
                };
                return Json(json!({ "jsonrpc": "2.0", "id": id, "result": {
                    "hash": MOCK_TX_HASH,
                    "status": "ERROR",
                    "errorResultXdr": result
                        .to_xdr_base64(Limits::none())
                        .expect("encode a transaction result"),
                    "latestLedger": state.latest_ledger,
                    "latestLedgerCloseTime": "0",
                }}));
            }
            json!({
                "hash": MOCK_TX_HASH,
                "status": "SUCCESS",
                "latestLedger": state.latest_ledger,
                "latestLedgerCloseTime": "0",
            })
        }
        "getTransaction" => json!({
            "status": *state.transaction_status.lock().expect("status lock"),
            "txHash": MOCK_TX_HASH,
            "latestLedger": state.latest_ledger,
        }),
        other => json!({
            "error": { "code": -32601, "message": format!("mock RPC has no method {other}") }
        }),
    };
    Json(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

/// Encodes a `DiagnosticEvent` for a SEP-41 `transfer` of `amount` from
/// `from` to `to` on `asset_contract`, in exactly the shape the live Stellar
/// host emits and `verify_transfer_effects` accepts. Used to make the mock
/// RPC's simulation report the balance change the facilitator expects.
pub(crate) fn transfer_event_xdr(
    asset_contract: &Address,
    from: &Address,
    to: &Address,
    amount: i128,
) -> String {
    let ScAddress::Contract(ContractId(asset_hash)) = asset_contract else {
        panic!("asset_contract must be a contract address");
    };
    let topics: VecM<ScVal> = vec![
        ScVal::Symbol(ScSymbol(
            "transfer".try_into().expect("\"transfer\" fits ScSymbol"),
        )),
        ScVal::Address(from.clone()),
        ScVal::Address(to.clone()),
    ]
    .try_into()
    .expect("three transfer topics fit VecM");
    let event = DiagnosticEvent {
        in_successful_contract_call: true,
        event: ContractEvent {
            ext: ExtensionPoint::V0,
            contract_id: Some(ContractId(asset_hash.clone())),
            type_: ContractEventType::Contract,
            body: ContractEventBody::V0(ContractEventV0 {
                topics,
                data: ScVal::I128(Int128Parts {
                    hi: (amount >> 64) as i64,
                    lo: (amount & (u64::MAX as i128)) as u64,
                }),
            }),
        },
    };
    event
        .to_xdr_base64(Limits::none())
        .expect("encode a diagnostic event")
}
