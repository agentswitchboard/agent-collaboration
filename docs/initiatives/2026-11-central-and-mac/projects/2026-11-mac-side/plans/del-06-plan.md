# DEL-06 implementation plan: the controller and the request code leave the Host for a crate of their own

Written 22 November 2026 by the Mac Lead. It carries out the reviewed design
`../del-06-controller-crate.html` (rule R39, check V6). The design decides; this plan orders the work.
Where they disagree, stop and tell the Mac Lead.

## Base and inputs

- Start from current `origin/main`. It already contains DEL-08, DEL-01 (the store and the event hub are
  the crates `switchboard-session-store` and `switchboard-session-events`) and PR 347
  (`SessionOwnerPorts::execute` has a fourth parameter, the queue of caller wakes; effects, then the
  published snapshot, then the wakes, then the acknowledgement). Keep all three exactly as they are.
- The design was written against `c172f363b`. Its facts were re-checked against main `d22d5c034` in
  `/Users/shravansunder/code/projects/codex-router.feat-acp-cli-actions/tmp/2026-11-22-del-06-plan-input/input.md`.
  Read it whole before the first edit. Section 1 lists what changed, section 2 the move map and the exact
  public surface the Host needs, appendix A the file ledger (115 files move whole, five are split, seven
  stay), appendix D the clock inventory, section 4 the risks. Its section 3 is a helper's draft; the
  slices below are the plan, and where the draft gives the exact tests and wrong builds for a slice, use
  them.
- `AGENTS.md` at the repository root is binding: every cargo command through the signing runner, no
  Python, no git stash, commits `--no-gpg-sign` and never `--no-verify`, no amend, files under 1,000
  lines, no wall-clock waits, no source-scan tests, never touch the production Router, nothing read under
  home `.codex*` or `.codex-router*`. `CARGO_TARGET_DIR="$PWD/target"`, at most 4 jobs and 4 test threads.

## What must be true at the end (from R39)

- A new crate, `switchboard-harness-controller`, holds the session controller and the request code that
  are in `crates/codex-router-host` today, with the Host's four state machines beside the code that
  drives each. The Host builds the controller and hands it what it needs; it holds none of its logic.
- Nothing a caller sees changes: no reply, error text, interface shape, table, column, flag or setting.
- The controller still calls the ACP client directly. Putting an interface there is DEL-07, not this.
- The new crate's public surface is what the Host and the other consumers actually use (section 2 of the
  input) and nothing more. Its outgoing dependencies are exactly the design's list, enforced by the
  build's closed comparison on **declared** dependencies, including optional ones that are off by default.
- No test is lost: the same cases run before and after, by package, module, name and ignore status,
  apart from the ones this plan names as moved or added.

## Two pull requests

The move is about 14,700 lines; the cuts that prepare it change real code. They are reviewed apart.

- **Pull request 1, the preparing cuts (slices 1 to 8).** Each is behaviour-preserving, has its own
  tests, and lands with the code still in the Host.
- **Pull request 2, the move (slices 9 and 10).** Mechanical, plus the build rules.

## Rules for every test in this plan

- A wrong build must **fail at an assertion under the ordinary runner, in seconds**. A test that waits
  until the runner kills it is not a red. Where a regression would make a future never finish, poll the
  real future at a controlled point and assert its state, and drop the future and any guard before
  panicking.
- Assert the exact thing delivered (the exact event, reply or row), not a count or a sequence number
  that a different outcome can also produce.
- No real-time wait. Product deadlines are driven by the injected clock.
- Show each new or rewritten test failing on its wrong build, and record the run.

## Before the first edit

Record on the base commit, under `tmp/` in the worktree: the test inventory of every affected package
(`cargo nextest list --profile ci --message-format json`, by package, binary, module, exact name, ignore
bit, and under each real consumer's feature set); the file ledger from appendix A as the move manifest.
They are compared again at the end by name.

## Slices. Each is one commit that builds with the real lockfile and passes its own checks

**Pull request 1**

1. **One injected clock on every shipping entry, and the test timers repaired.** The Host's clock goes
   explicitly into the supervisor even when there are no bindings, into the fallback hub, into checked
   settlement and through both wrapper entries; the ACP client's no-MCP constructor gets a clock-taking
   entry if it needs one. Scratch-folder preparation stamps from the injected time. Convert the twenty
   real-time waits in the six test files that will move, the paused-Tokio authentication case and the
   three real-clock fixtures (appendix D). Product budgets do not change.
2. **Model-list types to contracts.** The six neutral types, the port and their validation move from the
   runtime's catalogue to `collaboration-contracts`; rendering stays with the old interface as plain
   functions; the Host's catalogue splits into the adapter that stays and the supervisor's projection.
   Whole-JSON equality on the rendered list, including order, flags, defaults and nulls.
3. **Scratch-folder preparation handed to the controller by the Host.** One operation the Host passes in
   at construction; absence means no grant. The Host keeps the root, the id, the worker and the time
   conversion. Every existing failure message and where it is raised stay the same.
4. **The request-snapshot function beside the record.** Its implementation moves to the store crate with
   one conversion function exposed. Exact equality for a full record, a sparse one, and each invalid
   time separately.
5. **The cache-warming setting type.** A minimal types-only start of the new crate holds the type; the
   Host's settings keep parsing and validation and re-export it on the same path. (If creating the crate
   early breaks the closed comparison at this commit, prepare the type detached in the Host here and move
   it in slice 9; say which you did.)
6. **The five route-spanning restore tests become Host tests.** Their bodies move to a Host-only test
   module; the reusable rig is split from the Host-only route construction. Names, ignore status and
   profile preserved.
7. **One test-support seam.** Only the fixtures real Host consumers need, behind one dev feature;
   controller-local test code stays `cfg(test)`. No support feature on a shipping dependency.
8. **A real startup-pruning witness.** A Host test through the real start entry with the injected clock
   and the real retention configuration. The worker must be observed genuinely parked with no deadline
   between stimuli; assert the real wake under a controlled poll before awaiting the next pass (the
   input's section 3.1 says how). First pass keeps the held row and removes the free one; publishing the
   held result causes a pass and its delete; a third eligible row committed with no publish causes
   another.

**Pull request 2**

9. **The move.** Populate `switchboard-harness-controller` with the whole and split files of appendix A,
   the four machines beside their drivers, the path-linked tests, `autotests = false` and the test
   README. Manifest, lockfile and every import and visibility change in the same commit. Public items
   only as section 2 lists; everything else keeps restricted visibility. Add the Host's edge to the
   controller and bind the controller's exact dependency list in the declared-dependency scanner and the
   closed comparison. Retarget the two FIFO selectors, the live tool paths and the scheduling rule and
   stored source anchors that name moved code, in this commit. Historical audit rows are not rewritten.
10. **Negative cases for the build rules.** The controller reaching the runtime (normal) or the MCP
    crate (build), an aliased optional forbidden dependency that is off by default, a target-specific
    edge, and the dev-only exclusion: each refused or accepted for the right reason, with source,
    destination and kind in the message. The new crate must be present in the real graph.

## The gate, on the final head of each pull request

A real `--locked` workspace build; the Rust workspace tests (4 threads; a wide failure under load is
rerun narrowly and named); `cargo fmt --all -- --check`; the architecture check; the module-cycle
ratchet run normally, no bless; `cargo clippy --workspace --all-targets -- -D warnings` on macOS **and
in a Linux x86-64 container** (CI lints on Linux, and one lint tonight fired only there); every other
step of the Static validation job in `.github/workflows/ci.yml`, including both TypeScript packages
with their pinned Node versions and the Claude ACP metadata package; the before and after test
inventories compared by name.

The live journeys of V6 (on a signed debug Router: Claude on Haiku for an unconfirmed cancel and a
queued cancel, Cursor on Grok for a refused steer, and the same-root restart and reload) are the
Verifier's, on the final head of pull request 2.

## Known on main, not this deliverable's to fix

Two Router defects are open and reproduced; do not fix, hide or count them here. A native client can be
refused "provider session is busy" straight after its turn is announced complete (it touches
publication, custody and admission files that move: move them as they are). A narrow repair for state
lost when a client connection closes is being built separately in the Codex ACP adapter, which does not
move. If either changes a file under your hands, merge main and carry on.

## Stop and message the Mac Lead if

- a reply, an error text or anything else a caller sees would change;
- a new saved thing, flag or setting seems needed;
- a dependency outside the design's list is needed, or the controller would need to depend on the Host,
  even for tests;
- the public surface would have to be wider than section 2 of the input;
- a test cannot be carried over by name, or a slice cannot build alone;
- a file would pass 1,000 lines (split by responsibility before the move, and say how).

## Handback

Kept current in `tmp/2026-11-22-del-06-build/handback.md` in the worktree: per slice, what moved or
changed, the commit, commands with counts and exit codes, each wrong-build run, and what stays
unverified. Commit locally; do not push. Message the Mac Lead after slice 1, at the end of pull request
1's slices, and at the end.
