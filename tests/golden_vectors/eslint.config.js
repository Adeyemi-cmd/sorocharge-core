import js from "@eslint/js";

export default [
  {
    ignores: ["fixtures/**", "node_modules/**"],
  },
  {
    files: [
      "generate.mjs",
      "generate_x402.mjs",
      "generate_mpp.mjs",
      "generate_payload_cases.mjs",
    ],
    languageOptions: {
      ecmaVersion: "latest",
      sourceType: "module",
      globals: {
        Buffer: "readonly",
        console: "readonly",
        URL: "readonly",
      },
    },
    rules: js.configs.recommended.rules,
  },
];
