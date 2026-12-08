# Build piece · three open cases of the store's verification, on both hosts

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 27 November 2026, 12:59 EST. Deliverable: approvals DEL-03 (built, waiting to be verified). **Tests only. No product behaviour changes.**

## Why

Check V3 of the approvals design ("Central's store, on both hosts", `../design.ts` line 444) has eleven cases. A verification at `1e83bc4ea` observed six on both hosts and named exact gaps in five (`../evidence/2026-11-27-verification-of-v3-and-messages-v2-at-1e83bc4ea.md`). This piece closes three of the five: cases 6, 8 and 9. Cases 4 and 5 are separate work and are not yours.

Everything below was read by me at `origin/main` `6d72014860aed6ce77fd33a04d82299bfdeda109`.

## Case 6 · a stored report nobody knows, and a kind that disagrees with its contents

**As written:** "a stored row with an unknown kind, state, ending or report, or a kind that disagrees with its contents: rejected when read, not coerced."

**What exists:** `stored_kind_state_and_ending_are_rejected_by_the_public_read` (`crates/fleet-approvals/tests/integration/approval_store_cases.rs`, about line 523) changes one stored cell and reads through `fixture_read_person_approval`; it covers `request_kind='future_kind'`, `record_state='future_state'` and an unknown ending kind. The Workerd test "Workerd approvals bound retirement and refuse unknown stored kinds, states and endings" (`verification/targets/workerd-approval-store.test.ts`, about line 313) does the same three through the witness's `corrupt` command (`crates/collaboration-central-cloudflare/src/storage_cases/approval_store_witness.rs`, about lines 415 to 421).

**What is missing, on both hosts:**

| Stored change | Where the store refuses it | Expected |
| --- | --- | --- |
| On an ended request, `delivery_state` set to a value that is none of `owed`, `received_by_holder`, `closed_without_receipt` | `parse_delivery_state` in `approval_stored_tags.rs`, called from `decode_ending` in `approval_store_row_decoders.rs` | the public read fails as corrupt, naming `approval_requests.delivery_state`; nothing written |
| On a request raised as a provider approval, `request_kind` set to `provider_question` (a known kind; the stored offer is still an approval) | `decode_retained_approval`, the comparison with `request_kind_tag(raise.kind())` | corrupt, naming `approval_requests.request_kind`; nothing written |
| On an ended request, the stored ending replaced by a well-formed ending of another request kind (for a provider approval, an ending only an unproven call can have) | `decode_ending`, `check_bound_raise` | corrupt, naming `approval_requests.ending_binding`; nothing written |

Add them beside the three existing ones on each host: the same native test style (one `UPDATE` through `alter_fixture`, then `assert_corrupt_read`, strengthened to assert the named column for the new rows), and three new `field` values on the Workerd witness's `corrupt` command with matching entries in the Workerd test. If the third row cannot be arranged with one stored cell (the compact ending is compared too, see `decode_request_row`), change both ending cells consistently so that only the binding check can refuse, and say so in the test.

## Case 9 · full, a report frees one place, the next raise is accepted, the run is retired

**As written:** "a run with 256 requests outstanding, Waiting or with delivery unreported, and one more raise; a report then frees one; that run then retired: the extra raise is refused and writes nothing; after the report a raise is accepted; retirement is one write that settles all outstanding, measured on both hosts."

**What exists:** the shared scenario in `crates/collaboration-central-conformance/src/approval_link_scenarios.rs` (the `capacity` leg, about lines 185 to 262) fills a run to 255 Waiting plus one Owed, shows the 257th refused with an unchanged snapshot (`require_capacity_refusal`), then frees the place with **Stop**. The holder's **Received** report is exercised only in the other leg, with no capacity. Retirement at capacity is measured at the store on each host (769 guarded statements in one transaction) but in separate tests.

**What is missing:** one joined scenario, run by both hosts' link tests, in this order on one run:

1. 255 Waiting and one ended with delivery Owed; one more raise answers `TooManyOutstanding` and the snapshot is unchanged.
2. The holder answers the ending offer with `DeliverEndingReply::Received {}`; the row reads `ended` / `received_by_holder`.
3. The next raise is accepted (256 outstanding again), and one more is refused again with an unchanged snapshot.
4. The run is retired by registering a replacement run on a new connection. Before it: arm `fail_next_applying_write`, attempt the registration, and show the snapshot unchanged (nothing of the retirement was kept). Then register again: `Registered`, and a read shows no row of the old run Waiting or Owed.

Add it as a new public scenario function beside the existing ones and call it from each host's approval link tests the way `*_engine_delivers_or_recovers_approval_timeout_and_applies_stop_owed` is called. Do not change the existing scenario's legs.

## Case 8 · a cleanup tick that never ran

**As written:** "an ended request one tick before 60 days, at it, and after; a lost cleanup tick; a replay after erasure: readable before; not readable at and after; erased by the next cleanup; the replay is refused and creates nothing."

**What exists:** `cutoff_and_correlated_marker` in `crates/collaboration-central-conformance/src/approval_erasure_scenarios.rs` covers one millisecond before, at and after the cutoff, erasure at the next five-minute mark (`advance_to_next_grid`: advance, then `observe_due_alarm`), and the replay answered `AlreadyEnded` with nothing created.

**What is missing:** the scheduled cleanup that was due at one five-minute mark does not run at all, and the following one catches up. A new scenario (or a second leg; do not weaken the existing assertions):

1. Arrange an ended request past its cutoff, as the existing scenario does.
2. Let the clock pass the first five-minute mark after the cutoff **without that mark's cleanup running**. Show: detail still on disk (`approval_requests` count 1, `approval_erased_requests` count 0), still not readable (the raise replay answers the marker reply, as at the cutoff).
3. Let the next mark's cleanup run. Show what the existing scenario shows after erasure: detail and destinations gone, one erased marker, no `approval_request` due entry left, and the replay refused with nothing created.

On the Workerd fixture the tick is an explicit call (`dispatch_due_alarm` inside `observe_due_alarm`), so step 2 is "advance past the mark and do not dispatch". Find the matching means on the Tokio fixture. **If the Tokio fixture cannot let a mark pass without its cleanup running unless product code gains a new seam, stop and tell me what it would need; do not add one.**

## Rules

- New branch `test/approval-store-open-verification-cases` from `origin/main` in your own worktree. One helper per worktree. **Never a new cargo build folder and never a clone with its own target:** build only in the worktree's normal `target`.
- `CC=/usr/bin/clang CXX=/usr/bin/clang++` for cargo on this Mac; every built executable goes through the signing runner as the repository's `AGENTS.md` says.
- The Workerd witness's snapshot statement is shared and is at Durable Object SQLite's limit of five terms in a compound SELECT. Do not add a term to `approval_store_snapshot.sql`. Before changing any file under `tests/fixtures` or the witness, find every place that includes or runs it and say which you checked.
- No source-scan tests, no wall-clock tests, no Python, files under 1,000 lines, no new tables. No new test-only seam in product code beyond new values of the existing Workerd witness `corrupt` command.
- Commit with `--no-gpg-sign`, never `--no-verify`, no amend, no force. Push the branch. Open no pull request; I open it after reading.

## Proof to send

1. Each new test or scenario by name, with the case it closes.
2. Runs with counts and exit codes: `cargo nextest run -p fleet-approvals`; the Tokio host's approval link tests; the Workerd store tests (`node --test verification/targets/workerd-approval-store.test.ts verification/targets/workerd-approval-store-review.test.ts`) and the Workerd host's approval link tests, with the bundles rebuilt at your commit.
3. For each new assertion, the wrong build that turns it red: make the one change on a scratch copy of the file (for case 6, the decoder check removed; for case 9, the Received report not freeing the place; for case 8, the catch-up not erasing), run only that test, restore from git, show `git diff` clean. If a wrong build cannot be made without a broader change, say which and why.
4. Anything in this brief that the code contradicts, with file and line, before you build around it.
5. The branch and commit.

One message to the Lead with those five, and a line confirming it shows as delivered.
