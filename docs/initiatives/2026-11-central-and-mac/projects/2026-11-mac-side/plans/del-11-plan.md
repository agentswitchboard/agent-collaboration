# DEL-11 implementation plan, part 1: the types, the schema and the build rules

> **STALE, do not build from this.** Written before the review of 22 November 2026. It still carries the
> interim admission rule the owner rejected (D34), publishes central ids as provisional text, and its load,
> version and dependency rules were found unusable. The design page `../del-11-read-slice.html` (second
> revision) governs. This plan is rewritten once, after the approval system shared types compile, and then
> gets one confirmation. Review: `tmp/2026-11-22-del-11-review/review.md` in the Mac Lead worktree.

Written 22 November 2026 by the Mac Lead. It carries out the design `../del-11-read-slice.html` under
rule R43 and the reading rules on `../entities.html#read-rules`. The design decides; this plan orders
the work. Where they disagree, stop and tell the Mac Lead. Part 2 (the Router serving the three requests)
gets its own plan after the owner answers D34 and the registration source is settled with the Central
Lead.

## Base and inputs

- Start from current `origin/main` (at writing, `80a50ea3e`).
- Read whole before the first edit:
  `/Users/shravansunder/code/projects/codex-router.feat-acp-cli-actions/tmp/2026-11-22-read-slice-input/input.md`.
  Section 1 is today's inspect, load and watch paths; section 2 the proposed field-level signatures for
  the three crates, each marked reuse, move or new; section 3 the JSON examples and how DEL-08 publishes
  its schema; section 4 the dependency cut, the checker entries and the isolated consumer; section 5 the
  files and the overlap with another branch; section 6 a draft of seven commits with their wrong builds.
  It is a helper's reading and proposal: use its signatures and wrong builds as the starting point, and
  where source at your base differs from what it says, source wins and you say so in the handback.
- Also read: `../entities.html` (the entities, who decides each, the reading rules), and
  `tmp/2026-11-22-entities-review/tui-agent-feedback.md` in that same worktree (what the first consumer
  needs).
- `AGENTS.md` at the repository root is binding, including its section "Where This Repository Is Going":
  every cargo command through the signing runner, no Python, no git stash, commits `--no-gpg-sign` and
  never `--no-verify`, no amend, files under 1,000 lines, no wall-clock waits, no source-scan tests,
  never touch the production Router, nothing read under home `.codex*` or `.codex-router*`.
  `CARGO_TARGET_DIR="$PWD/target"`, at most 4 jobs and 4 test threads.

## What must be true at the end of part 1

- Three crates exist that hold types and their checks and nothing else: identifiers; session payloads;
  session calls. Their outgoing workspace edges are exactly: none; identifiers; payloads and identifiers.
  No logic, async runtime, SQL, MCP server, service, board logic, harness, vendor wire shape, state
  machine engine or the internal harness contract is reachable from them, by declared or resolved edges,
  including optional ones that are off by default.
- The session's name is central's checked pair, declared once and used by central and by the new types.
  Central's crates build and their tests pass unchanged.
- Every value is built through a checked constructor, has one serialized form, and refuses fields it does
  not know. A three-part address is refused wherever one could appear, including nested inside a position,
  an event or a lookup. Nothing reads or accepts an old form, and no test opens an old database.
- A schema and a corpus of serialized examples are generated from the Rust types by the mechanism DEL-08
  uses, and every example round-trips through the Rust types and validates against the schema, including
  a position larger than 2 to the power 53.
- Nothing that ships today changes behaviour: no existing tool, reply, error text, table or setting. The
  new types are not yet used by the Router.

## Decisions already made for this plan

- **Names.** Crate names in the input are proposals. Keep central's identifier crate under its present
  name in this part (`workspace-ids`), adding to it; a rename is the Central Lead's and mine to settle
  and is not done here. The two new crates: `switchboard-session-payloads` and
  `switchboard-session-calls`.
- **Identifiers that are not settled** (the registered-session id and the enrollment id's shared home)
  are declared in the payloads crate as opaque checked text for now, with a comment naming the open
  question; do not move central's enrollment type.
- **Positions** are canonical decimal text: ASCII digits only, no leading zero except "0", at most 20
  digits, value at most 18446744073709551615. A JSON number, a sign, an exponent or whitespace is
  refused.
- **Per-call numbering.** Every record and the end of one watch call carry an ordinal starting at 1 with
  no gaps; the final result repeats the same ordinals. The types include the pure merge rule (same ordinal
  and same content is one record; same ordinal and different content, a gap, or a record after the end is
  an error).
- **Pending approvals** have exactly one value in this slice: unavailable, with its reason. The real
  list arrives with the approval system as a new schema version; write the type so that adding the
  available variant is a version change the decoder refuses until it knows it, not a silent widening.
- **Codex** is a harness kind in the types; nothing in part 1 serves it.

## Rules for every test in this plan

- A wrong build must **fail at an assertion under the ordinary runner, in seconds**. A hang, a watchdog
  or a compile error is not a red.
- Assert the exact value: the exact refusal, the exact serialized bytes, the exact position.
- No real-time wait; nothing here needs a clock.
- Generated tests (Hegel) use an independent model, never a second call through the implementation, and
  each required red also has one fixed named example.
- Show each new test failing on its wrong build with the assertion text, then passing, and record both.

## Slices. Each is one commit that builds with the real lockfile and passes its own checks

1. **Identifiers.** In central's identifier crate: the pair and its parts as they are; add only what
   parts 2 to 4 need as checked text types (operation, turn, item, input, interaction, Host run, call
   ids), parse-only, with no way to mint a value. Tests: canonical form, byte limits, a pair with an
   extra field, a three-part object. Wrong builds: accept unknown fields; weaken the session id's byte
   check.
2. **Inspect.** The payloads crate with registration, the claim, the inspect request, the three results
   and the refusal. A ready result can be built only from a bound registration and a watchable local
   run. Tests: each result's exact serialized form; a refusal carries no other field; a saved-only record
   cannot produce "ready". Wrong builds: build "ready" from a saved record; add a session field to the
   refusal.
3. **Load.** The request with the caller's operation id, the four outcomes and the lookup. Tests: the
   result always carries the target and the operation id, including a refusal; an operation id reused for
   another target is a distinct typed refusal. Wrong builds: drop the operation id from a refusal; allow
   "confirmed" without a local run.
4. **Watch.** The calls crate: the version, the watch request (fresh or resume), the position, the five
   records, the end, the reply, the names of the call's states, and the pure merge rule. A test-only
   in-memory driver supplies an explicit cut. Tests: a resume whose position names another session, Host
   run or history is not constructible as a valid resume; the marker carries the issued position when it
   is greater than the last kept one; a record delivered live and again in the final result is one
   record; a marker is never counted twice; a position past 2 to the power 53 survives. Wrong builds: set
   the marker to the last kept position; accept a JSON number for a position; merge by position instead
   of ordinal; accept a record after the end.
5. **Schema and examples.** Extend the DEL-08 mechanism to the two new crates and the added identifiers.
   Publish one export: the version, the request and reply carriers, the notifications, the end of a
   watch and the refusal, with one example per type and variant. The corpus must include, because the
   first consumer replaces its own rules from them: a watch with sparse kept positions; a cut strictly
   ahead of the last kept position; a live event at the cut; one record in a notification and again in
   the final reply under the same ordinal; two different records sharing a position; a conflicting
   duplicate ordinal (an error case); a second call whose ordinals restart at 1; a start-again record
   with no position. Say in the export where the admitted caller enters a request (it does not: proof
   stays at the connection), so no example stands in for an admitted caller. Tests: every example decodes and re-encodes
   byte-identically; every Rust-serialized example validates; a three-part address nested in each place
   an address appears is rejected by both the schema and the Rust types. Wrong builds: let a nested
   address accept an extra field; widen a position to a number.
6. **Build rules.** The two new crates and the identifier crate in the closed dependency comparison and
   the declared-dependency scanner with exactly the edges above, for normal, build and dev declarations,
   including optional ones off by default; an isolated consumer crate with its own empty workspace that
   depends on exactly the three and builds for the host and for `wasm32-unknown-unknown`. Tests: each
   made-up graph (an async runtime, a database library, the MCP server, a harness crate, the internal
   harness contract added to each crate in turn, one of them as an aliased optional dependency) is
   refused with source, destination and kind in the message; the real graph passes.

## The gate, on the final head

A real `--locked` workspace build; the Rust workspace tests (4 threads; a wide failure under load is
rerun narrowly and named); `cargo fmt --all -- --check`; the architecture check; the module-cycle ratchet
run normally, no bless; `cargo clippy --workspace --all-targets -- -D warnings` on macOS **and in a Linux
x86-64 container**; every other step of the Static validation job in `.github/workflows/ci.yml`,
including both TypeScript packages with their pinned Node versions; central's packages' test inventories
before and after, compared by name.

No live journey is owed for part 1: nothing the Router serves changes. V10 is run on part 2.

## In flight beside this work

- Branch `feat/host-clock-and-test-repairs` is in a correction pass and will become a pull request. Part
  1 touches none of its files except the root `Cargo.toml`, `Cargo.lock` and the architecture check
  files. Whoever merges second regenerates the lockfile from the merged manifests and proves it with a
  real `--locked` build.
- Central's work is active in `workspace-ids` users. Slice 1 adds to that crate and must not change an
  existing type's behaviour; if it has to, stop and tell the Mac Lead, who tells the Central Lead before
  anything merges.

## Stop and message the Mac Lead if

- a type cannot hold its rule without one of the forbidden dependencies;
- the identifier crate's existing checks disagree with what the input says (source wins; say what you
  found);
- an existing central test must change to pass;
- the DEL-08 schema mechanism cannot be extended without changing what it publishes today;
- anything that ships today would change behaviour;
- a file would pass 1,000 lines.

## Handback

Kept current in `tmp/2026-11-22-del-11-build/handback.md` in the worktree: per slice, what was added, the
commit, commands with counts and exit codes, each wrong-build run with its assertion text, and what stays
unverified. Commit locally; do not push. Message the Mac Lead after slice 1, after slice 4, and at the
end.
