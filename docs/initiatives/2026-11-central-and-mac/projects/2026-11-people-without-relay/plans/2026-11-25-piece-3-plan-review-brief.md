# Review brief · people piece 3 · sign-in admits the Router's command-line login and issues the approval permission

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 25 November 2026, 23:07 EST. Duty: independent review of a plan. Source reading only: no build, no test, no sign-in, no deployed service, no new build folder.

Review `2026-11-25-piece-3-sign-in-admits-the-login-and-issues-the-permission.md` beside this file against sign-in `origin/main` (`79d4b4a`, at `/Users/shravansunder/code/projects/switchboard-public`, read with `git show origin/main:<path>`), the Router's `origin/main` (`6f6e1684d`), the decisions it quotes (in `../../../initiative-decisions.ts` and `../../2026-11-sign-in/design-decisions.ts`), and the evidence file it names. A pair has started on it; your review decides what the Lead tells them.

Questions, most important first:
1. **Security of the second continuation.** The plan lets one more fixed request continue through sign-in's pages. Read `ownerAuthorizationResume` and each of its callers. Is the plan's list of conditions for the command-line profile complete? What could a crafted link do with it that the management profile does not allow (an open redirect, a code delivered to another local program, a login-CSRF, a token for a client the person did not start)? What does the native authorize step still check after the page lets the request through?
2. **Does the login then finish?** Follow the Router's request from the page to the loopback callback and the exchange. Is there a second place that would still refuse it (the owner bootstrap that registers the client, a consent step, the second-factor path, the page script)?
3. **The permission and its digest.** Is "ten, not eleven" consistent with central at Router main? What happens to an organization whose stored row carries the old digest, token by token? Is "no migration" tenable, and for which deployments?
4. **What else pins nine**, on either side, that the plan and the evidence miss.
5. **The proof.** What required observation is missing; which listed wrong build would pass.
6. Anything in the plan that contradicts a decision on record.

One full report in `tmp/2026-11-25-plan-recut/review-people-piece-3-plan.md` in your worktree; first line `READY`, `READY WITH CHANGES` or `NOT READY`; each finding with file and line and what the plan should say instead. Then one message to the Lead with the first line and the path.
