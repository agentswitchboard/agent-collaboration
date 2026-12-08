# Verification brief · each guard of Central's approval store removed in turn

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 27 November 2026, 03:05 EST. An observation job. Nothing is committed to the product.

## Why

Check V3 of the approvals design has a case nobody has run: "each named guard removed in turn: its named test fails with a specific counterexample". A source reading has now named the guards: 96 guard groups over 44 changes, each with its predicate quoted (`../evidence/2026-11-27-central-approval-guard-map.md`, sections "Changes" and "Guard predicates"). It found no test written as a removal witness for any of them. That does not mean the guards are untested; it means nobody has looked. This job looks: for each guard, does any existing test notice when it is gone.

The result decides what the next build piece is. A guard whose removal turns a test red needs nothing. A guard whose removal leaves everything green is a rule the store enforces with nothing holding it there, and gets a test.

## Role

You observe, as a Verifier. Your own worktree (`codex-router.verify-central-signed-approvals-removed`), detached at `origin/main` `874324e015fe7d3de16a137baea6ecee1f1ab760`, its normal `target` only, every built executable through the signing runner. You edit product source there **only as temporary mutations, one at a time, each restored exactly before the next**; nothing is committed, pushed or left behind. No Python. No agents, no Router, no staging, no model traffic.

## The run

1. **Fix the test selection first and write it down:** the native suite of `fleet-approvals`, and the approval tests of the Tokio host that go through the real store (the reading names them: `approval_calls`, `parent_approval_calls`, `approval_erasure_cases`, `person_approval_races` under `collaboration-central-tokio`). Run it clean once: counts, time, exit code. If it is not green clean, stop and tell me.
2. **For each of the 96 guard groups in the map**, in the map's order: neutralise that one guard so that it always lets the change through (the smallest edit that does it: the condition replaced by its permissive constant, the early return removed). Run the selection. Record:
   - **caught**: the first failing test's name and its assertion text; or
   - **survived**: everything stayed green; or
   - **not a behaviour change**: the edit does not compile, or a later guard makes it unreachable (say which); or
   - **not mutable here**: for example a predicate inside a SQL statement whose text is checked at build time against stored query metadata, so changing it fails the build before any test runs. Say exactly what stops it and what would be needed to mutate it honestly.
   Then restore the file and confirm `git diff --quiet`.
3. Where one guard group holds several predicates, mutate each predicate separately and report each.
4. Keep going past a survivor; do not fix anything.

## What to report

One Markdown file under `tmp/2026-11-27-approval-guards-removed/` in your worktree, with the raw logs beside it:

- the selection and its clean run;
- one row per predicate: the map's guard name, the file and line, the edit made (as a diff of at most a few lines), the outcome, and for "caught" the test and assertion;
- **the list of survivors**, each with what a caller could then do that the design forbids (one sentence, from the rule the guard serves: the approvals rules R1 to R21 are on `../index.html`);
- the list of "not mutable here", by reason;
- anything the map got wrong (a guard that is not there, a predicate misquoted), with the line.

## Stop and tell the Lead when

- The clean selection is not green, or takes so long that 96 runs will not finish in about six hours (then propose a narrower selection per change, and say what it would miss).
- A mutation cannot be restored exactly.
- Free disk falls under 20 GiB.

## Checks before you send

1. `git status` clean and `git diff --quiet` at the end; the worktree at the pinned commit.
2. Three "caught" rows re-run from scratch give the same failing test.
3. Three survivors re-run from scratch stay green.

One message to the Lead with the file's path and four numbers: caught, survived, not a behaviour change, not mutable here. A second line confirming the message shows as delivered. If the run is long, a one-line progress message every 25 guards.
