# DEL-15 part B: the Mac's message custody on the link, ported from pull request 307

Written 22 November 2026 by the Mac Lead. Part A (`del-15a-core-database-port-plan.md`) brings the core
database and its stores onto main. This part brings what USES them on the link: the outbox leaving on the
minute mark, the endings of a write, the inbox taking a message and acknowledging it, receipts and status.
The owner's instruction is to PORT what is built, from his design, not to design or build it again.

**The design:** design worktree `docs/specs/owner-designs-2026-11-17/2026-11-19-link-and-mac-core/` (`requirements.html` K2, K3, K4;
`specification.html` rules R5 to R23). Where this plan and the specification disagree, stop and tell the Mac
Lead.

**The code to port**, on `origin/feat/link-router-inbox` at `5ef053a50`, read with `git show` only:

| On 307 | Lines | What it is |
| --- | --- | --- |
| `crates/central-link-client/src/outbox_flush.rs` (+ test) | 230 | the minute-mark schedule and the request deadline, as pure policy |
| `crates/collaboration-runtime/src/central_link_driver/driver_flush.rs` | 444 | everything waiting goes in one batch at the mark; sent-but-unanswered rows go back to waiting; writes past their deadline end and their agents hear |
| `.../driver_task.rs` (+ test) | 680 | the driver's task: on 307 this ALSO owns the socket; only its message parts are ported |
| `.../custody_scenarios_test.rs`, `driver_deadline_test.rs`, `delivery_outcome_test.rs`, `pre_admission_test.rs`, `status_read_test.rs`, `overlay_property_test.rs`, `store_faults.rs` (+ test) | 410, 292, 131, 142, 131, 453, 243 | the proofs |
| `.../scripted_central.rs`, `driver_test_support.rs` | 165, 403 | the scripted peer |

**What is NOT ported from 307**, because today's driver is the one driver (Mac Lead's ruling, seam file row
15): 307's `link_transport.rs`, `driver_tokens.rs`, `machine_link.rs` and the socket, heartbeat, reconnect and
token parts of `driver_task.rs`. Today's driver (`crates/switchboard-central-link`, with the extended
`crates/central-link-client` and the lease from `crates/switchboard-machine-enrollment`) owns the socket, the
dial, the welcome, the typed closes 4101, 4102 and 4103, renewal and the link's deadline. 307's transport
flattens every loss of authority to one legacy close and matches a welcome on machine id alone; none of that
comes across.

## What to build

One new crate, `switchboard-message-custody`: the service that is the link's user for messages. It owns no
socket. It reads and writes the stores of part A through their interfaces, and talks to the link through the
handle today's driver exposes for the existing message frames.

Rules that override 307 where they differ:

1. **Main's frames, unchanged:** `Batch` (up to 64 writes), `Deliver` with the time left, `Receipts`,
   `ReceiptResults`, `RequestStatus`, from `central-link-protocol` on main. Never 307's copies.
2. **The link's readiness is the link's.** A flush is attempted only when the driver says the link is ready;
   a frame is handed to the driver, which reports per frame what the Mac can know (not reached, sent, answer
   lost). Custody never retries on a timer of its own beyond the minute mark, and never sends on a link that
   is only welcomed.
3. **One clock:** the injected clock. The minute mark is on the shared clock the welcome carries (central's
   time), within 3 seconds either side (R6). A wall-clock jump grants no time and causes no burst.
4. **By rule.** For each of R5 to R20 and R23, the code that carries it and its test come across together. A
   rule with no code on 307 is LISTED as missing and not invented here. The hand-over of a waiting message
   to a session at most once a minute (R18, R19; the design's own front page names "an inbox that saves a
   message and never hands it to the agent" as a known defect) is part C: in this part the inbox keeps a
   message durably and acknowledges it (R15, R16, R17, R20) and exposes "these are waiting for that
   session" as an interface; nothing here delivers into a harness.
5. **Explicit state machines.** A write's life (in outbox, sent, accepted, refused, not sent, not confirmed)
   and a delivered message's life at the recipient (held, handed over, refused) are each one declared state
   machine on the repository's state-machine library if 307 has them only as code paths: port the behaviour,
   and say in the hand-back which transitions 307 tested and which you had to derive. Generated-order tests
   against an independent model for each.
6. **Typed.** Closed tagged unions, errors as Rust enums, no panics outside tests, files under 1,000 lines,
   no module cycles, the module-cycle ratchet unblessed.
7. **Tests come across with their code**, each shown failing once on the wrong build its name describes. The
   scripted central is ported as test support and speaks main's frames. No wall-clock waits, no source-scan
   tests.

## Dependency rule

May depend on: `switchboard-machine-core-store` (part A), `central-link-client`, `central-link-protocol`,
the identifier and model crates, `router-clock`, `state-machine-core`, the link driver's handle type (from
`switchboard-central-link`, as a declared interface, not its internals), Tokio. Not on the Host,
`collaboration-runtime`, a harness, the enrollment crate, or central's server crates. Its rule goes in the
architecture check in its own file, declared and resolved, by kind and feature, with a failing example per
guard.

## Base and order

Branch from the link driver's branch once its review corrections are in, with part A's branch merged in. Do
not start before the Mac Lead says both are ready. Slices: (1) the two state machines and their models; (2)
the flush on the minute mark and the endings of a write; (3) the inbox: keep, acknowledge, re-offer after a
welcome, refuse for good (R4); (4) status and the session's view of its own writes; (5) the dependency rule;
(6) the gate.

## Hand-back

`tmp/2026-11-22-del-15b-message-custody/handback.md` in the build worktree, kept current: head; one row per
rule R5 to R23: 307's file and lines, the new file, the test, ported as is / changed (what, why) / missing on
307 / left to part C; what was dropped from 307 because today's driver owns it; gate commands, counts, exit
codes; wrong-build outputs; what was not run.

## Added 22 November, late: the seam above the outbox is already frozen

The Central Lead pointed out that the contract the outbox sits under was frozen by the owner's design on
18 November and is in the design worktree:
`docs/specs/owner-designs-2026-11-17/2026-11-17-link-and-router-retrofit/seam.html` (draft 4), with the
owner's decisions behind it in `docs/specs/owner-designs-2026-11-17/2026-11-12-workspace-storage/owner-decisions.md`
lines 195 to 215. It governs this part and wins over anything above that differs:

- one entry for every caller: `submit(caller, payload)` returning a `Submission`;
- `SendMessage` and `ThreadPost` go to the outbox and leave on the minute mark, within 3 seconds;
- every other operation is immediate, answered by central or refused as unavailable;
- the three status questions and their answers;
- `Uncertain` and `OutboxUnavailable` as answers.

## Added 22 November, 22:01 EST: the same-Mac send is this part's to prove (the owner's R14)

The inconsistency inventory found that no delivery owned it. It is owned here. A message whose recipient is a
session on the sender's own Mac takes exactly the path of any other: into the outbox, the short receipt, out on
the minute mark, admitted by central, and back through the inbox. No code path may hand it to the local session
directly. The proof, with central scripted: a local-recipient send and a remote-recipient send produce the same
receipt and the same frames to central; with central made to refuse the local-recipient send, nothing reaches the
local session and the sender gets central's refusal. Shown failing on a build that delivers locally.

The builder reads that page and those lines before the first slice. That seam, not a new one, is the
contract this crate presents upward; where 307's code already implements it, it is ported; where 307
differs from it, the page wins and the difference is listed.

Part A's ruling on the inbox applies here too: the store keeps its own decision about a message (kept, or
refused for good with the reason); turning that into main's `ReceiptKind`, sending it and recording the
correlated `ReceiptResults` is this part's job.

## Added 22 November, 22:08 EST: from the two inventories, and the base as it now stands

Both inventories are in the Mac Lead's worktree (`tmp/2026-11-22-core-database-spec-inventory/inventory.md`,
`tmp/2026-11-22-mac-inconsistency-inventory/inventory.md`). What they change here:

1. **Receipts changed after 307.** Main's contract has the Router report delivered, refused, seen and not seen in
   receipt frames and repeat a frame until central answers it. Port 307's custody onto that: every pending
   receipt is kept across a short, stale, mismatched or missing answer, an answer is matched by correlation and
   length on the current connection only, and a receipt is distinct from a hand-over to an agent. "Seen" and
   "not seen" are facts only part C can produce: declare them in the types, produce none here.
2. **R17 is narrowed for this part** to: a message is kept and acknowledged exactly once across re-offers and
   restarts. "Exactly once to the agent" is part C.
3. **Expiry.** Main's `Deliver` carries the time left. The ported inbox table has no column for an expiry and
   this part adds NONE (a new column is the owner's decision, coming with part C). Carry the time left through
   the types to the store's boundary and stop there; list in the hand-back exactly where it is dropped.
4. **Who knows the sessions.** R4's refusal for good needs "is this session id known on this Mac, under exactly
   one provider". Declare that as a small trait this crate owns (a question with a closed answer: known once,
   unknown, known more than once), implemented in tests by a double. The Host supplies the real one in part D.
5. **The driver's handle.** The base driver was built up to "welcomed" and re-pinned work against central's
   typed calls (pull request 367) is still owed. If the handle this plan assumes for the message frames does
   not exist on the base, stop and tell the Mac Lead what exists and the smallest handle that would do, before
   adding anything to `switchboard-central-link`.
6. **Base.** Worktree `codex-router.feat-message-custody`, branch `feat/message-custody`: the link driver's
   branch at 4b25b0756 with part A's branch (d71867a61) merged in. Part A is in its one independent review; a
   correction there reaches this branch by merge, never by rebase.
