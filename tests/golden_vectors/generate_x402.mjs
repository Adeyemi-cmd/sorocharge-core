import { writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import {
  parsePaymentPayload,
  parsePaymentRequired,
  parsePaymentRequirements,
} from "@x402/core/schemas";
import { STELLAR_TESTNET_CAIP2, USDC_TESTNET_ADDRESS } from "@x402/stellar";

const referencePackage = "@x402/stellar";
const referenceVersion = "2.35.0";
const outDir = join(dirname(fileURLToPath(import.meta.url)), "fixtures");

// The reference parsers return a `safeParse` result; fail loudly if the
// reference implementation rejects a document.
const accept = (result) => {
  if (!result.success) {
    throw result.error;
  }
  return result.data;
};

const payTo = "GBHEGW3KWOY2OFH767EDALFGCUTBOEVBDQMCKU4APMDLQNBW5QV3W3KO";

// The Stellar `exact` scheme's requirements. Network and asset come from the
// reference package's own constants; the document is then run through the
// reference implementation's schema, so what is written is what the reference
// code accepts and emits.
const requirements = accept(
  parsePaymentRequirements({
    scheme: "exact",
    network: STELLAR_TESTNET_CAIP2,
    amount: "10000000",
    asset: USDC_TESTNET_ADDRESS,
    payTo,
    maxTimeoutSeconds: 60,
    extra: { areFeesSponsored: true },
  }),
);
const resource = {
  url: "https://example.com/weather",
  description: "Access to protected content",
  mimeType: "application/json",
};

const paymentRequired = accept(
  parsePaymentRequired({
    x402Version: 2,
    error: "PAYMENT-SIGNATURE header is required",
    resource,
    accepts: [requirements],
  }),
);

const paymentPayload = accept(
  parsePaymentPayload({
    x402Version: 2,
    resource,
    accepted: requirements,
    payload: { transaction: "AAAAAgAAAABfixture" },
  }),
);
const verifyRequest = {
  x402Version: 2,
  paymentPayload,
  paymentRequirements: requirements,
};

// Response bodies follow the reference package's `SettleResponse` and
// `SupportedResponse` types, which have no runtime schema.
const settlementResponse = {
  success: true,
  payer: payTo,
  transaction:
    "a1b2c3d4e5f6789012345678901234567890123456789012345678901234abcd",
  network: STELLAR_TESTNET_CAIP2,
  amount: "10000000",
};

const supportedResponse = {
  kinds: [{ x402Version: 2, scheme: "exact", network: STELLAR_TESTNET_CAIP2 }],
  extensions: [],
  signers: { "stellar:*": [payTo] },
};

const fixtures = {
  "x402_payment_required.json": paymentRequired,
  "x402_payment_payload.json": paymentPayload,
  "x402_verify_request.json": verifyRequest,
  "x402_settlement_response.json": settlementResponse,
  "x402_supported_response.json": supportedResponse,
};

await Promise.all(
  Object.entries(fixtures).map(([name, document]) =>
    writeFile(
      join(outDir, name),
      `${JSON.stringify({ referencePackage, referenceVersion, document }, null, 2)}
`,
      "utf8",
    ),
  ),
);
