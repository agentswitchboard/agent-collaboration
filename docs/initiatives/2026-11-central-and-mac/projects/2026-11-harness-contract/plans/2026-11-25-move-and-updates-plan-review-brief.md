# Review brief · two plans: the controller leaves the Host; updates wait for quiet and continue

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 25 November 2026, 22:39 EST. Duty: independent review of two plans. Source reading only: no build, no test, no new build folder. Neither plan is seated yet; your review decides what changes before one is.

## What to review

Beside this file, at design commit `dc648942c`:

1. `2026-11-25-the-controller-leaves-the-host.md`, against the design page it names (`../../2026-11-mac-side/del-06-controller-crate.html`), the Program Design's piece 5, product main `6f6e1684da7a1bf5f15e1d8c4af34ee97abbfcab`, the branch `feat/harness-controller-crate`, and the evidence file `../../../evidence/2026-11-25-reading-and-checks/move-and-updates-inventory.md` (part 1).
2. `2026-11-25-updates-wait-for-quiet-then-continue.md`, against the same evidence file (part 2), the owner's decisions D57 and D58 as it quotes them, and the code it cites.

Part two of the harness contract is being built now (`2026-11-25-part-two-the-rest-of-the-contract.md`); both plans come after it.

## Questions

**The move**
1. Does the order of work hold? Which step would not build, or would change behaviour, as written?
2. Step 1 re-applies three commits from an unmerged branch. Read each (`857140260`, `74c9cb9ca`, `924585c9b`) against today's main: does it still mean what the plan says, and which of its files do part two's tracks also edit?
3. Step 4's edge list for the new crate: check it against what the controller files really import today (evidence table 2 and 3). What edge is missing, and which listed edge would let a harness type back in?
4. The plan proves rule R16 by crate edges and the cycle ratchet, not by a list of allowed Host modules. Is anything left unproven that the Specification's R16 asks for?
5. The rename as one mechanical commit: what makes it not mechanical (saved values, published schema names, log or event names that carry "owner")?
6. What does the design page of 21 November say that today's main or part two has made false?

**Updates**
7. Is "quiet" well defined and answerable from what exists? For each harness, name the call and what it misses (a turn another Codex client started; a turn starting between the check and the teardown).
8. The plan hands the list of cut sessions to the replacement process with the replacement itself, and stores nothing. Read `host_replacement_activation.rs` and `lifecycle_owner/update_activation.rs`: is there a way to do that today, and what is lost when the replacement fails part-way?
9. The continue step sends a Router-written input after a load. What can make it send twice, or send into a session that is already running again, or send before the link to central is connected?
10. Which of the plan's "not decided here" rows is in fact needed before anything can be built?
11. The proof list: what required observation is missing, and what wrong build would pass?

## Output

One full report, everything you find, in `tmp/2026-11-25-plan-recut/review-move-and-updates-plans.md` in your worktree. First line for each plan: `READY`, `READY WITH CHANGES` or `NOT READY`. Each finding: what is wrong, the file and line that shows it, and what the plan should say instead. Then one message to the Lead with the two first lines and the path.
