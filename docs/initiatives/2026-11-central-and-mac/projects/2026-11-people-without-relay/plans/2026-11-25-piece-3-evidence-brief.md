# Evidence brief · people piece 3 · sign-in admits the Router's command-line login and issues the approval permission

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 25 November 2026, 22:53 EST. Exact steps: collect and table what the code says. Do not propose a design or edit product code. Source reading only: no sign-in, no browser, no deployed service, no vault, no secret; no real hostname, account id or email in your output. Every cell cites file and line at sign-in `origin/main` (`79d4b4a`) and the Router's `origin/main` (`6f6e1684da7a1bf5f15e1d8c4af34ee97abbfcab`).

## The two gaps, as the Lead read them

1. `codex-router central login` prints `<issuer>/sign-in?authorize=<an authorize request for the command-line client, scope "fleet:admin offline_access">` (the Router's `crates/central-person-link-client/src/fleet_login.rs:84-101`). Sign-in's page continues only the management client's fixed request and answers "invalid request" to anything else before reading a session (`packages/sign-in-core/src/better-auth/minimal-owner-pages.ts:14-47`, `sign-in-http-handler.ts:354-362`).
2. Sign-in issues nine permissions (`packages/sign-in-core/src/organizations/fleet-permission.ts:4-14`); "decide an approval" is not among them. Central requires it to list, read and decide a person approval.

## Questions

**The login**
1. Every place in sign-in that validates, continues or resumes an authorization request after a sign-in or a second-factor step: the function, what it accepts, and its callers. Which of them would see the command-line client's request.
2. What sign-in knows about the command-line client today: how it is registered (`owner-client-bootstrap.ts`), its redirect rule, its scopes and resource, whether consent is skipped, and what the token it gets carries (claims, lifetime, key binding). What the sign-in tests for it do differently from a real browser (`fleet-cli.host.e2e.test.ts`, `fleet-cli-fixture.ts`).
3. What the Router's login sends and expects, field by field: client id, redirect address and port rule, scope, resource, state, the code exchange, the proof of key possession, and what it checks in the answer (`fleet_login.rs`, `fleet_target.rs`, `fleet_credential.rs`). Where each value in the target file comes from.
4. For each field, whether sign-in's registration of the client and the Router's request agree today, in one table: field, Router sends, sign-in registers or requires, agree or not.

**The permission**
5. Central's permission list and where each is required: the enum (`fleet_permission.rs`), and for list, read and decide of a person approval, exactly which permission and which other facts of the person's authority central checks (second factor time, session, organization, revisions), with file and line (`approval_person_admission.rs` and what it calls).
6. How a permission gets from a role in sign-in to central: the role's statements, `fleet-permission-policy.ts`, the pinned digest of the policy, the claims in the person's token, and how central verifies them. Every place a list of the nine or a digest of the policy is pinned, on both sides, including fixtures, vectors and generated types.
7. Which role should carry "decide an approval" according to the designs on record: search the design tree at `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac` (projects `2026-11-approvals`, `2026-11-sign-in`, `2026-11-people-without-relay`) for the decision records that name this permission, and quote them with their ids. Report what they say; do not choose.
8. Sign-in's closed pull request 24 ("a person's approvals through sign-in"): what it added for this permission and for the second-factor fact, file by file (`gh pr view 24 --repo agentswitchboard/switchboard --json files` and its branch if it exists locally). Which of that would still apply on today's main.
9. What tests on each side would have to change or be added for a tenth permission: name the existing tests that assert "exactly nine" or the digest.

## Output

`tmp/2026-11-25-staging-identity/people-piece-3-inventory.md` in your working directory. Then one message to the Lead with the path and the row count per question.
