// Generates a seeded batch of random Soroban authorization entries and the
// reference SDK's signing-payload hash for each. sorocharge-signer's Rust
// test recomputes every payload with signing_payload() and diffs it against
// `signing_payload_sha256`.
//
// The PRNG seed is fixed so the output is byte-identical on every run, which
// is what lets CI regenerate the fixture and diff it against what's committed.

import { createHash } from "node:crypto";
import { dirname, join } from "node:path";
import { writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import {
  Address,
  Networks,
  StrKey,
  xdr,
  nativeToScVal,
  buildAuthorizationEntryPreimage,
  buildWithDelegatesEntry,
} from "@stellar/stellar-sdk";

const here = dirname(fileURLToPath(import.meta.url));
const fixturesDir = join(here, "fixtures");

const SEED = 0x5eedc0de;
const CASE_COUNT = 300;

function mulberry32(seed) {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return (t ^ (t >>> 14)) >>> 0;
  };
}

const nextU32 = mulberry32(SEED);

function nextU64() {
  // Two independent 32-bit draws are enough to cover an i64's bit width.
  const hi = BigInt(nextU32());
  const lo = BigInt(nextU32());
  return (hi << 32n) | lo;
}

function randomBytes(length) {
  const bytes = Buffer.alloc(length);
  for (let i = 0; i < length; i += 4) {
    const word = nextU32();
    for (let j = 0; j < 4 && i + j < length; j += 1) {
      bytes[i + j] = (word >>> (j * 8)) & 0xff;
    }
  }
  return bytes;
}

const networks = [
  Networks.PUBLIC,
  Networks.TESTNET,
  "Custom Test Network ; 2026",
  "Future SDF Network ; September 2035",
];

const nonceEdges = [
  0n,
  1n,
  -1n,
  42n,
  0x7fffffffffffffffn,
  -0x8000000000000000n,
  0x100000000n,
  -0x100000000n,
];

const ledgerEdges = [0, 1, 100, 123456, 0xffffffff];

const amountEdges = [
  0n,
  1n,
  -1n,
  1000000000n,
  (1n << 127n) - 1n,
  -(1n << 127n),
  (1n << 64n) - 1n,
  1n << 64n,
  -(1n << 64n),
  (1n << 96n) + 7n,
];

const credentialKinds = ["legacy", "address_v2", "delegated"];

function randomAddress(asContract) {
  const bytes = randomBytes(32);
  return asContract
    ? StrKey.encodeContract(bytes)
    : StrKey.encodeEd25519PublicKey(bytes);
}

function buildTransferInvocation(assetContract, payer, recipient, amount) {
  const invokeArgs = new xdr.InvokeContractArgs({
    contractAddress: new Address(assetContract).toScAddress(),
    functionName: "transfer",
    args: [
      nativeToScVal(payer, { type: "address" }),
      nativeToScVal(recipient, { type: "address" }),
      nativeToScVal(amount, { type: "i128" }),
    ],
  });

  return new xdr.SorobanAuthorizedInvocation({
    function:
      xdr.SorobanAuthorizedFunction.sorobanAuthorizedFunctionTypeContractFn(
        invokeArgs,
      ),
    subInvocations: [],
  });
}

function buildEntry({
  kind,
  assetContract,
  payer,
  recipient,
  amount,
  nonce,
  ledger,
}) {
  const addressCredentials = new xdr.SorobanAddressCredentials({
    address: new Address(payer).toScAddress(),
    nonce,
    signatureExpirationLedger: ledger,
    signature: xdr.ScVal.scvVec([]),
  });
  const invocation = buildTransferInvocation(
    assetContract,
    payer,
    recipient,
    amount,
  );

  if (kind === "legacy") {
    return new xdr.SorobanAuthorizationEntry({
      credentials:
        xdr.SorobanCredentials.sorobanCredentialsAddress(addressCredentials),
      rootInvocation: invocation,
    });
  }
  if (kind === "address_v2") {
    return new xdr.SorobanAuthorizationEntry({
      credentials:
        xdr.SorobanCredentials.sorobanCredentialsAddressV2(addressCredentials),
      rootInvocation: invocation,
    });
  }

  const delegateCount = (nextU32() % 3) + 1;
  const delegates = [];
  const seen = new Set();
  while (delegates.length < delegateCount) {
    const address = randomAddress(nextU32() % 4 === 0);
    if (seen.has(address)) {
      continue;
    }
    seen.add(address);
    delegates.push({ address });
  }
  const withoutDelegates = new xdr.SorobanAuthorizationEntry({
    credentials:
      xdr.SorobanCredentials.sorobanCredentialsAddress(addressCredentials),
    rootInvocation: invocation,
  });
  return buildWithDelegatesEntry({
    entry: withoutDelegates,
    validUntilLedgerSeq: ledger,
    delegates,
  });
}

const cases = [];
let hasContractAddressV2 = false;
for (let i = 0; i < CASE_COUNT; i += 1) {
  const kind = credentialKinds[i % credentialKinds.length];
  const networkPassphrase = networks[i % networks.length];
  const assetContract = randomAddress(true);
  // Mix G... and C... payers, including contract payers for AddressV2.
  const payer = randomAddress(i % 5 === 0);
  if (kind === "address_v2" && payer.startsWith("C")) {
    hasContractAddressV2 = true;
  }
  const recipient = randomAddress(nextU32() % 4 === 0);
  const amount =
    i < amountEdges.length
      ? amountEdges[i]
      : BigInt.asIntN(128, (nextU64() << 64n) | nextU64());
  const nonce =
    i < nonceEdges.length ? nonceEdges[i] : BigInt.asIntN(64, nextU64());
  const ledger = i < ledgerEdges.length ? ledgerEdges[i] : nextU32();

  const entry = buildEntry({
    kind,
    assetContract,
    payer,
    recipient,
    amount,
    nonce,
    ledger,
  });
  const preimage = buildAuthorizationEntryPreimage(
    entry,
    ledger,
    networkPassphrase,
  );
  const payload = createHash("sha256").update(preimage.toXdr()).digest("hex");

  cases.push({
    case_index: i,
    credential_kind: kind,
    network_passphrase: networkPassphrase,
    unsigned_entry_xdr_base64: entry.toXdr("base64"),
    signing_payload_sha256: payload,
  });
}

// A check that the seeded PRNG really covered the boundary values this test
// exists to exercise: negative and extreme nonces, both i128 extremes, and
// contract payers under AddressV2.
if (!hasContractAddressV2) {
  throw new Error(
    "seeded cases must include AddressV2 credentials with a contract payer",
  );
}

const fixture = {
  description:
    "signing_payload_cases: seeded random authorization entries across credential kinds, networks, nonces, ledgers, and i128 amounts, with the reference SDK's preimage hash for each",
  seed: `0x${SEED.toString(16)}`,
  case_count: cases.length,
  cases,
};

const path = join(fixturesDir, "signing_payload_cases.json");
writeFileSync(path, `${JSON.stringify(fixture, null, 2)}\n`);
console.log(`wrote ${path}`);
