# Reading brief · the map of every change to an approval request: its guard, and what it writes

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 27 November 2026, 02:52 EST. Source reading that becomes a document. Nothing in the product changes.

## Why

Central's approval store is on main, and its deliverable (approvals DEL-03) has one work item still open: "a written map of every change's guard and write set". The code has the guards and the writes; no one page says, for each change, what must be true and what is written together. A reading last night found the pieces spread over `approval_lifecycle_edges.rs`, `approval_store_writes.rs`, `approval_applying_store.rs`, `approval_store_erasure.rs` and the command files (`../evidence/2026-11-26-approvals-chain-against-code.md`, section 1). The same reading found that check V3's case "each named guard removed in turn fails its named test" has no test at all. The map is what makes that case possible: it names the guards.

## Role

You read source at `origin/main` `874324e015fe7d3de16a137baea6ecee1f1ab760` and write one Markdown file under `tmp/2026-11-27-approval-guard-map/` in your worktree. No product changes, no builds, no tests, no agents, no Python. Say "not found" plainly. Do not infer a guard from a name; quote the predicate.

## The map

One row for every change the store can make to an approval request or to what hangs off it. Find them from the code, not from this list; I expect at least: the first raise; a replayed raise; a stop for an unseen request; a stop for a waiting request; a decision by a person; a decision by a session; passing on; the deadline; a read at or after the deadline; the ending offered to the holder and each of its answers (received, not held, stop owed, not ready, differs); a run registered and the older run retired; a session ended by central; an enrollment ended; a notice owed and read; erasure at 60 days; the bound of 256 outstanding.

For each row:

- **the change**, in plain words, and the function that makes it (file and line);
- **the guard**: every condition that must hold for it to be applied, each quoted from the code or the SQL with its line (state, deadline against the clock, holder and run, digest, bound, destination, occurrence);
- **what happens when a guard does not hold**: the typed refusal or the no-op, and that nothing is written (quote it);
- **the write set**: every statement that runs, in order, with the table and columns each touches, and the line that makes them one transaction;
- **the lifecycle edge** it corresponds to in `approval_lifecycle_edges.rs`;
- **the test that proves the guard**: a named test on the native host and one on Workerd that would fail if that guard were removed, with file and line, or "none found" with what you searched for;
- **the test that proves the write set is all or nothing**: the failure-injection test that covers this change on each host, or "none found".

## Then

1. A list of every guard that has no test which would fail on its removal.
2. A list of every change whose write set has no failure-injection test on one or both hosts.
3. Anything two parts of the code disagree on (a guard in SQL that the Rust path does not check, or the reverse).

## Checks before you send

1. Three guard quotes found again by a plain text search.
2. Every "none found" says what you searched for and where.
3. A count at the top: changes mapped, guards named, guards with no removal test, changes with no failure-injection test on each host.

One message to the Lead with the file's path and that count; then confirm in a second line that the message shows as delivered.
