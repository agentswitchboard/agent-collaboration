# Review brief · the code for link piece 3, pull request 448

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 25 November 2026, 23:19 EST. Duty: independent review of delivered code. You reviewed this piece's plan and wrote none of its code. Source reading only: no build, no test run, no new build folder.

## What to review

`origin/main...a924015da` on branch `feat/link-calls-reach-central` in `/Users/shravansunder/code/projects/codex-router` (`git fetch origin` first; read with `git diff origin/main...a924015da` and `git show a924015da:<path>`).

Against the plan with its rules A to H: `2026-11-25-piece-3-calls-reach-central.md` beside this file; your own plan review (`../../../evidence/2026-11-25-reading-and-checks/review-link-piece-3-plan.md`); the Specification's R5, R6 and R9; the builder's entries and receipts in `/Users/shravansunder/code/projects/codex-router.feat-link-work-waits-for-registration/tmp/2026-11-25-link-piece-3/`; the Verifier's in `/Users/shravansunder/code/projects/codex-router.verify-link-work-waits-for-registration/tmp/2026-11-25-link-piece-3/`.

## Questions, most important first

1. For each of your seven plan findings: is it closed in the code, and by which test? Name any that is closed only on paper.
2. **Can a call be written twice, carried to a later connection, or reported "not reached" after a byte may have left?** Follow each ending in rule B's table through the per-call machine, the lane and the driver, including a dropped driver future.
3. **Can a reply that is not valid for its request settle a call**, or end one that a fitting reply would still have answered? Include a registration-shaped reply on a work call's number (the routing changed in step 4).
4. **Deadlines and slots** (rule E): a queued call whose deadline passes while another write holds the writer; its slot and queue place freed before its caller wakes; expiry at equality; a caller that stops waiting.
5. **What pieces 1 and 2 established** (rule D): is any of it weakened? The registered checks on both paths that decode a call from central; custody's own checks; saved-message intake before registration.
6. **The typed port** (rule H): the refusal's observation, the valid move for each status, that nothing is published by a refusal, and that a later generation cannot rewrite an answer already given. Is the test-support hold in the message system's interpreter reachable in a release build?
7. **The two declared state machines**: do their model tests cover every transition in both directions, and do the transition tables match the code that drives them?
8. **Does adding the lane change anything a user or the custody traffic sees today**, with no caller? (The version decision at merge rests on this.)
9. Repository rules: no file over 1,000 lines; no source-scan test; no wall-clock wait; no wire, stored-data or dependency-policy change; the module-cycle ratchet.

## Output

One full report, everything you find, in `tmp/2026-11-25-plan-recut/review-link-piece-3-code.md` in your worktree. First line: `READY`, `READY WITH CHANGES` or `NOT READY`. Each finding: what is wrong, file and line, the failing scenario, and its weight (must fix before merge; should fix; note). Then one message to the Lead with the first line and the path.
