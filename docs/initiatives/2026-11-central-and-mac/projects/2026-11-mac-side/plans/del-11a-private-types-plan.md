# DEL-11 part A: the private identifier, load request and position types

Written 22 November 2026 by the Mac Lead. It carries out the left column of
`../del-11-read-slice.html#cut` and is checked by V12 in `../design.ts`. The design decides; where this
plan and the page disagree, stop and tell the Mac Lead. The earlier `del-11-plan.md` is stale and is not
used. Source facts are from `origin/main` at `f000b1422`; re-check any line before relying on it.

## What this is, and what it is not

Types with their proof, in crates that hold no logic. **Nothing is exported, nothing is served, no
existing code is changed to use them, and no old shape is read.** The owner's rules in `AGENTS.md`
("Where This Repository Is Going") apply: clean start; no stand-in; no compatibility with today's tools.

Not in this part, and not to be sketched "for later": answers to a load, `WatchEnd`, `WatchRecord`,
`InspectResult`, the pending view, ids for a turn, an item or a call, any schema export, any MCP or
socket code.

## Structure and its invariants

| Crate | Holds | May depend on (normal) |
| --- | --- | --- |
| `workspace-ids` (exists, central's) | adds `SessionOperationId` | as today: serde, schemars, thiserror, uuid; specta only under its existing feature |
| `switchboard-session-payloads` (new) | `LoadRequest`, `LoadQuery` | `workspace-ids`, serde, schemars, thiserror |
| `switchboard-session-calls` (new) | `HistoryEpoch`, `IssuedPosition`, `FrameOrdinal`, `Continuation`, `WatchStart` | `workspace-ids`, `switchboard-session-payloads` only if a type needs it (today none does: then no edge), serde, schemars, thiserror |

Invariants, each with a test that fails on the wrong build:

1. **No value can be made up in these crates.** No clock, no random source, no `generate`, no `Default`
   for an id or a position. Construction is by checked conversion from text or, for numbers, from a
   checked integer.
2. **Strict reading.** Every struct refuses unknown fields. Every id refuses anything but canonical
   lowercase RFC UUIDv7 text. `HistoryEpoch` and `IssuedPosition` are u64 written as decimal **text**:
   a JSON number is refused, a leading zero is refused except the single text `"0"`, empty is refused,
   a value above `u64::MAX` is refused. `FrameOrdinal` is positive and bounded: zero is refused, the
   bound is one named constant, counting never wraps (a checked `next` returns a typed error at the bound).
3. **Refusals are Rust enums** (`thiserror`), one variant per reason, on every checked constructor
   (`TryFrom`/`FromStr`), and tests assert the exact variant there. No string reasons, no panics outside
   tests. On the wire these types use Serde's derive, as `SessionRef` already does, so a decode failure is
   the caller's deserializer error: wire tests assert that a bad value is refused and that the error
   carries the typed error's text, and that a bad shape (extra, missing, three-part) is refused naming
   the field. No separate typed decoder is added here: the protocol's own typed version and shape errors
   belong to the serving layer, which is held (ruled 22 November after the builder's preflight).
4. **Closed tagged unions.** `WatchStart` is `Fresh { target }` or `Resume { position }`, tagged on the
   wire by a `kind` field in camelCase, as the session event model already does (`session-event-model`); it has
   exactly one target either way.
5. **One declaration each.** The pair is `workspace_ids::SessionRef`, the Router's run is
   `workspace_ids::RouterRunId`. Neither is redeclared, wrapped or aliased. The wire field for the run
   inside a position is `routerRunId`.
6. **The three-part address cannot be read.** A pair with an extra `endpoint` field, at the top or
   nested inside a request or a position, is refused by the strict reader; a test shows it.

## Slices

Each slice builds and passes its own tests before the next starts. Commit per slice.

### 1. `SessionOperationId` in `workspace-ids`

- Add it to the existing `workspace_identifiers!` list with a doc comment: "One operation on a session,
  made by the caller before it sends, so a repeat can be recognised." Nothing else in the file changes.
- Tests in the existing `identifier_test.rs` pattern: accepted canonical text; refused upper case,
  version 4, wrong variant, braces, empty.
- **Wrong-build proof:** temporarily drop the version check in a local edit, see the version-4 test fail
  at its assertion, restore. Record the failing output in the hand-back; do not commit the weakening.
- Gate: `cargo test -p workspace-ids`; then central's builds that use the crate, unchanged: the wasm
  check and the export check CI runs (find the exact commands in `.github/workflows/ci.yml`, lines near
  165, 429 and 466, and run those, not approximations).

### 2. `switchboard-session-payloads` with the two load requests

- New crate, `publish = false`, workspace lints, `autotests = false` with an integration test target,
  following `crates/workspace-ids` and `crates/switchboard-session-events` for layout.
- `LoadRequest { target: SessionRef, operation_id: SessionOperationId }` and `LoadQuery` with the same
  two fields. Two distinct types, not one type with a flag: one starts work, one never does.
  camelCase on the wire, unknown fields refused.
- Tests: hand-written literal JSON for each reads to the expected value and writes back byte for byte;
  refused: an extra top-level field, an extra field inside `target`, a missing field, a `target` with
  three parts, a session id of 4097 bytes; accepted: a session id of exactly 4096 bytes.
- **Wrong-build proof:** remove `deny_unknown_fields` from one struct locally, see the extra-field test
  fail at its assertion, restore.

### 3. `switchboard-session-calls` with positions and the watch start

- `HistoryEpoch(u64)` and `IssuedPosition(u64)`: decimal-text serde as invariant 2. One shared private
  parser; the two types stay distinct so they cannot be swapped.
- `FrameOrdinal`: `NonZeroU32` inside, `FrameOrdinal::FIRST`, `checked_next() -> Result<Self, FrameOrdinalExhausted>`,
  bound `FrameOrdinal::MAX` as a named constant; on the wire a JSON number (it is small and per call).
- `Continuation { target: SessionRef, router_run_id: RouterRunId, history_epoch: HistoryEpoch, after: IssuedPosition }`.
- `WatchStart` as invariant 4.
- Tests: literal round trips; every refusal in V12's second case with its exact typed error; `checked_next`
  at the bound; a property test (Hegel, as `workspace-ids` uses it) that any u64 written is read back equal
  and that no text other than the canonical one reads to that value.
- **Wrong-build proof:** make the parser accept a leading zero locally, see the test fail, restore.

### 4. The build rules

- Register both new crates in the workspace architecture check
  (`crates/workspace-architecture-check/tests/integration/workspace_boundaries.rs`, the closed comparison
  near lines 427 to 445 and the declaration scanner near 383 to 413; `crate_layer_policy.rs` if the
  layer table needs entries). Allowed outgoing workspace edges: exactly those in the table above.
- Add the negative case the checker's existing pattern uses: a made-up edge from a new crate to a crate
  with logic is refused naming the edge.
- Run the module-cycle ratchet as `AGENTS.md` says; it must not grow.
- Gate for the whole part: `cargo fmt --check`; `cargo clippy` with `-D warnings` for the three crates
  and the architecture check, all targets; their tests; a real locked build (`cargo build --locked`) of
  the three crates; the Linux lint is CI's job, so say it was not run locally.

## Rules for the builder

- All Rust through `scripts/cargo_debug_signing_runner.sh`. Narrowest package scope. No workspace-wide
  build. Check free disk before building.
- No file over 1,000 lines. Names say what the thing is. Doc comment on every public type saying what
  it is and who makes its values.
- No wall-clock waits, no source-scan tests, no test that only compiles.
- Commit `--no-gpg-sign`, never `--no-verify`, no amend, no stash, no force. Push only when told.
- Version: this adds nothing a user can see; do not bump the workspace version.

## Hand-back

`tmp/2026-11-22-del-11a-build/handback.md` in the build worktree: the head commit; per slice, the
commands with exit codes and pass counts; the three wrong-build proofs with the failing output; the
dependency lists by kind for the three crates; anything in this plan that could not be done as written
and what was done instead; what was not run.

## Rulings after the code review of 22 November

Review: `tmp/2026-11-22-del-11a-review/review.md` in the Mac Lead worktree (fail, 3; all accepted).

- **Maps only.** Serde's derived struct reader also accepts a positional JSON array. `LoadRequest`,
  `LoadQuery` and `Continuation` read maps only, and each embedded `SessionRef` is read map-only at the
  field. `workspace_ids::SessionRef` itself is central's and is not changed here; its array acceptance is
  raised with the Central Lead.
- **The operation id has its own error enum.** `SessionOperationIdError` with `Malformed`, `WrongVersion`,
  `WrongVariant`, `NonCanonical`, through an opt-in in the shared macro. Every other id keeps the shared
  struct error. Recorded exception to invariant 3: `SessionIdError` (a unit struct, central's) is reused as it is.
- **The export feature is refused.** The dependency rule compares features and default features on the
  private crates' edges and forbids `workspace-ids/wire-export`, with its own negative fixture.
- **A number can be read back.** `HistoryEpoch` and `IssuedPosition` gain `get()`.
