> **SUPERSEDED 22 November 2026** by `del-07-types-then-traits-plan.md`: the owner ruled types and traits first (D33), so the carrier is step 2 there and the ledger step 8. Kept for its source facts.

# DEL-07 implementation plan, steps 1 and 2: the contract crate, with the carrier and the send ledger

Written 22 November 2026 by the Mac Lead. It carries out the first two steps of the reviewed design
`../del-07-provider-interface.html` (rule R42, check V9). The design decides; this plan orders the work.
Where they disagree, stop and tell the Mac Lead. Steps 3 to 6 of the design get their own plan after
DEL-06 has moved the controller.

## Base and inputs

- Start from current `origin/main` (at writing, `933bc3c60`).
- Read whole before the first edit:
  `/Users/shravansunder/code/projects/codex-router.feat-acp-cli-actions/tmp/2026-11-22-del-07-plan-input/input.md`.
  It is the source inventory at `933bc3c60`: section 1 the carrier and every caller, section 2 the send
  table, every place its lock is taken and today's code against the design's eight steps, section 3 the
  dependency checker, section 4 the overlap with DEL-06, section 5 the existing tests, section 6 a draft
  of the two commits with their wrong builds. Its section 6 is a helper's draft; the slices below are the
  plan, and where the draft names exact tests and wrong builds for a slice, use them.
- `AGENTS.md` at the repository root is binding: every cargo command through the signing runner, no
  Python, no git stash, commits `--no-gpg-sign` and never `--no-verify`, no amend, files under 1,000
  lines, no wall-clock waits, no source-scan tests, never touch the production Router, nothing read under
  home `.codex*` or `.codex-router*`. `CARGO_TARGET_DIR="$PWD/target"`, at most 4 jobs and 4 test threads.

## What these two steps are, and what they are not

Both are **behaviour-preserving extractions**. After them:

- A new internal crate, `switchboard-harness-contracts`, holds two small pieces of running code: the
  carrier for later answers, generic over its address and its message, and the send ledger, generic over
  its key and its frame, declared as a state machine.
- The ACP client uses both through its existing names. No caller in the Host or in a test changes its
  imports; nothing a caller sees changes: no reply, error text, interface shape, table, column, flag or
  setting.

They do **not** change what the ledger guarantees. Three things the design promises land later, in the
plan for steps 3 to 6, and must not be half-built here:

- the stronger give-up (an old owner's offers cannot be taken after the read, and a later offer by the
  old owner is refused);
- the "proof unavailable" answer, distinct from an empty proof;
- any change to how a stale new-turn target, a writer refusal or a missing entry is reported.

Today's rules are carried over exactly, including the ones that look odd (input section 2, "Order and
scope details"): the offer conflict rule (same run and input with any earlier offer still open conflicts
whatever the sequence; the same sequence conflicts whatever the target or state; a different sequence
after taken or revoked may be offered), terminal answers before the route check, a full or stopped
writer leaving the offer open, and `forget` being able to remove an entry.

## Three choices this plan makes

1. **The ledger is declared with `state-machine-core`.** The owner's rule is that every lifecycle uses
   our machine library, and the machine lives in the crate that drives it. So the contract crate has
   one dependency of ours, `state-machine-core`, which is pure (serde and thiserror only) and which the
   ACP client already depends on. The design page's table says the contract crate "depends on neither"
   the deciding code nor the ACP client; that holds. Its work-order sentence "depends on nothing of
   ours" is corrected on the page to name this one edge.
2. **No Host edge yet.** The design's stage graph has the Host depending on the new crate from step 1.
   With the ACP client keeping its names, the Host has no use for the edge in these steps, and an unused
   dependency is noise that DEL-06's move would have to carry. The edge is added in step 3, by whichever
   crate then holds the code that uses it.
3. **The build rule is bound now.** The new crate goes into the declared-dependency scanner and the
   closed comparison in slice 1: its outgoing workspace edges are exactly `state-machine-core`, for
   normal, build and dev declarations, including optional ones that are off by default; the crate must be
   present in the real graph; the ACP client's edge to it is allowed. The two-way provider and controller
   rule stays with step 6.

## Rules for every test in this plan

- A wrong build must **fail at an assertion under the ordinary runner, in seconds**. A test that waits
  until the runner kills it is not a red. Where a regression would make a future never finish, poll the
  real future at a controlled point and assert its state, and drop the future and any guard before
  panicking. A compile error is not a red either.
- Assert the exact thing delivered (the exact frame, event, address or answer), not a count that a
  different outcome can also produce.
- No real-time wait. The carrier takes no clock; nothing here needs one.
- Generated tests use Hegel with a small independent model of the expected state, never a second call
  through the implementation. Each required red also has one named, fixed example, so generation cannot
  miss it.
- Show each new test failing on its wrong build, and record the run.

## Slices. Each is one commit that builds with the real lockfile and passes its own checks

1. **The crate and the carrier.** Create `switchboard-harness-contracts` (manifest, root workspace entry,
   lockfile, `autotests = false` as the neighbours do). Move reservation, the stream budget, the stamped
   envelope and its receiver into it as one generic carrier over address and message, with neutral
   "full" and "stopped" errors. The ACP client keeps `OwnerCompletionPort`, `OwnerCompletion` and its
   error type as thin wrappers over it; the task loop, the clock, the mailbox event and the error mapping
   stay where they are. Keep exactly: one FIFO shared by reserved receipts and stream envelopes; the
   stream budget `max(1, capacity / 2)`, including a stream holding the only slot at capacity one;
   retirement checked first in the stream send; an envelope already enqueued is not recalled; the stream
   credit held across the receiver's processing and returned after it, including on an error return.
   Bind the build rule (choice 3).
   Tests in the new crate: reservation full and closed told apart; a dropped receipt frees its slot; the
   single-slot and split-budget cases; a pending stream send with credit drained and with credit held;
   already retired against ready to send; retirement after credit and before enqueue. On the real ACP
   task: the exact accepted event while the business mailbox is full, carrying the reserved address.
   Wrong builds: stamp the current address instead of the reserved one; share capacity between the
   business queue and the carrier; return stream credit on receive instead of after processing; poll the
   send before retirement in the tie.
2. **The ledger, declared and generated.** Add the ledger to the contract crate: entries by key in the
   states absent, offered (holding the frame), taken, revoked; operations offer, take, withdraw, give-up
   by owner, forget; declared with `state-machine-core` and checked against its declared transitions. The
   key's conflict rule and the owner selection for give-up are supplied by the caller's key type, so the
   crate names no ACP type. A take returns the frame once, with what the transport must apply to its
   callback table; a withdrawal returns only what to remove. The ledger takes no lock and does no
   sending. Not yet used by the transport.
   Tests: Hegel over two owners, several runs, inputs, sequences and target tags, checking the answer
   and the whole observable state after every operation: a legal take returns the exact frame once; a
   second take returns none; a withdrawn or stale offer never returns its frame; an ended authorization
   cannot be offered again; today's conflict rule exactly; give-up keeps taken proof, revokes only that
   owner's open offers and leaves every other owner's entries and frames usable; a withdrawn frame is
   dropped at the withdrawal (a checkable drop marker). Wrong builds: return a frame twice; return a
   frame after withdrawal; let an ended authorization back in; give-up touching another owner; give-up
   dropping taken proof.
3. **The ACP transport embeds the ledger under its existing lock.** `TransportState` holds the ledger in
   place of its own table. Every one of the eight steps of a take stays inside the one acquisition it is
   in today, in today's order: look up; route present and not closing; target still matches; writer room
   reserved without waiting; the setting still wanted; record taken and move the frame; update callback
   admission; publish on the reserved room. Callback changes and frame drops the ledger returns are
   applied before the guard is released. No second mutex, and no return to the caller between reserve and
   publish. The existing transport, wire, cancel-order, registry and restore tests pass unchanged, by
   name.
   New tests on the real transport with the counting writer (V9's "eight steps under one lock"): a
   close, an admit-again and a take-back each try for the lock just before and just after the writer's
   room is reserved, and are seen not to have got it (an immediate would-block observation through a
   test-only probe on the same mutex) until the take has finished; the setting stops being wanted between
   reserve and record; the writer full, then stopped, for prompt, steer and setting, and separately for
   cancel; a callback for the new turn straight after a successful take, and while the work is only
   offered. Seen each time: the frames the writer received, by identity; whether the callback was
   accepted; what stayed offered; the exact answer returned. Wrong builds: reserve or publish outside
   the guard; promote the provisional turn before taken, or after publication; publish for a setting
   nobody wants; drop taken proof on route retirement.

## The gate, on the final head

A real `--locked` workspace build; the Rust workspace tests (4 threads; a wide failure under load is
rerun narrowly and named); `cargo fmt --all -- --check`; the architecture check; the module-cycle ratchet
run normally, no bless; `cargo clippy --workspace --all-targets -- -D warnings` on macOS **and in a Linux
x86-64 container**; every other step of the Static validation job in `.github/workflows/ci.yml`,
including both TypeScript packages with their pinned Node versions; the test inventories of
`acp-client-runtime` and `codex-router-host` before and after, compared by name (nothing lost, only the
named additions).

No live journey is owed for these steps: nothing a caller sees changes, and V9's real sessions are run
on the head that finishes DEL-07. The parts of V9 not covered here are listed as owed in the handback:
proof after a failed controller task, the scripted providers, opening and going live, forms, create and
restore, requests and the cancel wait, the older mode call, the two-way build rule, real sessions.

## In flight beside this work

- DEL-06 is moving about 14,700 lines out of the Host into `switchboard-harness-controller`. These steps
  edit no Host source file. Shared files are the root `Cargo.toml`, `Cargo.lock` and the three checker
  files under `crates/workspace-architecture-check/tests/integration/`. Whoever merges second regenerates
  the lockfile from the merged manifests and proves it with a real `--locked` build.
- Two Router defects are open on main (the Mac-side index page, "Known defects on main"). Do not fix,
  hide or count them here.

## Stop and message the Mac Lead if

- the carrier or the ledger cannot be written over type parameters without naming one of our crates
  other than `state-machine-core`;
- the ledger cannot be embedded without a second lock, or without releasing the transport's lock
  between two of the eight steps;
- any existing test must change its assertions to pass, or cannot be kept by name;
- a reply, an error text or anything else a caller sees would change;
- a Host source file would have to be edited;
- a file would pass 1,000 lines.

## Handback

Kept current in `tmp/2026-11-22-del-07-steps-1-2/handback.md` in the worktree: per slice, what changed,
the commit, commands with counts and exit codes, each wrong-build run with its assertion, and what stays
unverified. Commit locally; do not push. Message the Mac Lead after slice 1 and at the end.
