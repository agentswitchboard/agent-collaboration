# Evidence brief · what an agent would need to act as a person on staging

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 25 November 2026, 22:20 EST. Exact steps: collect and table what the code and the committed configuration say. Do not propose a design, do not judge one, do not edit any file outside your output folder. **Source reading only.** Do not sign in anywhere, do not open a browser, do not call any deployed service, do not read any vault, secret, keychain item, `.env` file with values, or anything under a home directory's `.codex*` or `.codex-router*`. Do not print a secret, a hostname of a real deployment, an account id or an email address; if a file contains one, cite the file and line and describe it.

## Why

The owner must decide who agents sign in as on staging, so that staging checks can run without him. Today every person-side step ends at his Google account, his second factor and an unlocked screen. The Lead will put two or three options to him. Each option must rest on what the code does today.

## Where

- Sign-in: this repository (your working directory), at the commit you find checked out. State the commit. If `git log origin/main -1` shows a newer commit than the checkout, read `origin/main` with `git show` and say so. Also read the open work in `/Users/shravansunder/code/projects/switchboard-public.feat-keys-only-private-entry` only for question 6.
- Central and the Mac: `/Users/shravansunder/code/projects/codex-router` at `origin/main` (`6f6e1684da7a1bf5f15e1d8c4af34ee97abbfcab`); read with `git show origin/main:<path>` or `git grep <pattern> origin/main`.

## Questions (one table or list each; every cell cites file and line)

1. **How a person proves who they are to sign-in.** Every method in the code: outside providers, passkeys, one-time codes, recovery. For each: the route, what the person must physically do, what sign-in stores, and whether a configuration value turns it on or off per deployment.
2. **How a Mac is enrolled.** The device flow from `codex-router` asking, to the person approving, to the Mac holding its credential: each step, who acts, and what the approval page requires of the person (which second factor, when it was last given, any time window).
3. **How the person's command-line client logs in** (`codex-router central login`, crate `central-person-link-client` and the CLI's `central_command`): the flow, what the person does, what is stored in the Keychain, how long the login lasts, how it is renewed, and what ends it. Give every lifetime as the number in the code.
4. **Lifetimes.** One table: every token, session, cookie, device code, refresh and credential a person or a Mac holds; its lifetime; what renews it; what a person must do when it lapses.
5. **What a person is.** In sign-in's data and in central's: the person's id, how a person becomes a member of an organization, and how the first person of a deployment comes to exist (a seed, a first sign-in, a migration, a command).
6. **Everything that already lets a program stand in for a person, anywhere.** Test stand-ins for sign-in (the fixture sign-in the Router's tests use, with what it issues and how it is kept out of a release build), any route or setting that is on only in tests or only on staging, any service-token or machine-to-machine path, any "virtual authenticator" or software passkey used in tests. For each: where it is, what it can do, and what stops it being used against a real deployment.
7. **What differs between a staging and a production deployment of sign-in today**, from committed configuration only: which settings, which providers, which hosts are named by variable.
8. **What the Router's own staging checks need a person for.** From the verification tooling in `codex-router` (`verification/`, the `verify-codex-router` skill under `.agents/skills/`, and `crates/tailnet-verification-host`): each step that needs a person signed in or a person's approval, and what it does with it.

## Output

`tmp/2026-11-25-staging-identity/staging-identity-inventory.md` in your working directory. Then one message to the Lead (`agent-collaboration message send --endpoint claude-local --session 2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`) with the path, the commits read, and the row count per question. Where you could not find something, say where you looked.
