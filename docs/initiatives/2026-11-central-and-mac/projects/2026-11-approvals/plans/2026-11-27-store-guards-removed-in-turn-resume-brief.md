# Verification brief · finish the run that weakens each store rule in turn and records which test notices

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 27 November 2026, 13:01 EST. An observation job (mutation testing of a test suite). Nothing is committed to the product.

## Why

Check V3 of the approvals design has this case: "each named guard removed in turn: its named test fails with a specific counterexample." It asks whether the tests of Central's approval store would notice if one of the store's rules stopped being enforced. A reading named the rules: 96 guard groups, each with its predicate quoted (`../evidence/2026-11-27-central-approval-guard-map.md`, sections "Changes" and "Guard predicates"). A first run did 15 predicates of groups G01 to G09 and stopped: 8 were noticed by a test, 7 were not. Those 7 have tests now (pull request 464). **G10 to G96 have never been run.** The result decides which tests get written next.

## Your role and place

You observe, as a Verifier. You write no product code and fix nothing.

- Worktree: `/Users/shravansunder/code/projects/codex-router.verify-central-signed-approvals-removed`. No other helper uses it. It is detached at `874324e01` with a clean tracked tree; `tmp/2026-11-27-approval-guards-removed/` (untracked) holds the first run's tools and results.
- Move it to today's main first: `git fetch origin main`, then `git checkout --detach 6d72014860aed6ce77fd33a04d82299bfdeda109`. I checked that `crates/fleet-approvals/src` is identical between the two commits (`git diff --stat 874324e01 6d7201486 -- crates/fleet-approvals/src` is empty), so the map's file and line anchors hold; confirm it yourself. Only tests changed.
- Read before anything else, in this order: the original brief (`2026-11-27-store-guards-removed-in-turn-brief.md`, beside this file), then `tmp/2026-11-27-approval-guards-removed/report.md` (the hand-off), `run.mjs`, `launch.mjs`, `selection.txt` and `cases-01-09.jsonl` in that folder. This brief changes the original in the three places marked below; everything else in the original stands.

## The run

1. **Clean baseline at the new commit** with the fixed selection in `selection.txt`, with `CC=/usr/bin/clang CXX=/usr/bin/clang++ CARGO_BUILD_JOBS=4` and the repository's signing runner. Record counts, time and exit code. If it is not green, stop and tell me.
2. **The seven that survived, again.** Run the seven survivor cases already in `cases-01-09.jsonl` at the new commit. Each should now be caught by a test from pull request 464. Record the first failing test and its assertion for each; a survivor that still survives is a finding, report it at once.
3. **G09 to G96.** For each guard group in the map's order, write the case rows (one per predicate; the format is in `cases-01-09.jsonl`: file, line, the exact text before, the text after). The edit is the smallest one that makes that one rule always let the change through: the condition replaced by its permissive constant, or the early return removed. Then run it with the existing runner, which applies one edit, runs the selection, records the outcome and restores the file. Write cases to disk in batches and launch a batch at a time; you may change `run.mjs` and `launch.mjs` to accept a batch (**changed from the original**, which wanted all 96 groups prepared before the first launch). Run detached, as the hand-off describes, so a run survives your turn ending.
4. Outcomes, one per predicate: **caught** (first failing test and its assertion text); **survived** (all green); **not a behaviour change** (does not compile, or another check makes the edit unreachable; say which); **not mutable here** (for example a predicate inside a SQL statement checked at build time, so the build fails before any test runs; say what stops it).
5. Keep going past a survivor. Restore after every case and confirm `git diff --quiet`.

## What to report

Update `report.md` in that folder, raw logs beside it:

- the baseline; the seven reruns;
- one row per predicate: the map's guard name, file and line, the edit as a diff of a few lines, the outcome, and for "caught" the test and assertion;
- **the survivors as a list, each with the design rule it serves (R1 to R21, on `../index.html`) and the test that is missing, in one sentence** (**changed from the original**: no description of what a weakened build would permit);
- "not mutable here", grouped by reason;
- anything the map got wrong, with the line.

The run covers the native store and the Tokio host only. The same store crate runs on Workerd; say so in the report and do not try to mutate the Workerd build (**changed from the original**: stated here because the design says "both hosts").

## Rules

- Product source is edited only as one temporary change at a time, restored exactly before the next. Nothing is committed, pushed, stashed or left behind. At the end: `git status` clean, `git diff --quiet`, the worktree still at `6d7201486`.
- Build only in this worktree's normal `target`. **Never a new cargo build folder and never a clone with its own target.** No Python; the tools in `tmp` are JavaScript and stay so.
- No other agents, no staging, no production, no model traffic. Do not read anything under the home `.codex*` or `.codex-router*` folders. Never stop or restart the production Router.
- Stop and tell me when: the baseline is not green; a change cannot be restored exactly; free disk falls under 20 GiB; a single case takes more than ten minutes.

## Checks before the final message

1. Three "caught" rows and three survivors run again from scratch give the same outcome.
2. The tree is clean at the pinned commit.

Messages to the Lead through the Router's `message_send` (target: endpoint `claude-local` of service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`, session `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`): one line every 25 guard groups, and a final one with the report's path and four numbers (caught, survived, not a behaviour change, not mutable here). Add a line confirming the message shows as delivered.
