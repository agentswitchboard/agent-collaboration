# Session payload tests

The integration target exercises the load request and query, the typed session item, the saved-event envelope, and the published session-read contract. The exact-byte fixtures compare literal JSON with Rust values. The schema-meaning tests exercise freshly derived schemas separately from the on-disk drift test.

- `item_cut_text` pins cut text: a cut carries `fullBytes`, whole text carries none, and `fullBytes` is never below the kept UTF-8 bytes (`"é"` with `"1"` is refused by the reader and accepted by plain JSON Schema).
- `reserved_seams` pins the required-but-emptyable `sender` on a user message and `requestId` on a saved event, and that `requestId` is not part of an item.
- `contract_read_calls` validates every published read-call example against its published schema and checks that every published read-call refusal is refused by it. `switchboard-session-calls` owns those types and writes their files; this crate holds the schema validator.
- `contract_typescript` generates `contracts/session-read-contract.ts` from every published schema, refuses a definition two roots publish differently, and stops on a schema keyword it does not translate.

## Covered contract files

The contract directory holds the roots of two crates. This crate writes `Item`, `SessionEventRecord`, `LoadRequest` and `LoadQuery`; `switchboard-session-calls` writes the twelve read-call roots (inspect, page, follow, search, waiting approvals and the load reply). Both generate schemas with the same settings.

- `contracts/<RustType>.schema.json` contains the Draft 2020-12 schema for each root.
- `contracts/<RustType>.fixtures.json` contains named canonical values serialized from Rust.
- `contracts/Item.reads.json` pairs accepted input with its expected canonical value.
- `contracts/<RustType>.negatives.json` gives each refused input's root, reader path and reason. `schemaExpressible` records schema parity, and `schemaException` names the gap when the schema accepts a token the reader refuses.
- `contracts/session-read-contract.json` names the version, the revision, every root and the crate that owns it, the inherited identifier rules with the roots that use each, and validation limits.
- `contracts/session-read-contract.ts` is the TypeScript generated from the schemas. `verification/tooling/session-read-contract` typechecks hand-written examples against it and compares them with the published fixtures.

Every fixtures, reads and negatives file is an envelope `{"examples": [...], "revision": ...}` whose revision equals the manifest's. The drift test reads every file back from disk and refuses a mismatched revision. Advance `REVISION` in `contract_manifest.rs` whenever a published type or example changes.

The validator registers `x-maxUtf8Bytes` for byte limits on text. The generated decimal pattern has an explicit end-of-input assertion. The semantic test verifies that a final line feed is refused.

Regenerate the tracked files after a deliberate contract change from the workspace root. The read-call exporter runs first so the TypeScript reads current schemas; run the second command again if it reports drift in the same pass.

```sh
UPDATE_SESSION_READ_CONTRACT=1 cargo nextest run --locked -p switchboard-session-calls --no-tests fail -E 'test(=contract_export::read_call_contract_artifacts_match_generation)'
UPDATE_SESSION_READ_CONTRACT=1 cargo nextest run --locked -p switchboard-session-payloads --no-tests fail -E 'test(contract_artifacts) | test(contract_typescript)'
```

With update mode absent the same test compares the fixtures and manifest and checks both the JSON structure and exact bytes of every file.
The refused timestamp fixtures retain Serde's error wording for negative, fractional and integral floating-point tokens. A change to that wording will fail the drift test.

```sh
cargo nextest run --locked -p switchboard-session-payloads --no-tests fail
```
