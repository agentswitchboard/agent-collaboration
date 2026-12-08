# Measurement brief · what keeping a session on disk costs, two ways

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 26 November 2026, 19:17 EST.

**Why.** The owner has to choose how the Router keeps a session's current view on disk: the latest state of each item, at a fixed place. Two shapes are on the table and I do not want to recommend one on adjectives. Measure both on this Mac. **No product code changes, and no new build folder.** The owner's rule: build only in a worktree's normal `target`; a fresh build folder sets off a storm of unsigned build scripts. So write the program as one uncommitted example file of a crate that already has what it needs, `crates/switchboard-session-store/examples/storage_measurement.rs` (that crate depends on `sqlx` with SQLite, `tokio` and `serde_json`), and run it with `cargo run -p switchboard-session-store --example storage_measurement --release`, which goes through the repository's signing runner. Do not add a dependency, a feature or a manifest line; if the example needs one, stop and tell me. **Nothing is committed**: the example file is removed when you are done, and a copy of it goes beside the results. Its data files live under `tmp/2026-11-26-storage-measurement/` in your worktree. No Router is started or contacted. No real session, transcript or agent file is read: the data is made up, by the recipe below.

**Who.** Implementer codex-local `01a2154f-c77e-7c80-b8ac-d355663f2dfb`, in `/Users/shravansunder/code/projects/codex-router.feat-person-approvals-cli`. Your branch stays as it is.

## The made-up session

One hour of work, generated with a fixed seed: 60 turns; per turn one user message (200 bytes), 3 assistant messages that each grow to 2,000 bytes in 40 updates, 2 thinking items growing to 1,000 bytes in 20 updates, and 8 tool calls with 3 updates each, whose final state carries 4,000 bytes of output, one in ten carrying 100,000 bytes. Print the totals this gives (items, updates, bytes of final state) so the numbers below can be read against them. Then the same at ten times the size, and ten such sessions running at once.

## Shape 1 · a file of changes, and the view rebuilt on open

Append one JSON line per update to a file per session (the whole item on each update, and separately a variant that writes only the added text for a text update). Flush at each turn's end. To open a session: read the file and rebuild the latest state of every item in memory.

## Shape 2 · the view in SQLite, updated in place

One SQLite database in WAL mode through `sqlx`, one table of items keyed by session and item id, with the item's order, its group, its body as JSON and the position it was last changed at; an index on session and order. Each update is an upsert. Measure it three ways: one transaction per update; one per 100 ms of updates; one per turn. To open a session: select its items in order.

## What to report, for each shape and each variant

1. Time to apply one update: median, 99th percentile and worst, with the updates arriving at the hour's real pace compressed to as fast as the store takes them, and again with ten sessions at once.
2. Bytes on disk after the hour, and after ten hours' worth.
3. Time to open a session after the hour, and at ten times the size: median of ten runs, cold where you can drop the file cache and say whether you could.
4. Time to read the newest 50 items, and the 50 before a given place.
5. What is on disk if the process is killed mid-write (kill it yourself at a random point, ten times): is every item whole, and what was lost.
6. The lines of Rust each shape took you, as a rough measure of what would have to be built and kept, and anything that surprised you.

State the machine, the disk, and every number's unit. Say plainly what the made-up session does not imitate.

## What you return

`tmp/2026-11-26-storage-measurement/results.md` with the tables, a copy of the example file beside it, `git status` showing the worktree clean, and one message to the Lead with the path and, in four lines, the per-update cost, the size, the open time and the kill result for each shape.
