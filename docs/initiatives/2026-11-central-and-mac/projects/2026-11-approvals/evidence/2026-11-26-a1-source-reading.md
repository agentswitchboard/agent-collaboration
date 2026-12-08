# Approvals assumption A1 · what a person needs in order to answer, read in the merged code

Read by the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`) on 26 November 2026 at 22:47 EST. Source only: nothing was run, no sign-in was made, no staging was touched.

- Router repository, `origin/main` `30b86473548bf9a01ab744a0e1a089439467cf0d`.
- Sign-in repository (`agentswitchboard/switchboard`), `origin/main` `96ec8f4`, which is its pull request 28, merged 26 November 2026 at 01:18 EST (`gh pr view 28`: state MERGED).

## What the rules need

Rules R10 and R18 as they stand since the owner's decisions of 23 and 24 November (project D31, initiative D16 and D17): a person answers on their own websocket to central, signed in, holding the permission `approval:decide`, with no second factor; only the organization's owner holds that permission until workspace membership exists.

A1 as first written on 22 November described the design those decisions replaced: sign-in's own owner CLI on a signed route, a token carrying the time of the last second factor, and a step-up on refusal. None of that is what an answer needs now.

## Three things carry it, each read at the line

| What must hold | Where it is, at the commits above | What the lines say |
| --- | --- | --- |
| Sign-in has the permission and gives it to the owner only | `packages/sign-in-core/src/organizations/fleet-permission.ts:4-15`; `packages/sign-in-core/src/better-auth/organization-access-control.ts:14-24`; `organization-permission-check.ts:23` | `approval:decide` is one of ten permissions. The `owner` role's statements include `approval: ['decide']`. The `member` role is `newRole({})`: no permissions |
| Central admits a person for approvals only with that permission | `crates/fleet-signin/src/approval_person_admission.rs:82-112`; `crates/fleet-signin/src/fleet_permission.rs:30` | After the expiry check and the check that the person's and organization's standing still match: permitted gives full access; not permitted on a decide gives access only to a retained answer of that same operation (a replay reads its own result); not permitted otherwise is refused `NotPermitted` |
| The Router's command line has its own login and sends the three approval calls | `crates/central-person-link-client/src/fleet_login.rs:22-39` (loopback redirect, a generated proof key); `crates/central-person-link-client/src/login_keychain.rs` and `error.rs:22-32` (the login is kept in the macOS login Keychain); `crates/codex-router-cli/src/central_command/approvals.rs` (list, read, decide over the person's link) | Pull requests 432 and 446, merged. Read in full by me on 24 and 25 November before each merge; the lines above re-read tonight |

Central's side of the person's websocket and its three approval calls are pull requests 430 (`e5485f3f1`) and 437 (`1e46aab2a`); the signed HTTP routes they replaced were removed in pull request 445 (`3c8dd21f1`).

## What this reading does not show

- **No person has answered through a deployed sign-in and central.** The journey (check V8 of the people project; the person cases of V7) has not been run on staging. It needs a signed-in person, which today is the owner's own sign-in.
- Whether sign-in's staging deployment is at `96ec8f4`. Not looked at tonight.
- A member being refused end to end. The role table gives a member nothing and central refuses a connection without the permission; the two were not exercised together.

So A1 is confirmed as a statement about what the merged code provides. It is not a statement that the journey works; that is the check's to show.
