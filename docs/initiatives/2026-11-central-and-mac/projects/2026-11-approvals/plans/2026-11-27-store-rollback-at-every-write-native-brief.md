# Build piece · a failure at every write of every change, on the native store

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 27 November 2026, 13:08 EST. Deliverable: approvals DEL-03 (built, waiting to be verified). **Tests only. No product behaviour changes.**

## Why

Check V3 of the approvals design, case 4: "a failure injected between the writes of each change: the store shows either all of that change or none of it after reopening." The verification at `1e83bc4ea` found it **partial**: some changes have a cut at every write, many have none. The guard map lists them (`../evidence/2026-11-27-central-approval-guard-map.md`, section "Changes without a full native failure-injection witness", line 241). This piece closes that list on the native store. The same list on Workerd is a later piece and is not yours (another helper is changing the Workerd witness now; do not touch `verification/targets/workerd-approval-store*` or `crates/collaboration-central-cloudflare/src/storage_cases/`).

## What exists, read by me at `origin/main` `6d72014860aed6ce77fd33a04d82299bfdeda109`

`crates/fleet-approvals/tests/integration/approval_store_atomicity.rs`, `assert_rollback_each_write(&fixture, expected_writes, apply)` (about line 324): for each ordinal from 1 to `expected_writes` it applies the change with that write failing (`fixture.apply(Some(ordinal), ...)`), asserts the store answered unavailable, that exactly `ordinal` writes were attempted, and that the snapshot of the reopened store equals the snapshot from before; then it applies once with no failure and asserts the write count. It is used today for: a first raise with a parent route (3 writes), pass-on (2), a person's decision through the fixture entry (6), a delivery report (1), a stop before the raise (1), run replacement (5), and the endings in `session_end_enrollment_end_alarm_and_waiting_stop_roll_back_after_each_write`.

## What to build

One `assert_rollback_each_write` case for **each change in the map's native list**: changes 1, 4, 9, 10, 11, 12, 13, 15, 16, 17, 18, 19, 20, 22, 23, 24, 25, 27, 29, 38, 39, 40, 41, 42, 43 and 44. The map's "Changes" table (line 24) gives each change's function, guards and ordered write set; its "partial" notes say what the nearby existing case does not cover.

For each:

- arrange the store through real entries so that exactly that change is next (for example change 9: a Waiting request whose deadline has passed, then Stop; change 39: an ended request whose cutoff has passed, then the erasure the engine runs);
- call the same store entry production uses for that change. Where today's case uses a `fixture_*` entry and the map says the production path differs (changes 11 and 15: the person's and the session's own decide paths), use the production entry if the native fixture can reach it; if it cannot without a new seam in product code, stop and tell me which;
- pass `expected_writes` as the number the change really makes. Take it from running, compare with the map's write set, and report every difference with the change number; do not bend a test to the map;
- a change that writes nothing on the branch named (a refusal, a replay) is asserted with the existing "no writes" pattern instead, and named in your report as "no writes to cut".

Put the new cases in new files beside `approval_store_atomicity.rs`, grouped by what they change (raise and stop; decisions and pass-on; reads that settle a deadline; delivery and recovery; erasure and cleanup), each under 600 lines; move the helper to a shared test module if needed rather than copying it. Read `crates/fleet-approvals/tests/README.md` first and follow it. Names in plain words: what fails and what must still be true.

The native snapshot already includes erased markers (second statement in `approval_store_cases.rs`, `snapshot`). **Do not add a term to `tests/fixtures/approval_store_snapshot.sql`:** the Workerd witness runs the same file and Durable Object SQLite allows five terms in a compound SELECT. If a change writes a table the snapshot does not read (say which), extend the native snapshot with a further separate statement in the same way.

## Rules

- New branch `test/approval-store-rollback-at-every-write` from `origin/main` in your own worktree (your run ledger branch is pushed and stays as it is; leave it). **Never a new cargo build folder and never a clone with its own target.**
- `CC=/usr/bin/clang CXX=/usr/bin/clang++`; the signing runner as `AGENTS.md` says. Narrowest runs: `cargo nextest run -p fleet-approvals`.
- No source-scan tests, no wall-clock tests, no Python, files under 1,000 lines, no new tables, no new test-only seam in product code.
- Commit with `--no-gpg-sign`, never `--no-verify`, no amend, no force. Push the branch; open no pull request.

## Proof to send

1. A table: change number, test name, writes cut, and "matches the map" or the difference.
2. `cargo nextest run -p fleet-approvals`: counts and exit code; `cargo fmt --check`; `cargo clippy -p fleet-approvals --all-targets -- -D warnings`.
3. For three changes of your choice from different groups, the wrong build that turns the case red (for example the transaction committing after a failed write), made on a scratch copy and restored, with `git diff` clean after.
4. Changes you could not reach and why; anything in the map or this brief the code contradicts, with file and line.
5. The branch and commit.

One message to the Lead with those five, and a line confirming it shows as delivered.
