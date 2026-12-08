# Review brief · the controller's move, steps 2 to 6 as rewritten

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 26 November 2026, 15:41 EST.

You are the independent reviewer of a plan. You wrote none of it. Read-only: no product code, no design file, no Router. One full report of everything wrong on substance; no second round is planned.

## What to read

- The plan: `2026-11-25-the-controller-leaves-the-host.md` beside this file. The section under review is the last one, "Steps 2 to 6, rewritten on the evidence". The sections before it are its history; the six findings of the earlier review are in "The independent review, 25 November".
- The evidence: `../../../evidence/2026-11-26-controller-move/controller-move-inventory.md` (seven tables, read at product main `0029bdf5b6d152e495905376056bffca510e6292`).
- The design of the deliverable: `../../2026-11-mac-side/del-06-controller-crate.html`, and the typed record `../deliverables/del-06-controller-out-of-the-host.ts`.
- The code at that commit, with `git show` and `git grep` from your worktree.

## The question

Can the builder pair be seated on step 2, and then on steps 3a to 5, without having to decide an owner, a crate edge or a public item themselves; and does each of the six earlier findings have an answer that holds against the code?

## What to check, at least

1. **Decision 1, the task loop's own crate.** Open `crates/acp-client-runtime/src/session_owner_task.rs` and confirm its imports are what the plan lists. Open the six fixture files and say whether moving them out of ACP would really force ACP items public, and how many. Is there a smaller answer the plan missed? Can Cargo and the workspace's architecture check express an edge that exists only under a feature (`acp-client-runtime` to `switchboard-session-task` under `test-support`)? Read the comparator and quote the lines that decide it.
2. **The three wrappers.** Confirm their only callers are the fixture. Does putting them behind `test-support` break any other build of the crate (the Host's three feature compositions, `acp-provider-adapters`)?
3. **Decision 2, the Host's ten calls.** From table 5 and the code: are these all the product calls from outside the moving files? Is any of the ten a reach into controller state that should be a narrower call? For the two lane-custody calls, say which side they belong on.
4. **Decision 3, the reach-backs.** For each of the three, from table 6 and the code: does it name any ACP or Codex type? Does anything outside the moving set write it?
5. **The 167 Host tests that call into the moving code.** The plan says each moves or stays. Is that enough for a builder? Name the families that cannot simply move.
6. **Step 2's splits.** Sample ten of the 56 mixed files from table 1. For each, is the split the table names a cut along responsibility, or would it leave a file that still names a harness?
7. **Step 5, the rename.** List the serialized, stored and published places where the word "owner" appears today, so the builder has the list the plan only describes.
8. **What is missing.** Anything the move needs that no step names: manifests, the lock file, schema-audit ledgers that name moved paths, the scheduling rule, the module-cycle baseline, documentation that names the old paths.

## What you return

One file, `tmp/2026-11-26-controller-move-plan-review/review.md` in your worktree, findings numbered, each with what is wrong, where, the evidence and what would make it right, ordered by how much it would change the plan. End with what you did not read. Then one message to the Lead: `READY` or `NOT READY`, the path, and the count of findings.
