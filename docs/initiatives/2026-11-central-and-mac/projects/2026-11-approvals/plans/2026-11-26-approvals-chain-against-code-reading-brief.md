# Reading brief · the approvals chain against the code on main

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 26 November 2026, 22:49 EST.

**Why.** The owner needs a number to plan by: how much of the approval system is built, and how much is left. The typed records cannot give it yet, because one of them is behind the code. Central's store (approvals DEL-03) is recorded as "planned, no work started", while three deliverables that cannot work without a store (DEL-04 the link family, DEL-05 the person's entry, DEL-06 destinations) are recorded as built with passing checks. Either the store is on main and its record was never updated, or those three were proven against something that is not the store. I will not move a record until the code has been read.

**Role.** You read source and report what it shows, at `origin/main` (`30b86473548bf9a01ab744a0e1a089439467cf0d`). No file changes in the product; no builds, no tests, no agents, no Router, no staging. No Python. Results as one Markdown file under `tmp/2026-11-26-approvals-chain/` in your worktree. Say "not found" plainly; do not infer that something exists from a name.

Read first: `../index.html` in this project (the rules R1 to R21 and R44, the checks V1 to V11, the deliverables' text), and `../deliverables/*.ts` for each deliverable's work items.

## Part 1 · Central's store (DEL-03), work item by work item

For each of its five work items, say **on main, partly on main, or not on main**, with file and line:

1. The written map of every change's guard and what it writes.
2. The request table and the destination table: the migration or schema text, each column, its key. Say whether the primary keys are UUIDv7, and list every `CHECK` and every trigger in them.
3. The checked statements shared by both hosts: where they live, how they are checked at build time, and that the Tokio host and the Workerd host run the same text.
4. The deadline through the engine's due table: where a request's deadline is registered, what expires it, and where a read at or after the deadline shows it timed out without the alarm.
5. Erasure at sixty days: whether anything erases, or answers as erased, an ended request.

Then check V3's eleven cases one by one (they are listed on the page under V3): for each, the test that exercises it on main, by file and test name, on which host or hosts, or "no test found".

## Part 2 · What DEL-04, DEL-05 and DEL-06 were proven against

For each: which store its tests on main run against (the real tables through the checked statements, an in-memory stand-in, a scripted fake), by file and line. One sentence each on what that means for the claim "built".

Note for DEL-05: the signed HTTP routes it describes were removed in pull request 445. Say what of DEL-05's four work items still exists on main and what the person's websocket (pull requests 430, 437) now uses instead.

## Part 3 · The Mac's core (DEL-12), its four open work items

Two of six are recorded closed (the two state machines; the typed ports). For the other four, say what exists on main today, by file and line, and what does not:

- the custody service against a scripted link and harness;
- the ACP harness translation: the hand-over point, the ended events, renumbering;
- the Host connecting custody to the real link and the session record;
- a real session against staging, then the parent path.

Also: is there any product code on main that builds an option of the shared approval type, or raises an approval request to central from a real agent's ask? (The assumption A4 review found none on 26 November; confirm or correct at this commit.)

## Part 4 · The later components

The owner's order of 22 November names these as later: the delivery report, the outage status, the queue at the bound, paced replay, the receipts memory, notices and the watch list, unproven calls, erasure at 60 days. For each: anything on main (file and line), or nothing.

## Checks before you send

1. Three of your "on main" rows, of your choice, found again by a plain text search for a quoted line.
2. Every "not on main" row says what you searched for and where.
3. A count at the top: of DEL-03's five work items and V3's eleven cases, how many are on main; of DEL-12's four open items, how many have any code.

One message to the Lead with the file's path and that count.
