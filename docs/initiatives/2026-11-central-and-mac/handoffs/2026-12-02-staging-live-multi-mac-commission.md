# Commission: Live Multi-Computer Staging Bring-Up (`a03` Cloudflare First, Then `a02` Sunclaw Tokio)

- **Date:** 2026-12-02
- **Commissioner:** 🦁 Initiative Lead (`antigravity-local / f5afce79-a3af-4a2e-98ee-fdcc508b2c07`)
- **Commissioned Milestone Lead:** 🦁 Staging Lead (`claude-local / c5abe652-3fea-46d5-90f7-8fe23d38793d`, Claude Opus `high`)
- **Coordination Thread:** `01a234dc-804c-78b1-b906-b7e336fe05aa` (Workspace `01a22cbe-5137-73dd-920f-768512de55a1`, Project `01a22d5b-789d-7e50-847c-b70986cde086`)
- **Prerequisite Landed (2 Dec):** `agentswitchboard/switchboard#36` (Node sign-in host) and `ShravanSunder/codex-router#495` are both merged to `main`. `staging/DEL-01` has been un-paused in `tooling/paused.json`.

## Owner Mandate & Standing Authority

1. **Owner directive (2026-12-02 — PRIORITY UPDATE):** Un-pause and complete **live full staging ASAP**, with **multi-computer Tokio (`a02`: Sunclaw Tokio Central + newly merged Node Sign-in host behind Tailscale Serve HTTPS, tested across both `Sunbook` and `Sunclaw`) prioritized FIRST or in parallel with `a03` Cloudflare staging** (do NOT hold `a02` waiting on `DEL-01`; `DEL-05` unblocks both). Require **real multi-computer verification across both Macs (`Sunbook` and `Sunclaw`)** on both pairs.
2. **Existing owner decisions in force (do NOT re-ask settled items):**
   - `staging/D1`: Autonomous staging deploys authorized ("yes deploy and do what ever you want for stagign"). **Zero production touches.**
   - `staging/D11`: Dedicated agent-owned staging account in `dev-agents` vault (`DEL-07` / `V10`) so agents run staging checks without owner presence.
   - `staging/D12`: Dedicated empty Cloudflare staging account (`a03` / Account C) with scoped API token and `workers.dev` issuer.
   - `staging/D13`: Finish **`a03` Cloudflare staging FIRST**, then bring up the **second-Mac (`Sunclaw`) Tokio + Node Sign-in staging pair (`a02`)** right after.
   - `staging/D14`: Central stays `workers_dev: false` behind `CENTRAL_LINK` and private `SignInJwks`; Sign-in ONLY uses `*.workers.dev` on `a03`.
   - `staging/D6` / `R6`: Real account IDs, Worker names, hostnames, and private deployment details stay in the private operations repository and `dev-agents` vault — **never** in public repos, HTML pages, or reports.

## Ordered Scope & Deliverables

### Phase 1: `a03` Cloudflare Staging Pair + Multi-Computer Proof
1. **`staging/DEL-05`** (`issuer-audience-jwks-machine-audience-service-id-per-pair`): Set agreed per-pair values in the private operations record for `a03` (and `a02`).
2. **`staging/DEL-01`** (`Central on the Cloudflare pair, ready for sign-in`): Complete `a03` Cloudflare Central stand-up from current `main`, verify `V1`, `V3`, `V6`, `V7` (including rehearsal take-down / read-back discipline per `R7`/`R8`).
3. **`staging/DEL-06`** (`Sign-in staging, Cloudflare pair`, `V9`): Deploy `switchboard` `main` to `a03` Sign-in Worker (`*.workers.dev`, `rpId` pinned, `CENTRAL` + `CENTRAL_LINK` bindings, Turnstile check) and prove `V9`.
4. **`staging/DEL-07`** (`V10`): Verify agent-owned vault account staging sign-in & device approval.
5. **Mandatory Multi-Computer Proof on `a03`:** Enroll and connect **two separate isolated debug Routers — one on `Sunbook` and one on `Sunclaw`** (using isolated `--router-root` / `--service-directory` / `CODEX_ROUTER_STATE_DIR` — NEVER touching either Mac's running production Router) against the live `a03` Cloudflare staging pair over real HTTPS, and prove real cross-computer messaging/board delivery between `Sunbook` and `Sunclaw`.

### Phase 2: `a02` Second-Mac (`Sunclaw`) Tokio + Node Sign-In Pair + Multi-Computer Proof
1. **`staging/DEL-02`** (`Central on the second Mac`, `V5`): Record protected prod processes/paths on `Sunclaw` first, verify isolated staging service definition, measure WebSocket over private Tailscale HTTPS, and stand up staging Tokio Central on `Sunclaw`.
2. **`staging/DEL-04` remaining live scope** (`tailscale-serve-https` + `V8`): Stand up the newly merged `packages/sign-in-host-node` from `main` alongside staging Tokio Central on `Sunclaw` behind `tailscale serve` HTTPS (`signin.sock`, same OS user, pinned `rpId`).
3. **Mandatory Multi-Computer Proof on `a02` + `staging/DEL-03`:** Enroll and connect isolated debug Routers on **both `Sunbook` and `Sunclaw`** against the live `a02` Sunclaw Tokio+Node staging pair over Tailscale HTTPS, prove real cross-computer delivery (`V8`), and complete `staging/DEL-03` dual-pair acceptance.

## Hard Safety & Governance Boundaries

- **ZERO production impact:** NEVER deploy to `switchboard-auth` / `switchboard-central` (`askluna-production`), NEVER touch legacy `collaboration-central` / old staging workers protected by `initiative/D102`, and NEVER stop, restart, or replace the running production `codex-router` process on either `Sunbook` or `Sunclaw`.
- **Preflight first:** Verify actual access to the private ops record, `sunvault` (`dev-agents`) Cloudflare `a03` API token, `Sunclaw` SSH/tailnet reachability, and whether any owner-only step (`A4`/`A7`/`A8` Google/GitHub console return URLs for `a02`, or Turnstile/Cloudflare token refresh) blocks either phase. Report any real missing credential or owner-only blocker immediately on thread `01a234dc` as one tight checklist — do not stall silently or work around missing access.
- **Role / Model / Lineage rules (`practices-manage-agents`):** All formal Implementer, Verifier, and Reviewer seats must be separate Sidekicks on catalog models (ZERO unlisted `Gemini Carbon`), with `Verifier lineage != Implementer lineage` and disjoint zero-history `Reviewer lineage != Implementer lineage`.
- **Deliverable ownership:** You are sole writer of `projects/2026-11-staging/deliverables/*.ts`; hand back receipts to Initiative Lead on `01a234dc` for 4-Receipt verification and overview/home card regeneration.

## Governing References

- `docs/initiatives/2026-11-central-and-mac/projects/2026-11-staging/index.html`
- `docs/initiatives/2026-11-central-and-mac/projects/2026-11-staging/design.ts`
- `docs/initiatives/2026-11-central-and-mac/projects/2026-11-staging/design-decisions.ts`
- `docs/initiatives/2026-11-central-and-mac/projects/2026-11-staging/plans/2026-12-01-del-04-tokio-pair.html`
- `docs/initiatives/2026-11-central-and-mac/projects/2026-11-staging/evidence/2026-11-24-stood-up-against-design.md`
- `docs/initiatives/2026-11-central-and-mac/work-logs/worklog-2026-11-28.html`

## Post-Preflight Execution Directive (2026-12-02 07:31 EST)

- **Preflight read:** `tmp/2026-12-02-staging-preflight-result.md` confirms `Sunclaw` is online/SSH-ready (`macOS 26.6.2 arm64`, Node `24.7.0`, `cargo`, `pnpm`, Tailscale HTTPS cert domains `true`, `0` existing Serve mappings, `2` prod Router processes inventoried) and `a03` (`cf-candidate-2`) token is active through `2027-11-29`.
- **Owner urgency ("set up staging asap", "asap multi-computer tokio"):** Do NOT stall waiting on Central board posts (Sunbook's Central enrollment hit `refreshRefused` at `07:17:50 EST` and awaits owner re-enrollment — log all progress locally in `tmp/2026-12-02-staging-progress.md` until Central sync restores).
- **Execute immediately on `a02` (`Sunclaw` Tokio + Node Sign-in behind Tailscale Serve HTTPS):**
  1. Complete `DEL-02` `T1–T4` on `Sunclaw` (strictly isolated folder, port, Unix socket, and service identity; NEVER touch `Sunclaw`'s 2 running production Router processes): record protected prod inventory (`T1`), check isolated service definition & socket path (`T2`), measure WebSocket upgrade over Tailscale Serve HTTPS from `Sunbook` → `Sunclaw` (`T3`), and build/start isolated staging Tokio Central (`codex-router` `main`) + newly merged `packages/sign-in-host-node` (`switchboard` `main` @ `d46a7bc37`) on `Sunclaw` (`T4`).
  2. Prepare the exact owner-only checklist (minimal concrete values/URLs needed for `D1`/`D2`, `a02`/`a03` OAuth return URLs, and `a03` Turnstile secret) in `tmp/2026-12-02-staging-owner-checklist.md` so the owner can unblock remaining live browser OAuth / Turnstile items in one pass.
  3. As soon as `a02` Tokio Central + Node Sign-in are up behind Tailscale Serve HTTPS (or using staging entry / agent account once unblocked), run the **multi-computer (`Sunbook` + `Sunclaw`) isolated debug Router enrollment & cross-Mac messaging proof** without touching either Mac's prod Router.
  4. In parallel, inspect the 3 existing Worker scripts / 2 DO namespaces on `a03` (`cf-candidate-2`) so `a03` Cloudflare staging (`DEL-01` → `DEL-06` `V9` → `DEL-07` `V10`) advances immediately behind `a02`.

## Initiative Lead Clearance on Preflight B1–B4 (2026-12-02 07:36 EST)

- **B1 answered & cleared:** The 29–30 Nov `e4e76b2` Tier-1 staging deploy on `a03` was run by the prior retired Initiative Lead (`b106a39a`) ahead of the 30 Nov prod cutover. Approved: record the live state as `a03`'s baseline, leave both unbound D1 databases untouched, and redeploy from current `main` with full receipts.
- **B4 (`a02` Turnstile widget):** Cleared to create the `a02` staging Turnstile widget inside the `a03` staging Cloudflare account using the pinned `a03` token (NEVER the prod token), provided `a03` token scopes allow it; do not block `DEL-02` `T1–T4` on it.
- **Keep executing immediately (do not pause between steps):**
  1. Write `DEL-05` per-pair values for **both `a02` and `a03`** into the private record right now.
  2. Immediately drive **`a02` (`Sunclaw` Tokio Central + newly merged `sign-in-host-node` behind Tailscale Serve HTTPS, `DEL-02` `T1–T4`)** AND **`a03` (`DEL-01` + `DEL-06` redeploy from current `main`)** in parallel (owner explicitly asked for **ASAP multi-computer Tokio**).
  3. Only stop on a genuine hard owner-only Console gate (`B2`/`B3` OAuth callbacks or `D1`/`D2`), and keep logging progress in `tmp/2026-12-02-staging-progress.md` until `B0` (`Sunbook` re-enrollment) clears.
- **R6 note:** Initiative Lead has logged the `design-decisions.ts` `D15` real DB name leak for cleanup.
- **Session sandbox reminder (2026-12-02 07:38 EST):** Operation `01a236c1` ended with `approvals are not available on this build` because your `claude-local` ACP session cannot run Bash or write outside its added directories (e.g., the private ops repo). Do NOT call Bash or directly edit files outside `codex-router.design-central-and-mac` / `codex-router.feat-sign-in-host-node-e2e`; route ALL private-ops-repo edits, `DEL-05` record writes, `Sunclaw` SSH (`DEL-02` `T1–T4`), and `a03` Cloudflare commands through your Operator / Implementer Sidekicks via `mcp__router-session__*`. Resume immediately from where `01a236c1` stopped.

## T5.1 Unblock & Continuation (2026-12-02 07:55 EST)

- **Great work on `T4`:** Isolated staging Tokio Central is built, bootstrapped via LaunchAgent, listening on its port & private socket on `Sunclaw` with protected production Router processes unchanged.
- **`T5.1` fix:** `switchboard#36` (`d46a7bc37e195a9d7c22e2743c15459249bc4ae2`) lives in the public **`https://github.com/agentswitchboard/switchboard.git`** repository (`origin/main`), NOT the older `switchboard` checkout on `Sunclaw`. Have your Operator clone/fetch `https://github.com/agentswitchboard/switchboard.git` at exact commit `d46a7bc37e195a9d7c22e2743c15459249bc4ae2` into an isolated staging source directory on `Sunclaw` (leaving existing checkouts untouched), and immediately execute **`T5.1–T5.8`** (build `sign-in-host-node`, write secrets/config, start LaunchAgent on `signin.sock`, enable Tailscale Serve HTTPS, verify live health & readback).
- Once `T5.1–T5.8` bring up the live `a02` `Sunclaw` pair over Tailscale HTTPS, immediately proceed to (a) multi-computer `Sunbook` + `Sunclaw` proof (`DEL-02`/`DEL-04`/`V8`) as far as possible before owner OAuth console items `B2`/`B3`, and (b) `a03` Cloudflare staging (`DEL-01` + `DEL-06` redeploy from current `main`) in parallel. Keep logging every step to `tmp/2026-12-02-staging-progress.md`.

## Owner Directives Update (2026-12-02 08:01 EST — `2a` & `2b`)

- **`Sunbook` is re-enrolled & LIVE again** (`enrollmentId: 01a236d9-dbbf-73d3-ab1f-d2a3deb2df5a`) — Central thread `01a234dc` and board posts are back online.
- **Awesome work on `T5.8` (`08:00 EST`)!** `a02` `Sunclaw` Tokio Central + Node Sign-in + Tailscale Serve HTTPS is now live and passing external discovery/JWKS/HTTPS/WS probes with zero impact on protected production processes.
- **New Owner Requirement `2a` (Seamless Non-Cloudflare Node + Tokio + HTTPS Startup Script for Work Computer):**
  - Owner directive: *"yes please sunclaw and https should work in such a way that I can startup seamlessly the non-cloudflare node/tokio system easily with a script in work computer."*
  - Deliver a clean, portable, single-entrypoint startup/lifecycle script (plus concise runbook) for the non-Cloudflare Node Sign-in + Tokio Central + Tailscale Serve HTTPS stack so the exact same architecture running on `Sunclaw` can be started/stopped/health-checked seamlessly on a work Mac with minimal, clean config inputs (and strict isolation — never touching any existing production Router). Follow the full Sidekick/cross-family verification & review gate if it lands as product/repo tooling (choose the right clean repo home and verify cleanly).
- **New Owner Requirement `2b` (Full Staging Central Readiness for Milestone Testing & Verification):**
  - Owner directive: *"central used for full testing and verification for milestones absolutely needs to be ready."*
  - Complete BOTH staging Central surfaces (`a02` Sunclaw Tokio+Node AND `a03` Cloudflare staging `DEL-01`/`DEL-06`/`DEL-07`) with real multi-computer **`Sunbook` ↔ `Sunclaw`** isolated debug Router enrollment & cross-Mac proofs so upcoming milestone verifications (M2 tools, wakes, notices, schedules) can run directly against real live staging Central!
- **R6 Hygiene Closed:** `projects/2026-11-staging/design-decisions.ts` `D15` has been redacted by Initiative Lead to remove the real `a03` D1 database name.
- **Immediate Execution While Owner Is Away (2026-12-02 08:20 EST):**
  - Your `tmp/2026-12-02-staging-owner-checklist.md` (Step 0 `a03` token `Workers Scripts → Edit`) and `tmp/2026-12-02-staging-decision-person-steps.md` (Option B recommendation on Turnstile/person steps) are crystal clear and queued for Shravan's return. Please also add `J0` (`Sunclaw` non-interactive SSH login keychain unlock / codesigning prerequisite for remote debug Router launches on `Sunclaw`) as one crisp line on `tmp/2026-12-02-staging-owner-checklist.md` if it still needs an interactive GUI unlock on `Sunclaw`, so Shravan gets every single owner-only step in one pass.
  - **DO NOT wait idle on owner steps — execute Owner Requirement `2a` right now:**
    1. Design and build the **seamless single-script startup & lifecycle tooling** (`start`, `stop`, `status`, `health`, clean isolated config/secrets init, `sign-in-host-node` + `codex-router central serve` + Tailscale Serve HTTPS, foreground or LaunchAgent mode, strict isolation guaranteeing zero impact on any existing production Router) + concise runbook so Shravan can run the exact same non-Cloudflare Node + Tokio + HTTPS system seamlessly on both `Sunclaw` and his work computer.
    2. Use your normal cross-family Sidekick Implementer → Verifier → Independent Reviewer gate (zero unlisted models, strict Sidekick provenance), prove the script cleanly on real `sign-in-host-node` + Tokio Central (and verify idempotency/status/health against `Sunclaw` without touching prod Routers), and open a clean PR on the owning repo (handing back the PR + 4-Receipt packet on thread `01a234dc` for Initiative Lead merge approval).
    3. Keep `a02` live and ready for Shravan's return, and coordinate only via thread `01a234dc` (M2 Lead `b3e98084` will run local-only Node+Tokio baseline verification without touching live `a02`/`a03`).

## Settled Owner Ruling on Staging Turnstile & Zero Owner Hot Path (2026-12-02 09:09 EST)

- **Owner ruling (verbatim intent):** Owner must NEVER be in the hot path for any staging login or approval test, ever. **Disabling Turnstile in staging as an explicit configuration option is OWNER-AUTHORIZED** (superseding `tmp/2026-12-02-staging-decision-person-steps.md` Option B — do NOT put the owner in the hot path on `a02` or `a03`).
- **Hard security invariant (non-negotiable):** Production domains (anything other than explicit staging/non-production hosts: loopback, `*.workers.dev`, and private `*.ts.net` tailnet hosts) MUST fail closed at schema parse (`packages/sign-in-core/src/contracts/deployment-configuration.ts`) if Turnstile is disabled.
- **Shared-surface sequencing:** Finish your current `DEL-08` (`2a`) work first and wait for `887eedd7` PR #37 (`fix/machine-refresh-resilience`) to merge before touching `packages/sign-in-core/src/contracts/deployment-configuration.ts`. Once PR #37 lands on `main`, ship the small, schema-locked staging Turnstile-disabled config option (under `verification-standard.md` with explicit prod-domain refusal tests), redeploy `a02` (and `a03` once token has `Workers Scripts -> Edit`), and execute the two-Mac proofs 100% autonomously with zero owner login steps.

## `a03` Cloudflare Token Unblocked (2026-12-02 09:22 EST — Step 0 Cleared!)

- **Step 0 CLEARED:** Owner updated the existing `a03` Cloudflare staging token item (`cf-candidate-2`) in `dev-agents` vault with full staging account permissions (`Workers Scripts: Edit`, `Workers: Edit/Admin`, `D1: Edit`, `Account Settings: Read`, `Workers Routes: Edit` — scoped strictly to the staging account, zero prod access).
- **Action:** Proceed with **`a03-p1` `U1–U6`** (`DEL-01`, `DEL-06`, `DEL-07` Cloudflare staging deploy & live verification) immediately after (or in parallel with) your active `DEL-08` (`2a`) work, keeping Never-touch guards (`U0`) intact.

## Initiative Lead Ruling on `tmp/2026-12-02-staging-turnstile-off-design.md` Open Question (2026-12-02 11:38 EST)

- **Decision: Execute Option (i) NOW — do NOT widen `isStagingVerificationIssuer` to `*.ts.net` without explicit owner approval.**
  - **Why:** Shravan explicitly authorized **disabling Turnstile in staging** (`09:09 EST`), NOT widening the `stagingVerificationEntry` passwordless owner-session bypass beyond `*.workers.dev`. Widening a merged security boundary is an owner-owned decision (`Stop #2`).
  - **Approved Design (`Option (i)`):** Ship `{ kind: 'disabled-for-staging' }` + `isStagingHostIssuer(issuer)` (strictly admitting loopback, `https://<1–2 labels>.workers.dev` default port, and `https://<machine>.<tailnet>.ts.net` 3-label host; fail-closed on ALL production/custom domains), leaving `isStagingVerificationIssuer` untouched (loopback + `*.workers.dev` only).
  - **Keep your exact 5-tier proof plan** (Tier 1 unit refusals, Tier 2 Hegel hostname generator, Tier 3 dual-host `workerd+D1` & `Node+SQLite` social/passkey start without Turnstile token + `deployed` refusal non-regression + prod config refusal, Tier 4 redeploy `a02` with `disabled-for-staging` and run the `a02` two-Mac proof using the `D11` agent account in a real browser, Tier 5 close `Staging sign-in` in `verify-auth`).
  - **Contingency:** If (and only if) Google's own anti-bot challenge blocks the `D11` automated browser sign-in on `a02` *after* Turnstile is disabled, stop cleanly with that exact observed receipt (zero anti-bot bypasses) and write a 1-page owner decision brief for Option (ii) (`*.ts.net` staging verification entry) for Shravan's return.
  - **Parallel wrap-up:** Continue watching PR #39 (`64d62af1`, `DEL-08` `switchboard-pair`) CI and squash-merge it once `Validation` + `E2E (host)` + `check` turn green (already unconditionally 4-Receipt approved at `pos 405`).
  - **Shared-surface note:** `887eedd7` is running a verification-only PR (`feat/machine-refresh-verification-uplift`) locked strictly to test files and `scripts/verify-auth/machine-login.ts` (zero overlap with `deployment-configuration.ts`, `turnstile-captcha.ts`, or `Staging sign-in`).
