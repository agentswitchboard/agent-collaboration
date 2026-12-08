# Review brief · the code for people piece 3, sign-in pull request 28

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 25 November 2026, 23:32 EST. Duty: independent review of delivered code. You reviewed this piece's plan and wrote none of its code. Source reading only: no build, no test run, no sign-in, no deployed service.

## What to review

`origin/main...0db4179f5710023ddbfcfc1f9b6243048688e953` on branch `feat/fleet-cli-login-and-approval-permission` in `/Users/shravansunder/code/projects/switchboard-public` (`git fetch origin` first; read with `git diff origin/main...0db4179f5710023ddbfcfc1f9b6243048688e953` and `git show 0db4179f5710023ddbfcfc1f9b6243048688e953:<path>`). Three commits: the permission, the old-digest refusals, the login.

Against the plan with its nine rulings (`2026-11-25-piece-3-sign-in-admits-the-login-and-issues-the-permission.md` beside this file), your own plan review, the Router's request as built at `crates/central-person-link-client/src/fleet_login.rs:84-101` (Router `origin/main`), and the pair's entries in `/Users/shravansunder/code/projects/switchboard-public.feat-fleet-cli-login-and-approval-permission/tmp/2026-11-25-people-piece-3/` and `/Users/shravansunder/code/projects/switchboard-public.verify-fleet-cli-login-and-approval-permission/tmp/2026-11-25-people-piece-3/`.

## Questions, most important first

1. **The validator** (`packages/sign-in-core/src/better-auth/minimal-owner-pages.ts`). Try to construct a request that is admitted and should not be: a field repeated, an extra field, a value that the page reads one way and the native authorize step another (encoding, case, a fragment, user information, a port, a trailing dot, an internationalized host), a redirect that matches the regular expression and not the registered address, a request that carries a Fleet marker in one carrier and management fields in another. Is `params.size` equal to eight enough to exclude every behavioural override? Does anything admitted by the page then fail at the native step, or the reverse?
2. **Is the management profile exactly as before?** Compare the old and new conditions line by line, including what a request with several `authorize` values or several values of one field now gets.
3. **Order.** Is the continuation validated before any session read and before any second-factor mutation, on both pages and on the factor route, for both carriers?
4. **The person confirms.** Can the Fleet continuation complete through sign-in's pages without a deliberate Continue by a signed-in owner? What does a member see; can a member cause the bootstrap to run or a client to be registered? Is the notice shown at every step where the person could continue (sign-in, organization choice, second factor, ready)?
5. **The permission**: ten for the owner, none for a member, everywhere it is pinned; the digest; `approval:decide` absent from the per-operation relay list; nothing that handles an approval in sign-in.
6. **The tests.** Does the page test start at the exact address the Router prints and end at a real loopback listener with a completed exchange? Which refusal cases of ruling 8 are missing? Which wrong build would pass?
7. **Anything in a commit that should not be in a public repository** (a real hostname, account, address or secret), and any assertion of an existing test that changed without being named.

## Output

One full report, everything you find, in `tmp/2026-11-25-plan-recut/review-people-piece-3-code.md` in your worktree. First line: `READY`, `READY WITH CHANGES` or `NOT READY`. Each finding: what is wrong, file and line, the failing scenario, and its weight (must fix before merge; should fix; note). Then one message to the Lead with the first line and the path.
