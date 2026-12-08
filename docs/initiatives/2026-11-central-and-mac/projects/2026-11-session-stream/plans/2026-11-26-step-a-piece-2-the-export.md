# Step A, piece 2 · The item's time, and the published contract of the session payloads

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 26 November 2026, 22:29 EST. Deliverable: session-stream DEL-11, its tasks "written examples" and "the item joins the export". Nothing is served.

## Why, and what was read

The typed item is on main (pull request 458, `0e506e12b`). Its consumer verified it and asked one thing of the export: that it carry the validation rules themselves, so they stay in the Router and are not copied by hand into the client. Evidence gathered tonight and read by me in its summary, its inventory of this repository's exports, its section on the read crates and its section on the TUI's generator: `../evidence/2026-11-26-export-evidence.md`. What it shows:

- **This repository already has a house form for a JSON Schema export:** tracked files `contracts/<RustType>.schema.json` beside the crate, written by a test under an update flag, compared when the flag is absent, with example files beside them. `fleet-identity-protocol` and `collaboration-central-core` both do it. The read slice's design of 22 November asked for a separate generator tool and an outside crate with its own lockfile; **I am ruling for the house form instead.** It meets what that design wanted (the schema is not made by the MCP server) with a pattern two crates already use.
- **Today's derived schemas say only "string"** for `ItemOrder`, `DecimalCount`, the identifiers and the money types, and say a line range may be 0.
- **The TUI's generator reads JSON Schema** and honours `pattern`, `minLength`, `maxLength`, `minimum`, `maximum`, `const`, `enum`, and a byte-length keyword `x-maxUtf8Bytes` that this repository's schemas already emit.

## The change, in `crates/switchboard-session-payloads` only

**1 · The item gains its time.** `Item` gets one more field: when the Router first saw the item. Set once by whoever builds the item; an update never changes it. In Rust a checked type of its own (milliseconds since the Unix epoch, refused above 9,007,199,254,740,991 so it is exact as a JSON number); on the wire `firstSeenAtMs`, a JSON integer. This is the one place a 64-bit quantity is a number and not decimal text, and the bound is why; say so in the type's doc comment. Every existing example gains the field.

**2 · Each checked type's schema states its rule,** by a hand-written `JsonSchema` implementation or the derive's attributes, whichever this version of `schemars` does correctly (the evidence has one working line of each):

| Type | The schema must say |
| --- | --- |
| `DecimalCount`, and through it `ItemOrder` | A string matching exactly the canonical decimal form of 0 to 18,446,744,073,709,551,615: no leading zero, and nothing above the maximum. An exact pattern, built by a small function and tested at 0, the maximum, the maximum plus one, a leading zero and 20 nines. `maxLength` 20 |
| `ItemId`, `TurnId`, `GroupId` | A string, `minLength` 1, the byte limit of 256 as this repository's schemas already state byte limits (`x-maxUtf8Bytes`), and no control characters in the form the house already uses for that |
| `MoneyAmount` | A string matching the grammar the reader enforces, `maxLength` 40 |
| `MoneyCurrency` | A string, `minLength` 1, 16 bytes at most, no control characters |
| `LineRange` | Both numbers at least 1 |
| The new time | An integer from 0 to 9,007,199,254,740,991 |
| The five fieldless enums | Exactly their strings (already so; keep the test) |

**3 · The contract is tracked beside the crate,** in the house form: `crates/switchboard-session-payloads/contracts/` with one `<RustType>.schema.json` for each root (`Item`, `LoadRequest`, `LoadQuery`), Draft 2020-12, written when an update flag is set and compared when it is not, structurally and byte for byte, as `fleet-identity-protocol` does. Read that crate's test and follow it; name the flag in the same style.

**4 · Examples are tracked beside the schemas,** written by the crate's own code from Rust values, never by hand: accepted examples and refused examples, each refused one with the path and reason the Rust reader gives. The set:

- every example the item's tests already assert (the shell call, the file changes, the unrecognised tool and the too-large input, each state, absent against empty output, two groups in a turn, a tool-only group, a session notice, a user message, the explicit "other" cases, a plan, each usage amount);
- for the consumer: `"0"` and the largest u64 accepted; a leading zero and an overflow refused; an identifier at the byte limit accepted, one over it by multibyte characters and one with a control character refused; `"0.0100"` accepted and invalid money text refused; a zero in a line range refused; a detail omitted, `null` and empty, with what each reads to;
- one raw input whose JSON has numeric keys named `sequence` and `epoch`, to show nothing inside a raw value is treated as a position.

**5 · Each accepted example is valid against the tracked schema and each refused example is not,** wherever JSON Schema can express the rule; where it cannot, the example says so in a field of the example file. Use the JSON Schema validator this workspace already has as a dev-dependency if there is one (the provider observation schema test validates examples). **If there is none, stop and tell me**; do not add one.

**6 · A manifest,** `contracts/session-read-contract.json`, written by the same test: the contract's name and version, the roots it holds, and the roots it does not hold yet (the inspect result, the load result, the watch's records and its end, which are not built). The revision is the commit a consumer copies from; the manifest does not repeat it.

**Not in this piece:** the calls crate's export; any served interface; the fallback for an older version; the watch's records.

## Stop and tell the Lead when

- The dependency rule for this crate would need a new normal dependency.
- An exact pattern for the u64 range cannot be made to agree with the reader on the five boundary cases.
- `schemars` cannot state one of the rules above in a way a plain validator honours.
- A tracked schema would differ between the native and the wasm build.

## Proof

1. The drift test: with the update flag absent, a changed type makes the comparison fail and names the file.
2. Every tracked example is produced from a Rust value and read back to the same value; every refused example is refused with the recorded path and reason.
3. Proof 5 above, with the count of rules JSON Schema could not express, each named.
4. **Wrong builds the Verifier makes on its own copy,** each turning a named test red: the decimal pattern loosened to allow a leading zero; the pattern allowing one above the maximum; the identifier's byte limit dropped from the schema; a line range's minimum set back to 0; the new time's maximum removed; a tracked schema edited by hand without the type changing.
5. Checks with commands, counts and exit codes: format; clippy with warnings denied for the crate; its tests; a `wasm32-unknown-unknown` check; the dependency rule's tests and the module-cycle check.

## Hand-back

- **Implementer** (`01a2154f-c77e-7c80-b8ac-d355663f2dfb`): new branch `feat/session-payloads-contract` from `origin/main`; commit locally, do not push, no amend. One message to the Lead: the commit, files and line counts, each ruling applied or questioned, commands and results, and the list of rules the schema could not express.
- **Verifier** (`01a21564-b12f-7d22-a22d-1b6a3d6df3b9`): first, before a candidate exists, send me anything in the proof a wrong build could pass. Then on the frozen commit in your own worktree: the checks, the six wrong builds, and for three examples of your choice an independent decode with a JSON tool of your own choosing to confirm the file says what its name says.
- Not user-facing: no version step. This repository is public: no home path, hostname, session id or person's name in code, comments, tests, examples or commit messages.

## Rulings on the Implementer's preflight stop · 22:31 EST

It stopped before editing, as the brief asks. Three rulings, all yes.

1. **The validator.** The workspace already declares `jsonschema` (default features off). The payloads crate takes it as a dev-dependency. The architecture policy for the read crates has a closed list, so it states this one exception exactly: this crate, dev kind, default features off; with a focused test that the calls crate is still refused and that a normal edge is refused for both. The lockfile changes with it. Scope beyond the crate: the policy file, its test, the lockfile.
2. **The byte limit.** `x-maxUtf8Bytes` is enforced only by a validator that registers it, as `fleet-identity-protocol`'s test support does. The contract test registers it the house way. The manifest says that a plain validator does not enforce the byte limit and that the consumer's generator does.
3. **A number written as 1.0.** A JSON Schema integer accepts it; the Rust reader refuses that token. Recorded in the manifest's list of what the schema cannot express, with one refused example that says so.

## Proof, added after the Verifier's challenge · 22:37 EST

The Verifier (`01a21564-b12f-7d22-a22d-1b6a3d6df3b9`) read the plan, the merged types and the house validator before any candidate, and sent eight points. All eight are taken. Points 1 to 6 sharpen the proof above; 7 and 8 needed a ruling. Where this section and the Proof section differ, this one governs.

**A · What a wrong build must not be able to pass (points 1 to 6)**

1. **Meaning and drift are proven apart.** The five schema wrong builds (leading zero, one above the maximum, the byte limit dropped, a line minimum back to 0, the time's maximum removed) are judged by named tests that validate against the schema generated in that run, so a stale tracked file cannot be what turns them red. The sixth (a tracked schema edited by hand) is the drift case alone: update flag absent, the failure names the file. With everything restored, the manifest and the example set are also compared for drift: root names, the roots not held yet, the contract version, and the list of examples.
2. **The expected list of examples is written by hand in the test,** not derived from what the generator wrote. A generator and its expectation that share one omission prove nothing.
3. **Decimal text.** `type` and `maxLength` 20 are each asserted on their own, because the exact pattern hides a lost `maxLength`. Each use is exercised from a real `Item`: item order, a group's order, a usage count and its capacity, the byte count of a too-large input. Accepted beyond the five: one value of each shorter digit length that matters, and the 20-digit values just under the maximum, including the maximum less one. Refused beyond the five: empty, a sign, a non-ASCII digit, a trailing line feed. The oracle is the checked Rust parser or an independent lexical rule, never the function that builds the pattern. State how the pattern treats a final line terminator under the validator in use.
4. **Identifiers.** For each of `ItemId`, `TurnId`, `GroupId`, inside an otherwise valid `Item` with that one field varied: `minLength` 1; the 256-byte limit with printable multibyte text whose character count is under 256, at the limit accepted and over it refused, so dropping the byte keyword really turns the wrong build green without the registered keyword; control characters refused across the classes the Rust rule names (tab, line feed and NUL from C0; DEL; one from C1). One accepted example with ordinary printable space and punctuation, so a stricter borrowed pattern is caught. The byte keyword is asserted present, validated with the registered extension, and shown to be the thing that refuses: the over-limit case passes a plain validator and fails the registered one.
5. **Money.** Amount: 40 ASCII characters accepted and 41 refused; `"0.0100"` keeps its precision; refused are a leading zero, an empty side of the point, a sign, an exponent, a non-ASCII digit and a trailing line feed. Currency: empty refused; 16 bytes accepted and over 16 refused using multibyte text (eight and nine two-byte letters); the same control classes as identifiers refused; an ordinary printable currency name that is not three letters accepted. Each keyword asserted on its own, in the place the currency really sits in an `Item`.
6. **Line range.** Two refused examples, one with only the first line at 0 and one with only the count at 0, each beside its accepted companion. Both minimums are 1 and the existing 32-bit maximums stay.
7. **The time.** `firstSeenAtMs` is required with no default; a JSON integer; 0 and 9,007,199,254,740,991 accepted; absent, `null`, a string, a negative, a fraction and the maximum plus one refused; the schema's minimum and maximum asserted exactly. `1.0` and `1e0` are the lexical exception of ruling 3 above, counted as a parse-level rule and not as a schema refusal. **"Set once" is not proven by this piece and must not be claimed:** nothing in this crate updates an item. The rule lives in the type's doc comment; the guarantee belongs to whoever keeps items (the kept view's writer in step C, which writes the time on insert and never on update), and the hand-back lists it as not observed yet. Do not add an update path to prove it.
8. **The five enums in the tracked roots.** Besides the existing exact-choice test, the tracked `Item` schema's reachable subschemas show the same five sets, and for each a real `Item` with that one field set to an unknown string is refused.
9. **Absent, null, empty.** Absent and `null` read to the same value and may write as absent; empty stays empty. Compare typed values and the expected canonical output; do not require the bytes of a `null` input to survive.
10. **Raw input.** The numeric `sequence` and `epoch` keys sit under the raw value variant, come back unchanged, and the example says in words that they are ordinary JSON numbers inside a raw value, unlike the item's own order which is decimal text. Duplicate keys and number spellings inside raw JSON are the JSON parser's concern and are named as such, not as schema rules.

**B · Rulings**

- **Point 7, the identifiers the load roots bring with them.** `LoadRequest` and `LoadQuery` reach checked types of `workspace-ids` (a session operation id, a session id). Their schemas are what that crate publishes today. This piece does not edit `workspace-ids`: the grant is this crate, plus the three files of ruling 1 above. Each inherited type is listed in the manifest under its own heading, **inherited, not restated here**, with what its schema says and what its Rust reader additionally refuses (for example a canonical UUIDv7; non-empty, a byte limit, no NUL). No sentence anywhere may say the tracked roots state every reader rule. The Implementer sends me that list in the hand-back; closing those gaps is its own piece in `workspace-ids`.
- **Point 7, the two builds.** A `wasm32-unknown-unknown` check shows the crate compiles there and nothing more. Byte identity of the export between targets is claimed only if shown: either the schema is built from nothing that varies by target (say what was checked: no pointer-width type, no `cfg` on target in the crate or in a schema implementation), or the files are produced on both and compared. Otherwise the hand-back says "compiles for wasm; identity not shown".
- **Point 8, the validator's policy exception.** Already ruled (ruling 1 above) and confirmed against the Verifier's reading of `workspace_boundaries.rs`: the exception is this crate, dev kind, default features off, and nothing else. The policy test carries wrong-policy controls: the calls crate with the same dev edge is refused; a normal or build edge is refused for both crates; the dev edge with default features on is refused.
- **Examples carry their address.** Each refused example names the root, the JSON path and the reader's reason.

**Why the validator's exception is mine to make, and the Host's layer list is not.** Shortly after this section I withdrew a ruling on another piece that would have added an entry to the layer table (`crate_layer_policy.rs`): that table is the owner's crate structure between workspace crates, and it is never edited to make a change fit. The list changed here is a different thing. It is the closed dependency list of this project's own two read crates (`SESSION_READ_CRATES` and `allowed_session_read_dev_dependencies` in `workspace_boundaries.rs`), written by this project in pull request 358 to hold the design's rule that these crates carry no logic and stay small and wasm-clean, and already changed once by it in pull request 458. A registry validator used in tests only, with default features off, keeps that rule: nothing ships with it and the wasm build does not see it. No edge between workspace crates changes. It is listed for the owner in the work log as a choice I made.

## Acceptance by the Lead · 27 November 2026, 00:11 EST

Accepted at `44abaac5ce94d26a43da0b1bf647cb95ced9d12a` (pull request 461), against this brief with its added proof section.

- **Read by me:** every source change (`first_seen_at_ms.rs`, the decimal pattern builder, the identifier and money schema rules, the line range), the policy exception and its wrong-policy controls, the manifest, the three example files, and every test file at `96c89b909`; then the one-line fixture change `cc0913634` and the canonical-writer fix `44abaac5c`.
- **Corrections I asked for after reading:** camelCase metadata keys in the refused examples; a control character the file shows (U+0001) where an invisible U+009F stood; numbers a JavaScript parser holds exactly in the tracked raw example.
- **Verifier** (`01a21564-b12f-7d22-a22d-1b6a3d6df3b9`): its eight pre-build points taken; at `cc0913634`, 50 tests, eight wrong builds each red at its named assertion (six schema or drift, a default on the time, an extra contract file), three files decoded independently, wasm renderer bytes equal to native; at `44abaac5c`, 51 tests in both a package-only build and one with `preserve_order` unified in, the nine tracked files unchanged, and a wrong build with the sort removed that is green package-only and red unified.
- **What the hosted checks caught that none of us had:** on the first push the workspace job failed with "Item.schema.json: contract byte drift". `agent-client-protocol-schema` turns on `serde_json`'s insertion-order feature, so in a workspace build the files printed in a different key order than in the package-only build we had all used. The writer now sorts keys before writing, as the house export does; a permanent test covers it. My brief's proof list had not asked for the unified build; it should have.
- **Hosted checks at `44abaac5c`:** 11 passed, 2 skipped (cache pruning and the proof job).
- **Not shown by this piece, and said so in the manifest or the README:** "set once" for the first-seen time (it belongs to whoever keeps items); a plain validator does not enforce the byte limit; JSON Schema accepts `1.0` where the reader refuses it; the identifier schemas inherited from `workspace-ids` are looser than their readers; the six schema wrong builds were run package-only; no client generator has been run against the export; nothing is served.
- **Risk of merging today:** tests, tracked files and one required field on a type nothing constructs outside this crate's tests yet. The worst case is a client that built against pull request 458's item without `firstSeenAtMs`; the one consumer asked for the field and pins the export before regenerating.
