# Build piece · Identifier schemas state the rules their readers already enforce

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 27 November 2026, 01:57 EST. Base: `origin/main` `b4326ec64183c3d67dbdaea2d22424b1a4d1f1eb`.

## Why, and what was read

A client that generates a validator from our published schemas accepts values the Router refuses. In `crates/workspace-ids/src/lib.rs` every UUIDv7 identifier's reader requires a canonical lower-case hyphenated UUIDv7, and `SessionId`'s reader requires 1 to 4,096 UTF-8 bytes with no NUL. The schemas say none of it, with one exception: `MachineId` carries the UUIDv7 pattern. A helper counted 32 of 33 identifier types whose schema is looser than its reader (`../evidence/2026-11-27-identifier-schema-gaps.md`). The session read contract on main lists two of them as inherited gaps.

Read by me at `b4326ec64`: the `workspace_identifiers!` macro and both conversion arms (lines 12 to 72), the invocation with `MachineId`'s pattern attribute (line 79), and `SessionId` with its reader (lines 139 to 160). The rest of the evidence (which files publish these schemas, which tests pin them) is the helper's reading; where it and the code differ, the code wins and you tell me.

**No reader changes.** No value that is read today is refused after this piece, and none refused today is read. Only the schemas change, to say what the readers already do.

## The change

1. **One pattern for every UUIDv7 identifier, stated once.** The pattern `MachineId` carries today becomes a named constant in `workspace-ids`, and the macro puts it on every identifier it declares. `MachineId`'s own attribute goes; its generated schema must come out **byte for byte as it is today** (pattern text, description, key order in every tracked file that holds it).
2. **`SessionId` states its rule in the house form** already published for the endpoint session id in the MCP snapshot: `minLength` 1, `maxLength` 4096, `pattern` `^[^\u0000]+$`, `x-maxUtf8Bytes` 4096. Not the item identifiers' pattern: that one refuses every control character and `SessionId`'s reader refuses only NUL.
3. **The tracked files that hold these schemas are regenerated** by their own tests under their own update variables, never by hand: the three schemas and the manifest in `crates/switchboard-session-payloads/contracts/` (`UPDATE_SESSION_READ_CONTRACT=1`), and `crates/collaboration-mcp/src/mcp_server/snapshots/main_success_schemas.json` (`UPDATE_MAIN_SUCCESS_SCHEMA_SNAPSHOT=1`).
4. **The session read contract's manifest stops listing these as gaps.** In `contract_manifest.rs` the `inherited` section says, for each inherited type, the rule its schema now states; and the assertions that today require the schema to accept a malformed operation id, an empty session id, an over-long one and one with NUL are turned round: the schema refuses each, as the reader does. The manifest's version stays 1: nothing a correct client sends or receives changes.
5. **A version step, as its own last commit:** the workspace version goes to the next unused one (0.1.167 unless main has moved), `Cargo.lock` with it, the published observation schema's version stamp regenerated under its update variable, and one entry in `RELEASE_NOTES.md` in the file's own voice. This piece changes schemas the installed Router advertises, so it is user-facing by the repository's rule. Nothing is released, tagged or installed.

## Stop and tell the Lead when

- `MachineId`'s schema changes by a single byte in any tracked file.
- Any tracked file other than these changes bytes: `workspace-ids/src/lib.rs` and its tests; the four files in the session read contract named above and `contract_manifest.rs` with the semantic tests; `main_success_schemas.json`; and the version step's files. In particular: no TypeScript export, no file under `fleet-identity-protocol/contracts`, `approval-request-protocol/contracts`, `central-link-protocol/contracts` or `collaboration-central-core/contracts`, and not `provider_observation.schema.json` apart from its version stamp.
- Under the validator this repository uses, the UUIDv7 pattern accepts a value with a trailing line feed. (If it does, the pattern needs the end-of-input guard the newer schemas carry, and that would change `MachineId`'s published bytes, which is a decision I make with the list of files in front of me.)
- A dependency would be added to `workspace-ids`, or its wasm build is affected.
- A test anywhere has to change for a reason other than a schema now refusing what its reader always refused.

## Proof

1. **Every identifier carries the rule.** A permanent test in `workspace-ids` lists the identifier types by hand (the list is the proof that none was forgotten; a type added later without being added to the list fails a count against the macro's invocation or is caught by review, say which) and asserts each generated schema is a string with exactly the constant pattern; `SessionId`'s has exactly the four keywords.
2. **The rule means what the reader means.** Where a validator already exists (the session read contract's tests): for `SessionOperationId` at its real place in `LoadRequest`, the schema's verdict equals the reader's for a valid id, an upper-case one, version 4, the wrong variant, no hyphens, braces, a trailing line feed, and empty; for `SessionId` at its real place: one byte, 4,096 bytes, 4,097 bytes by multibyte text whose character count is under 4,096 (so only the byte keyword can refuse it), empty, and NUL; a newline and a tab inside a session id are **accepted** by both.
3. **Nothing else moved.** `git diff --stat` against the base lists only the files named above; the Verifier compares the blob of every other tracked contract, schema, snapshot and TypeScript export with the base.
4. Checks with commands, counts and exit codes: format; clippy with warnings denied for `workspace-ids`, `switchboard-session-payloads` and `collaboration-mcp`; their tests **in a build with the workspace's features unified** (run them together with `vendor-protocol`, which is what turns on ordered JSON maps; tonight a byte-pinned file passed package-only and failed in the hosted workspace run) and package-only; the two MCP export-byte tests with no update variable; the session read drift test with no update variable; the architecture tests and the module-cycle check; the `wasm32-unknown-unknown` check of `workspace-ids` and `switchboard-session-payloads`.
5. **Wrong builds for the Verifier**, each turning a named test red: the pattern left off one identifier in the macro's output; the pattern's version digit loosened from `7` to `[0-9a-f]`; `x-maxUtf8Bytes` dropped from `SessionId`; `SessionId` given the item identifiers' stricter pattern (a newline must turn the parity test red).

## Hand-back

- **Implementer** (`01a21521-1238-7be3-bc6a-a36948bebd0f`): a new branch `fix/identifier-schemas-state-reader-rules` from `origin/main`; commit locally, do not push, no amend. The version step is the last commit and nothing else is in it. One message to the Lead: the commits, the files and line counts, commands and results, and anything you stopped on.
- **Verifier** (`01a21521-27a9-7253-8a85-7da203efaac3`): first, before a candidate exists, send me anything in this proof a wrong build could pass. Then on the frozen commit in your own worktree: the checks in both builds, proof 3, and the four wrong builds.
- This repository is public: no home path, hostname, session id or person's name in code, comments, tests or commit messages. No Python. Your worktree's normal `target` only.

## Proof, changed after the Verifier's first pre-build points · 02:00 EST

Taken as written; these govern where they differ from the Proof section.

1. **No hand-kept list.** Proof 1's assertion is generated by the macro from the same repetition of names that declares the identifiers, and called from one named test. A separate list or a fixed count can stay green when a type is added or left out; the same repetition cannot.
2. **The missing-pattern wrong build** drops the generated attribute for one identifier that is in no published file (`NotificationWindowItemId`), and the failure must name that type.
3. **`MachineId`'s bytes are compared as bytes, in place.** The pinned tree holds 14 `MachineId` schema nodes in 12 JSON files, and their key order differs by file (the three MCP nodes read description, type, pattern; the other eleven read description, pattern, type). The Verifier compares each node's raw text by file and JSON pointer in every changed file, and the blob id of every file that must not change. Equal JSON values, or two regenerated files agreeing with each other, are not enough.
4. **The unified build is one command.** Each of the three crates is run on its own, and then all three together with `vendor-protocol` in a single invocation; separate invocations do not unify features. The inverse feature tree of `serde_json`, with dev edges, is saved for both. (The MCP crate's tests already pull the ordered-map feature in through their own dev-dependencies, so the MCP crate alone is not the sorted-map control.)
5. **The trailing line feed is decided by a test, not by reading.** The Verifier's reading of the validator's source predicts the pattern as `MachineId` carries it refuses a trailing line feed, so no guard is asked for. The deciding test takes a valid operation id and the same value with a line feed appended, at `operationId` in both `LoadRequest` and `LoadQuery`, and asserts the reader's and the schema's verdicts literally. If they differ, that red is kept and it is a stop.
6. **Wrong builds fail at their own assertion,** with a reason that names the mutation, before any stale-file failure.

## Acceptance by the Lead · 27 November 2026, 02:35 EST

Accepted at `7193e842c86c5f2a2a1378765560509e33cc0ad4` (pull request 463; schema commit `25ebfcb7f`, then the version step to 0.1.167 as its own commit).

- **Read by me:** `workspace-ids/src/lib.rs` (the constant, the macro's attribute, the assertion generated over the same repetition, `SessionId`'s keywords), its test, the manifest test's cases, a regenerated schema, the manifest, the release note and the observation schema's stamp. The MCP snapshot compared between base and candidate with my own script: every difference is a `pattern` added to one of 22 UUID identifier definitions or the four keywords added to `SessionId`; nothing removed or altered.
- **Verifier** (`01a21521-27a9-7253-8a85-7da203efaac3`), frozen head, report at `tmp/2026-11-27-identifier-schemas/frozen-verification.md` in its worktree: both of its pre-build messages taken into this brief; each crate alone and one four-root run with `vendor-protocol` (217 passed); a trailing line feed refused on the operation id and the machine id in both load roots, so no end-of-input guard was needed; four wrong builds each red at its named assertion; 8,953 other tracked entries identical to the base; all 14 `MachineId` nodes byte-identical in place; readers byte-identical.
- **Hosted checks at that head:** 11 passed, 2 skipped.
- **Not shown:** that any outside client regenerates cleanly from the changed schemas (the TUI's Lead is told its pin moves); MCP clients that compare advertised schemas byte for byte will see a difference, which is the point of the version step.
- **Risk of merging today:** schemas only. The worst case is a strict client refusing a value locally that the Router would also have refused.
