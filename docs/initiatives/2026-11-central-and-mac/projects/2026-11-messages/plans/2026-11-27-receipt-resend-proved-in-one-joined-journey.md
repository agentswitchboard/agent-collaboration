# Build piece · a receipt that is resent until central answers, proved in one joined journey

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 27 November 2026, 10:14 EST. Deliverable: messages DEL-02, its last open work item ("Receipt frames with resend"). **Tests first; product code changes only where a test shows a real gap, and then you stop and tell me before changing it.**

## Why

Rule R3 of the messages project: the Router saves an offered message before it answers, and "repeats a frame until central answers it". A helper's reading (kept as `../evidence/2026-11-27-what-remains-in-four-open-issues.md`, section 1; I read it whole) found the pieces on main and no single test that proves the whole sequence end to end:

- the Mac's side resends and rebuilds receipts from saved decisions: `crates/switchboard-message-custody/src/receipt_delivery.rs:69-112,158-264`, run by the real pump in `custody_link.rs:457-504` and `custody_task.rs:291,394-423`, through `ReadyLinkLane` (`crates/switchboard-central-link/src/link_lane.rs:331`);
- the Mac's disk reopen and re-offer are tested alone (`crates/switchboard-message-custody/tests/integration/inbox_custody.rs:223-316,407-449`);
- central's replay after a lost answer is tested alone on both hosts (`reconnect_replays_the_receipt_frame_after_its_answer_is_lost`).

## What to build

One joined journey in the crate that already composes the Mac's custody and message system with central's Tokio host: `crates/switchboard-central-link-test/tests/integration/` (see `custody_journey.rs`, `custody_arrival.rs`, `message_unit_journey.rs` and their fixtures; read `tests/README.md` first). No new crate, no new dependency edge: the layer table is the owner's and is not edited.

The journey, with the real pump and the real link lane:

1. A message is offered to the Mac; the Mac saves its decision and owes a receipt.
2. The receipt reaches central and central applies it; **the answer is lost** (drop the connection after central's apply, as the existing central tests do).
3. On the next connection the Mac sends the receipt again, with a new correlation and the same receipt facts.
4. Central answers; the Mac confirms once.

Assert, by name: the message's identity, the decision and the original arrival time are unchanged across the resend; the row is acknowledged exactly once and only by a correlated answer; a stale connection's answer, a wrong correlation and a short result acknowledge nothing; no second hand-over to the session happens; after the matching acknowledgment the Mac sends no further receipt for it.

A second case if the fixtures allow it without new seams: the Router's process state is dropped while the receipt is owed, the store is reopened, and the same receipt is sent and confirmed.

No wall-clock waits (use the fixtures' injected clock and marks), no source-scan tests, no test-only seam added to product code.

## One point of the rule, settled here

R3's text also names "not seen". The Mac sends no such receipt: the owner's decision of 23 November (initiative D8) is that the sender is told "delivered, not seen" at the deadline, which central works out itself. The wire has delivered, seen and refused (`crates/workspace-model/src/central_mail.rs:273-277`). Do not add or alias a fourth variant. If the code shows a Mac-sent "not seen" is expected anywhere, stop and tell me where.

## Rules

- New branch `test/receipt-resend-joined-journey` from `origin/main` in your worktree (`codex-router.feat-person-approvals-cli`; your last branch is merged and the tree is clean). Commit `--no-gpg-sign`, never `--no-verify`. Push the branch; open no pull request.
- `CC=/usr/bin/clang CXX=/usr/bin/clang++` for cargo. Build only in the worktree's normal `target`. Narrowest runs: the new test, then `cargo nextest run -p switchboard-central-link-test`.
- No Python. Files under 1,000 lines. Follow the repository's `AGENTS.md`.

## Proof to send

1. The test names and what each proves.
2. The crate's run: counts and exit code.
3. Two wrong builds on a scratch copy, each turning a named test red, then restored with `git diff` clean: the Mac acknowledging a row on an uncorrelated answer; the Mac not resending after a lost answer.
4. Any gap in product code the journey exposed, with file and line, **unfixed**.
5. Branch and commit.

One message to the Lead with those five, and a line confirming it shows as delivered.
