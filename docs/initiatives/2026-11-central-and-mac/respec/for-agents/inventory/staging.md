# Staging (Cloudflare), as deployed on 23 November 2026

Written by the checker (the former central Lead) from the Operator's handback and the Sign-in Lead's handover. Not re-observed by me. No secret values here; private details are in the two private records named at the end.

## What is deployed

| Piece | Name | Built from | Notes |
| --- | --- | --- | --- |
| Central, storage and the Mac's link | Worker `collaboration-central-staging-pair1-a01-storage` | main `5535e9152` | Owns two fresh, empty stores (one object per organization, one per workspace). Carries central's seven settings |
| Central, the sign-in entry | Worker `collaboration-central-staging-pair1-a01-signin` | main `5535e9152` | Its only binding is to the storage Worker's organization object. No settings of its own |
| Sign-in | Worker `switchboard-sign-in-staging` | Switchboard main `794d1483f` | Fresh database, migrations 0000 to 0005. Binds `CENTRAL` to the sign-in entry and `CENTRAL_LINK` to the storage Worker |

Neither central Worker has a public address, route or domain. Sign-in is the only way in. The public sign-in page is `<the staging sign-in address, kept in the private record>/sign-in`.

Five older staging centrals from October and November exist in the same account and were left untouched (rows W07 to W11 of the private account listing). Deleting them is the owner's call.

## What has and has not been exercised

- Sign-in alone: its discovery document, its public keys and its sign-in page each answer.
- Nothing has gone through to central. The first call is the owner creating the organization after his Google sign-in; creating the workspace is the first signed admin call.
- No Mac has enrolled against it.

## What it is behind

Staging central runs main `5535e9152`. Since then main gained the Mac's capability announcement (406), the Mac's stop-and-join parts (407, 408) and approval erasure (403); pull request 399 is unmerged. Redeploy central from the main that has the first-message pieces before the two-Mac run.

## Central's settings

Seven are set and were read back equal to the values agreed with sign-in: `CENTRAL_SIGN_IN_ISSUER`, `CENTRAL_SIGN_IN_AUDIENCE`, `CENTRAL_ADMIN_AUDIENCE`, `CENTRAL_MACHINE_AUDIENCE`, `CENTRAL_PUBLIC_ORIGIN`, `CENTRAL_SIGN_IN_JWKS_URL`, `CENTRAL_SIGN_IN_SERVICE_ID`. An eighth, `CENTRAL_PERSON_LINK_AUDIENCE`, is needed when a person can connect over the link (step 5 of the path). Central fetches sign-in's public keys over the public sign-in address.

## How to redeploy central

The Operator's sequence, approved on 23 November: a fresh scratch folder per Worker outside every repository; the private declaration, the pinned tooling and the prebuilt bundle copied in; a dry run; confirm the packaged settings and bundle hashes; check the account; then deploy the prebuilt bundle; storage first, read back, then the sign-in entry. Uploads use the pinned `cf` in `~/dev/fleet-ops/central/staging/deploy`; the global `cf` 0.11.0 on this Mac is used only for read-only listings, because the pinned version's listing command failed. Only `cf` and its config format; no `wrangler.toml`, no deploy token (the owner, 15 October).

Sign-in's redeploy and rollback commands are in `../handovers/sign-in/sign-in-lead.md`, section 2.

## What the owner has to do

1. Open the sign-in page above, sign in with Google, add an authenticator app when asked and save the recovery codes, then "Create organization".
2. Later, approve each of the two Macs when they enroll (the first approval into an organization needs no second factor; the second does).

## Private records (paths only)

- Central's deploy: `~/dev/fleet-ops/attempts/2026-11-23-central-staging-cloudflare/attempt.md` (declarations, hashes, deployment and version ids, the first-creation sequence).
- Sign-in's values and runbook: `~/dev/fleet-ops/attempts/2026-11-23-staging-pairs/`.
- The account listing: `~/dev/fleet-ops/attempts/2026-11-21-account-listing.md`.
