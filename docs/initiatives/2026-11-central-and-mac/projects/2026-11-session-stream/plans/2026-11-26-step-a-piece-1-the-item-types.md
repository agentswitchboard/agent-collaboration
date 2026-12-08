# Step A, piece 1 · The item types, in the session payloads crate

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 26 November 2026, 20:01 EST. Deliverable: session-stream DEL-11. This piece is types, their strict reading and writing, and fixed examples. **Nothing is served, exported or wired to an agent.** Those are later pieces.

## Read first, in full

1. `../step-a-the-typed-item.html`: sections "The item, proposed" (the two code blocks are the design), "Four choices" (D13 to D16, decided) and "The rules of step A" (R21 to R27 with their cases). The cases are what your tests show.
2. `../../2026-11-mac-side/del-11-read-slice.html`: "The three crates" and "The rules, decided" (version and shape; positions as decimal text).
3. In the code at `origin/main`: all of `crates/switchboard-session-payloads` (87 lines, its `object_reader.rs`, its `tests/`), and `crates/switchboard-session-calls/src/position_number.rs` and `lib.rs` for this repository's wire form.
4. `AGENTS.md`. No Python. Build only in your worktree's own `target`; no `CARGO_TARGET_DIR`.

## Where

Implementer's worktree, a new branch `feat/session-item-types` from `origin/main` (`f12b3f853`). In existing `crates/switchboard-session-payloads`, add modules beside `lib.rs`, each under 600 lines and named for what it holds, for example `session_item.rs`, `tool_call.rs`, `item_identifiers.rs`, `usage_reading.rs`. Re-export the public types from `lib.rs`. Change nothing in any other crate except what the dependency rule below needs.

## The types

Exactly the two code blocks on the step A page, with these rulings where the page leaves the wire or a small type open. Where you think a ruling is wrong, stop and tell me; do not improve it silently.

**Wire form, as this crate and `switchboard-session-calls` already do it:** `camelCase`, `deny_unknown_fields` at every level, every enum an object tagged with `"kind"`, `JsonSchema` derived, a struct read strictly as an object (the crate's `deserialize_object`). Because every enum is tagged with `kind`, every variant has named fields:

| On the page | On the wire |
| --- | --- |
| `ItemBody::User(UserBody)`, `ItemBody::Session(SessionBody)` | `{ "kind": "user", "body": … }`, `{ "kind": "session", "body": … }` |
| `ItemBody::Assistant { group, body }` | `{ "kind": "assistant", "group": { "id", "order" }, "body": … }` |
| `AssistantBody::ToolCall(ToolCall)` | `{ "kind": "toolCall", "call": { … } }` |
| `SessionBody::Usage(UsageReading)` | `{ "kind": "usage", "reading": { … } }` |
| `FileDiff::UnifiedPatch(String)` | `{ "kind": "unifiedPatch", "patch": "…" }` |
| `RawInput::Value(serde_json::Value)` | `{ "kind": "value", "value": <any JSON> }` |

**Identifiers, in this crate** (they are part of the item, not shared with Central): `ItemId`, `TurnId`, `GroupId`. Each a checked text: not empty, at most 256 bytes, no control characters; a typed error for each refusal. `ItemOrder`: a `u64` written as decimal text with the same rules as `IssuedPosition` (no leading zero, exact, refused above `u64`). The two crates may not depend on each other, so the small parser is written again here; say so in your hand-back and I will rule on sharing it.

**Small types the page names in comments:**

- `ToolKind`: `Read, Edit, Delete, Move, Search, Execute, Think, Fetch, Other`.
- `FileLocation { path: String, line: Option<u32> }`. `LineRange { first_line: u32, line_count: u32 }`, first line counted from 1, both refused at 0.
- `SearchOver`: `FileNames, FileContents, Web`.
- `FileChangeKind`: `Added, Changed, Removed, Moved { from: String }`.
- `PlanEntry { text: String, state: PlanEntryState, priority: Option<PlanEntryPriority> }`; states `Pending, InProgress, Completed`; priorities `High, Medium, Low`.
- `UsageReading { metric: UsageMetric, scope: UsageScope, amount: UsageAmount }`. `UsageMetric`: `ContextUsed, InputTokens, OutputTokens, ReasoningTokens, CacheReadTokens, CacheWriteTokens, Cost, Other { source_name: String }`. `UsageScope`: `Turn, Session`. `UsageAmount`: `Count { value, capacity: Option }` with both as decimal-text `u64`, or `Money { amount: String, currency: String }` with the amount as decimal text exactly as reported.
- `BoundedText { text: String, cut: bool }`. This crate does not cut anything; whoever builds an item decides the limit. An absent `Option<BoundedText>` and `null` are both "not reported"; write it absent.

**One dependency:** `RawInput::Value` needs `serde_json` as a normal dependency of this crate (it is a dev-dependency today). Add it, and change the workspace's dependency rule for this crate in the same commit so the architecture check states it. **Stop and tell me if** that check cannot express it, or the crate's wasm or schema builds object.

**Not in this piece:** any function that builds an item from an agent's message; any limit or cutting; the fallback for an older version (there is one version; the `Other` variants are the shape it will use); watch records; the export tool.

## Proof

Tests in the crate's existing integration test form: fixed literal JSON on one side, a value built in Rust on the other, compared both ways. One named test per case below; each is a case of a rule on the step A page.

1. A shell tool call that completed: command, folder, output, exit code 0 (R22, R23).
2. A file change with old and new text, and one with only a path and no content (R22).
3. A tool the Router does not recognise: `Other` with a raw value; and `TooLarge` with a byte count and no value (R22).
4. `NotReported` action is not the same wire as an empty input (R22).
5. Running with output so far; failed with message, output and exit code; declined with a message; "completed" whose output is an error text (R23).
6. "None reported" (field absent) against "reported empty" (`text: ""`), and `cut: true` (R23).
7. Two assistant groups in one turn, each item under the right group; a group whose only item is a tool call (R21).
8. A session notice with no group; a user message (R21).
9. A tool call written under a user's or a session's body is refused when read (R21).
10. An unknown field is refused at each level: item, body, group, call, action, state (version and shape).
11. `ItemOrder` above JavaScript's safe integer limit reads exactly; `"007"`, `""` and a number in place of text are refused with the typed error (positions).
12. Each identifier's refusals: empty, too long, a control character.
13. An `Other` assistant item and an `Other` session item keep id, turn, place and group (R26).
14. A plan with three entries in order; a usage reading of each amount kind.

**Wrong builds the Verifier makes on its own copy,** each of which must turn a named test red: a reader that lets an unknown field through at one level; `ItemOrder` read through a JSON number; `null` output read as "reported empty"; a tool call accepted under a user's body; `TooLarge` that also carries a value.

**Checks to run and report with commands, counts and exit codes:** `cargo fmt --check`; `cargo clippy -p switchboard-session-payloads --all-targets -- -D warnings`; `cargo test -p switchboard-session-payloads`; the workspace architecture check that covers this crate's dependencies, and the module-cycle check from `AGENTS.md`. No workspace-wide run.

## Hand-back

- **Implementer** (`01a2154f-c77e-7c80-b8ac-d355663f2dfb`): commit locally on the branch, do not push. Tell the Verifier the frozen commit. One message to the Lead: the commit, the files and their line counts, each ruling you applied or questioned, the commands with their results, and anything on the page you could not build as written. Nothing here is user-facing, so no version step; say so if you disagree.
- **Verifier** (`01a2154f-daf8-7281-8b74-f7273bc5f588`): first read this brief and the page and send me, before the candidate exists, anything in the proof that a wrong build could pass. Then, on the frozen commit in your own worktree: run the checks yourself, make the five wrong builds, and report each test that went red or stayed green, with paths to raw output. Do not change product files on the branch.
- This repository is public: no home path, hostname, session id or person's name in code, comments, tests or commit messages.

## Proof, added after the Verifier's challenge · 20:04 EST

The Verifier read the brief before any candidate and showed where a wrong build could pass. All of it is accepted. These are part of the proof, beside the fourteen cases above.

**Form of every example test:** a fixed raw UTF-8 JSON literal, the value built in Rust, and both directions asserted: the literal reads to the value, and the value writes to exactly those bytes (compact, fields in declaration order). Not two `serde_json::Value`s compared. A refusal test holds every other field valid and asserts the intended error and its location, so an unrelated invalid sibling cannot count as the red.

**Rulings the challenge asked for:**

- `"output": null` reads to "not reported" and is written back absent. `{"text":"","cut":false}` stays "reported, empty".
- `RawInput::Value` holds any JSON, `null` and `{}` included; equality is `serde_json`'s, not the original bytes. A number `serde_json` cannot hold exactly is a known limit of this piece: say so in a doc comment and in your hand-back, and I will rule if the consumer needs more.
- `ItemOrder` `"0"` is valid, as it is for `IssuedPosition`.
- An unknown `kind` at any tagged enum is refused. That is a different thing from a valid explicit `Other`. Nothing looks inside `RawInput::Value` for unknown fields.

**Cases added:**

1. **Whose item (R21):** a setting change under the session; thinking refused under a user's body and under the session's; a tool call refused under both; an assistant body with no group refused. An assistant tool item read on its own, with its full group id and order and no other item present.
2. **Actions (R22):** one exact example each for file read (with and without a line range), search over each of the three places, fetch, sub-agent (with and without a child session), a unified patch, and a move with its source path; `locations` and `sourceName` present in at least one and asserted. `LineRange` refused with first line 0 and with count 0. Three different wires kept apart: the whole action `NotReported`; `Other` with input `NotReported`; `Other` with an explicit empty value. `TooLarge` with a value injected is refused at that field.
3. **States (R23):** `Pending`; a field that does not belong to a state is refused: a message on completed, an exit code or output on declined.
4. **Strictness, deeper:** an extra key and a positional array in place of an object, for each nested struct (bounded text, file location, line range, file change, plan entry, usage reading, group place) and each nested tagged enum (raw input, diff, usage amount), and for a sub-agent's child session.
5. **Numbers and ids:** `9007199254740993` exactly; `"0"`; the largest `u64`; one above it; a sign, a fraction, a non-ASCII digit; a JSON number in place of text, for `ItemOrder` and for both count fields of a usage amount. An id of exactly 256 bytes accepted; a multibyte id that is over 256 bytes while under 256 characters refused; each refusal's typed reason asserted from the parser and from the wire. A money amount with trailing zeros kept exactly.
6. **Fallback shape (R26):** a tool call whose action is `Other` while its state is completed, and another failed, each with non-empty output, so a shape that drops the known result is caught.
7. **Schema:** the derived JSON schema says text for every decimal field and an object tagged `kind` for every enum.

**Held, as the Verifier noted:** where an item's place and id come from and whether they stay the same (R24, R25) are step B; the export, one revision and the stale-export check (R27) and the consumer's own run (V12) are the next piece.

## Ruling during the build · 20:22 EST · a money amount is checked text

Found by the Verifier at the first frozen commit `6c8c69a5`: `UsageAmount::Money` accepted any string as its amount. The brief said "decimal text exactly as reported" and gave no grammar; the omission was mine. Ruled, as one new commit on top:

- **The amount** is a checked text type: one or more ASCII digits, optionally a point and one or more ASCII digits; no sign, no exponent, no spaces; no leading zero in the whole part except a single 0; at most 40 bytes; kept exactly, so trailing zeros stay.
- **The currency** is a checked text: not empty, at most 16 bytes, no control characters.
- Typed refusals for each, asserted from the parser and from the wire. Refused in tests: `"not-money"`, `""`, `"-1.00"`, `"1e3"`, `"01.5"`, `"1."`, `".5"`, a JSON number in place of the text, an empty currency.
- One more wrong build for the Verifier: a reader that accepts any string as the amount must turn the `"not-money"` test red.

Whoever builds an item from an agent's report (step B) turns the agent's number into this text; that is not this piece.

## Rulings from my read of the candidate · 20:35 EST

Read by me at `ba93f4d39` (second commit): every product file of the crate (`object_reader.rs` with its two macros, `decimal_count.rs`, `item_identifiers.rs`, `money_reading.rs`, `usage_reading.rs`, `session_item.rs`, `tool_call.rs`, `lib.rs`), the dependency rule change and its new test, the test helpers and the head of the example tests. The types are the design. Two corrections, both mine:

1. **Every `u64` on this wire is decimal text.** `RawInput::TooLarge.bytes` was a JSON number; the TUI side has already had to work around numeric 64-bit values. In the second commit: one `DecimalCount` type, used by the usage counts and by `bytes`; `ItemOrder` wraps it.
2. **An enum with no fields in any variant is one camelCase string.** My rule "every enum an object tagged `kind`" produced `"kind":{"kind":"execute"}` for a tool's kind. Corrected rule: `ToolKind`, `SearchOver`, `PlanEntryState`, `PlanEntryPriority` and `UsageScope` are strings; every enum in which any variant has fields stays an object tagged `kind`, its unit variants included. A third commit. An unknown string, an object and a number in its place are each refused; the schema says a string with exactly the listed values. One more wrong build for the Verifier: a reader for those five that accepts an unknown string.

**Noted for the next piece, not changed here:** the payloads crate repeats the calls crate's small decimal parser because the two may not depend on each other. Sharing it means a home both may use; the identifier crate is Central's and I will not add to it for this without reading its builds. Left as two copies with one grammar, tested in both.

## The Lead's acceptance · 20:43 EST · pull request 458

**Claim accepted:** the typed session item exists in `switchboard-session-payloads` as designed on the step A page, with the wire rules of this brief and its rulings, and with examples and refusals proven by tests. Nothing is served, exported or wired. Branch `feat/session-item-types`, three commits, head `15fc43366b5c7425fe465b156b64a680fcfbab0d` on `f12b3f853`; 19 files, 1,984 lines added, 5 removed.

**What I read myself:** every product file of the crate at the second commit (`object_reader.rs` and its macros, `decimal_count.rs`, `item_identifiers.rs`, `money_reading.rs`, `usage_reading.rs`, `session_item.rs`, `tool_call.rs`, `lib.rs`, `Cargo.toml`), the dependency rule change and its test, the test helpers, the list of example tests and the first two in full; and the third commit's whole product diff (the third macro and the five enums it is applied to). I walked the money grammar by hand against the nine refused inputs.

**What I did not read line by line:** the test files beyond their helpers, names and two examples (1,170 lines). They are covered by the Verifier's eight wrong builds, each of which turned a named test red.

**Independent observation (Verifier `01a2154f-daf8-7281-8b74-f7273bc5f588`, its own worktree, final commit):** format, clippy with warnings denied, tests 38 passed and 0 failed, wasm check, dependency rule 7 of 7; eight wrong builds each red; source restored and the suite green again. Its own module-cycle run was still going when I pushed; the Implementer's passed (1 of 1, no cycle in this crate), and the hosted checks run it again.

**Before pushing:** 2,003 added lines and the three commit messages scanned for home paths, hostnames, session ids, emails and secret markers; none.

**Stored data, public interfaces, versions:** no migration, no SQL, no served interface, no schema snapshot of a served type changes. Not user-facing, so no version step.

**Risk of merging today:** low. The types are private and unused. The worst case is a wire form the consumer dislikes, found before anything is exported; it would cost a change to these files and their literals.

**Unverified, said plainly:** the consumer has not decoded anything (the export is the next piece); no agent fills these types yet (step B); `serde_json`'s number limits apply inside a raw input.

## Merged · 21:08 EST

Pull request 458 merged to main as `0e506e12ba411df3aed6a9eb0c968d455aac42fb` at 21:08 Eastern (squash). Hosted checks at `15fc43366`: 11 passed, 2 skipped by design; merge state clean; no comments, reviews or threads. `gh pr view` confirms state MERGED and the merge commit; `origin/main` is that commit; version still 0.1.166; no tag, no release. The Verifier's own module-cycle run also passed before the merge. Typed record: two of step A's five tasks closed, candidate set to the merge commit. Still open on step A: the fallback (needs a second version to exist), the published examples and the export (the next piece).
