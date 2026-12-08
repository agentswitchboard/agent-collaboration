# C8 person link parked

Branch `feat/central-link-admits-a-person` is parked at `26b618b1508559037d69e98f39e57882aea3e5eb`, based on main `cb82bc6543ece324fe12de32308fb9606473e1ce`. The checked-out worktree contains an additional uncommitted draft. Owner stopped implementation pending a new specification.

## Done and proven

- The local commit contains the `fleet-signin` verifier for the separately scoped, short-lived `person-link` token, sharing signed-token verification and lifetime validation with the admin verifier. The earlier development and test-target builds both reached and checked `fleet-signin` successfully. No runtime behavior has been verified. [Development compile output](2026-11-23-person-on-link/check-development.log) · [Test-target compile output](2026-11-23-person-on-link/check-tests.log)
- Created the dedicated Agent Studio worktree. The branch has no push or publication. Neither build is still running.

## Half done

- Drafted the Rust wire call, person Welcome and reconnect close in Central link protocol, a small `central-person-link` policy crate, Core admission against the existing authorization floors, and native and Workerd socket adapters. Drafted cross-host real-socket journeys. These files are in the working tree and preserved as [tracked changes](2026-11-23-person-on-link/parked-tracked.patch) and [untracked archive](2026-11-23-person-on-link/parked-untracked.tar).
- The host source imports `LINK_MAX_TEXT_BYTES`, which is missing at the base commit because the PR 399 link-limit changes are separate. Workerd also needs its private platform attachment to serialize and deserialize checked person facts. The shared fixture tries to parse `OrganizationId` via `FromStr`, which it does not implement. Those are observed compile failures.
- Before reuse, settle the exact private attachment authority shape and audit new wire refusal/close ordering. The draft has no completed proof that the person socket is unusable after expiry or a pushed revision. The approved pre-stop design had no person-link timer or alarm.

## Not started

- Real socket executions, full host suites, final lint/check gates, wire-negative proof, and delivery handback. No migration, deployment, or sign-in forwarding work started.

## Resume

Start from this same worktree and its retained overlay after the new specification is issued. For a checkout containing only the parked commit, restore the draft from the saved patch and archive first. Run this diagnostic command after reconciling the known gaps with the new specification.

```sh
cd /Users/shravansunder/code/projects/codex-router.feat-central-link-admits-a-person
source tmp/2026-11-23-person-on-link/env.sh
cargo check --locked --offline -p collaboration-central-tokio -p collaboration-central-cloudflare --all-targets --features collaboration-central-tokio/test-support,collaboration-central-cloudflare/test-support
```
