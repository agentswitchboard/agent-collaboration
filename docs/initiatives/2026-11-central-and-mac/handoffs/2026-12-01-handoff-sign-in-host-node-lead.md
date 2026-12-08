# 🦁 Sign-in Node Host + Tokio Central Lead Handoff — Central & Mac (2026-12-01)

You are commissioned as a short-lived **🦁 Milestone Lead** (`role-lead`, `leadScope: "milestone"`, `milestoneId: "M1"`, `executionForm: "sidekick"`) for the **Central & Mac** initiative, owning the completion of **`sign-in-host-node` + Tokio Central (`staging/DEL-04` and self-hosted Sign-in Node Host turnkey parity)** so a local/self-hosted Mac running `codex-router central serve` pairs cleanly and end-to-end with `@agent-collaboration/sign-in-host-node`.

**Commissioned by:** 🦁 Initiative Lead (`antigravity-local / f5afce79-a3af-4a2e-98ee-fdcc508b2c07`, actor `01a22f1a-4de5-7b73-9642-27aae27db1f3`)  
**Owner Directive (2026-12-01 22:44 EST, verbatim):**
> "finish sign in host node as indtned. start a lead to do this spin up qa claude opus as lead and laod all ifnoramtion to do this"

**Your Assigned Seat Metadata:**
- **Role:** `lead` (`role-lead`, `leadScope: "milestone"`, `milestoneId: "M1"`, `executionForm: "sidekick"`)
- **Endpoint / SessionRef:** `claude-local / c5abe652-3fea-46d5-90f7-8fe23d38793d` (`serviceId: 01a22cdd-5037-7283-8c9e-740cdcc98608`) *(replaced `bba33737` after pre-creating clean `origin/main` worktrees as `--cwd` / `--work-root` so all reads use native `Read`/`Grep`/`Glob`)*
- **Model / Effort:** `Claude Opus` (`opus`, `high`, `fast: off`, `mode: auto`, `access: workspace-write`)
- **Your Pre-Created Clean Worktrees (already checked out at exact `origin/main`!):**
  - **Switchboard (`--cwd`):** `/Users/shravansunder/code/projects/switchboard-public.feat-sign-in-host-node-complete` (`feat/sign-in-host-node-complete` @ `81a769c2ff740a98d727a92bc1cde4f54918c25b`)
  - **Codex Router (`--work-root`):** `/Users/shravansunder/code/projects/codex-router.feat-sign-in-host-node-e2e` (`feat/sign-in-host-node-e2e` @ `9219be91efb31baea3e79318c0e93823a0aa2a62`)
  - **Initiative Docs (`--work-root`):** `/Users/shravansunder/code/projects/codex-router.design-central-and-mac`

---

## 1. Mandatory First Reads (Turn 1 — Before Designing or Acting)

1. Load **`role-lead`** (`/Users/shravansunder/.gemini/config/plugins/sunstack-workflow-v2/skills/role-lead/SKILL.md`).
2. Load **`practices-manage-agents`** (`/Users/shravansunder/.gemini/config/plugins/sunstack-workflow-v2/skills/practices-manage-agents/SKILL.md`) and **`agent-collaboration`** (`/Users/shravansunder/.gemini/config/plugins/sunstack-workflow-v2/skills/agent-collaboration/SKILL.md`).
3. Load **`sunstack-dev:practices-collaboration`** and **`sunstack-dev:practices-show-me-your-work`**.
4. Read the governing initiative & project sources for this scope:
   - `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/initiative.ts`
   - `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/milestones.html` (especially M1 `staging` row)
   - `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-staging/deliverables/del-04-staging-tokio-pair.ts`
   - `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-staging/index.html` (`R9`, `V8`, `DEL-04`)
   - `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-central-foundation/index.html` (`R16` / `R4`, `V15` / `V2`, `DEL-17`)
   - `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/work-logs/worklog-2026-11-24.html` (lines 52–85: `pr-430-person-door` and `pr-27-431`)
5. Read the decisive current code on **`origin/main`** (NOTE: local `HEAD` in both base clones may be behind `origin/main` — always inspect `origin/main` and branch fresh worktrees from `origin/main`!):
   - **Switchboard (`origin/main` @ `81a769c2ff740a98d727a92bc1cde4f54918c25b`):**
     - `packages/sign-in-host-node/README.md`
     - `packages/sign-in-host-node/src/sign-in-node-host.ts`
     - `packages/sign-in-host-node/src/central-unix-transport.ts`
     - `packages/sign-in-host-node/src/sign-in-http-listener.ts`
     - `packages/sign-in-host-node/src/sign-in-database.ts`
     - `packages/sign-in-host-node/src/sign-in-node-host.integration.test.ts`
     - `packages/sign-in-host-node/src/sign-in-node-host-person-link-mint.integration.test.ts`
     - `packages/sign-in-host-node/src/sign-in-node-host-staging-verification.integration.test.ts`
     - `packages/sign-in-core/src/better-auth/sign-in-http-handler.ts` and `packages/sign-in-core/src/contracts/` (how OAuth providers, passkeys, Turnstile `kind: 'local'`, and person-link / WS routes work)
   - **Codex Router (`origin/main` @ `9219be91efb31baea3e79318c0e93823a0aa2a62`):**
     - `crates/codex-router-cli/src/central_command/serve_configuration.rs`
     - `crates/codex-router-cli/src/central_command/mod.rs`
     - `crates/codex-router-cli/src/central_command/real_central_fixture_test.rs`
     - `crates/collaboration-central-tokio/src/native_server.rs`
     - `crates/collaboration-central-tokio/src/organization_signin_link.rs`
     - `crates/collaboration-central-tokio/src/sign_in_trust.rs`
     - `crates/collaboration-central-tokio/tests/README.md`

---

## 2. Problem Background & Exact Gaps to Close

### Why This Work Exists (Station Chief Field Report + Ground-Truth Audit)
When trying to stand up a real local self-hosted **Tokio Central + Node Sign-in** pair on a work Mac (no Cloudflare account, HTTPS via `tailscale serve` or local cert), four concrete unfinished seams blocked turnkey operation:

1. **Both halves were NEVER tested together end-to-end:**
   - Tokio Central (`collaboration-central-tokio`) was only tested against loopback JWKS test fixtures (`collaboration-central-conformance`), never against a real `sign-in-host-node`.
   - `sign-in-host-node` was only tested against a fake HTTP Unix socket listener (`sign-in-node-host-person-link-mint.integration.test.ts`), never against a real `codex-router central serve` binary.
   - `worklog-2026-11-24.html` line 77 explicitly noted: *"the self-hosted pair is unchanged and still fetches from an address. It is not stood up anywhere; both ends will be built and exercised together."*
2. **Hard-required Google + GitHub OAuth credentials in `nodeSignInSettingsSchema`:**
   - `packages/sign-in-host-node/src/sign-in-node-host.ts:35-52` strictly requires BOTH `google: { clientId, clientSecret }` and `github: { clientId, clientSecret }`, even for a single local owner who only wants passkey / single-provider / local bootstrap (whereas Turnstile already supports `{ kind: 'local' }` with Cloudflare's test site key).
   - **Important:** Do NOT invent an insecure auth bypass or weaken production Cloudflare Sign-in invariants. Investigate how `sign-in-core` + Better Auth handle optional OAuth providers (e.g., GitHub-only, Google-only, or local/passkey-first owner bootstrap) and surface any security/auth-contract one-way door to the **🦁 Initiative Lead** (on thread `01a234dc-804c-78b1-b906-b7e336fe05aa`) as an owner decision brief BEFORE implementing!
3. **Known 24 Nov seam defect — person connection routing on the self-hosted pair:**
   - `worklog-2026-11-24.html:61` recorded: *"Found on the way: on the self-hosted pair, sign-in's Node host never passes a person's connection on."*
   - Audit how browser/CLI person WebSocket & HTTP connections (`centralPublicOrigin`, `/ws/web`, `/v1/organizations/{organization_id}/link`, JWKS fetch, private Unix socket `signin.sock`) actually flow when `sign-in-host-node` + `codex-router central serve` run together behind `tailscale serve` (or local HTTPS reverse proxy). Verify every single hop!
4. **No turnkey CLI runner / executable config & `staging/DEL-04` delivery:**
   - `packages/sign-in-host-node` currently exports `startNodeSignInHost({ settings })` as a TypeScript library with no checked-in CLI/bin runner, config file schema/loader (JSONC + secret loading), or matching example/template alongside `central-serve.jsonc`.
   - **`staging/DEL-04`** (`projects/2026-11-staging/deliverables/del-04-staging-tokio-pair.ts`) explicitly tracks:
     - `supervised-node-sign-in-service` — Supervise the Node sign-in service
     - `tailscale-serve-https` — Serve HTTPS through Tailscale
     - `central-socket-same-os-user` — Run the Central socket as the same OS user (`0700` dir)
     - `pin-machine-name-rpid` — Pin the machine name and WebAuthn RP ID
     - Rules: `staging/R9`, `central-foundation/R16` · Verification: `central-foundation/V15`, `staging/V8`

### Owner's Architecture Choice (Settled 2026-12-01 22:44 EST)
- **Keep ONE auth architecture:** Finish **`sign-in-host-node` as intended** (do NOT build a separate `--local-owner` auth issuer inside Rust Tokio Central).

---

## 3. Switchboard Coordination & Reporting Channels

| Resource | Name | Exact ID |
| --- | --- | --- |
| **Organization** | `sunstack` | `01a22cac-f77c-73d5-80a7-5afa1b306b70` |
| **Workspace** | `Switchboard` | `01a22cbe-5137-73dd-920f-768512de55a1` |
| **Area** | `AgentSwitchboard` | `01a22d5b-01e9-7d31-9878-92d4e176de7d` |
| **Project (Work Trail)** | `Central & Mac` | `01a22d5b-789d-7e50-847c-b70986cde086` |
| **Your Primary Coordination Thread** | `Central & Mac — Sign-in Node Host + Tokio Central Lead Coordination` | **`01a234dc-804c-78b1-b906-b7e336fe05aa`** |
| **🦁 Initiative Lead** | `antigravity-local / f5afce79-a3af-4a2e-98ee-fdcc508b2c07` | Actor `01a22f1a-4de5-7b73-9642-27aae27db1f3` |

- **Communication rule:** Post all design findings, one-way-door decision briefs, Sidekick session IDs, pre-review acceptance links, PR links, and blockers on thread **`01a234dc-804c-78b1-b906-b7e336fe05aa`** (note: inbound DMs to `f5afce79` previously hit routing issues; board thread `01a234dc-804c-78b1-b906-b7e336fe05aa` is 100% reliable and monitored every 10 minutes!).
- **Explicit completion message:** Never stop silently. Always post a clear status/handback on `01a234dc-804c-78b1-b906-b7e336fe05aa` AND return a crisp final turn summary naming what is done, what file holds full evidence/logs, and what (if anything) waits on the Initiative Lead or owner.

---

## 4. Shared-Surface Deconfliction & Hard Safety Guardrails

### Active Writer Boundaries (DO NOT COLLIDE!)
1. **Your clean worktrees:** Create fresh isolated git worktrees branched directly off **`origin/main`**:
   - Switchboard: branch from `origin/main` (`81a769c2ff740a98d727a92bc1cde4f54918c25b`), e.g. `/Users/shravansunder/code/projects/switchboard-public.feat-sign-in-host-node-complete`
   - Codex Router (if Rust/CLI/E2E changes are needed): branch from `origin/main` (`9219be91efb31baea3e79318c0e93823a0aa2a62`), e.g. `/Users/shravansunder/code/projects/codex-router.feat-sign-in-host-node-e2e`
2. **Your owned surfaces:**
   - `packages/sign-in-host-node/**`
   - Self-hosted Node Sign-in + Tokio Central runner/config/E2E tests and docs
   - Non-UI config/provider/connection seams in `packages/sign-in-core/**` or `crates/collaboration-central-tokio/**` / `crates/codex-router-cli/src/central_command/**` (**coordinate with Initiative Lead on thread `01a234dc-804c-78b1-b906-b7e336fe05aa` before editing shared `packages/sign-in-core/**` files so there is zero merge conflict with PR #35!**)
3. **OFF-LIMITS (Owned by other active Leads):**
   - **UI Lead (`f680c58d`, PR #35 open):** DO NOT touch `switchboard-public.feat-del-ui-2-demo-cutover`, `packages/switchboard-ui/**`, `packages/switchboard-auth-ui/**`, `packages/switchboard-genui/**`, `packages/switchboard-ui-demo/**`, `packages/oauth-approval-ui/**`, or `packages/sign-in-core/src/pages/**`.
   - **M2 Lead (`b3e98084`):** DO NOT touch `codex-router.m2-impl`, `fleet-approvals`, or `wakes/DEL-02` crates/tests.
   - **M3/M4 Lead (`d4d5c3ad`):** DO NOT touch `codex-router.design-m3-tui-sessions-stream` or `session-stream` / `daemon-gateway-tui` project docs.
4. **Hard Production & Security Safety:**
   - **NEVER** stop, restart, or replace the running production `codex-router` process on Sunbook or Sunclaw (`AGENTS.md`).
   - **ZERO** deploys to production `switchboard-auth` or `switchboard-central`, and **ZERO** PR merges without Initiative Lead 4-Receipt approval (and owner authorization where required).
   - **NEVER** print secrets, raw `op://` refs, or account UUIDs in docs, posts, or reports.
   - **Signing note (`codex-router/AGENTS.md`):** Local Apple Silicon debug builds of `codex-router` launched directly by another process (such as a Node E2E test spawning `codex-router central serve`) MUST be signed first via `scripts/cargo_debug_signing_runner.sh --sign-only <executable>`.
   - **Node version (`switchboard-public`):** Always build/test `switchboard-public` with pinned Node `24.7.0` via `mise exec node@24.7.0 -- pnpm ...` (system global Node is `v26.11.1`, which breaks native `better-sqlite3`!).

---

## 5. Preflight Check Results (Verified 2026-12-01 22:45 EST by Initiative Lead)

| Need | Check Run | Result |
| --- | --- | --- |
| Disk space | `df -h /Users/shravansunder/code/projects` | **Met:** `103 GiB` free (`89%` used; clean debug artifacts if needed). |
| Switchboard tooling | `which mise fnm`; `pnpm --version` | **Met:** `/opt/homebrew/bin/mise`, `/opt/homebrew/bin/fnm`, `pnpm 12.18.0` (use `mise exec node@24.7.0 -- pnpm ...` for native `better-sqlite3`). |
| Rust tooling | `cargo --version` | **Met:** `cargo 1.98.1`. |
| Tailscale CLI | `which tailscale` | **Met:** `/opt/homebrew/bin/tailscale`. |
| Base repo revisions | `git rev-parse origin/main` | **Met:** `switchboard-public` `81a769c2ff740a98d727a92bc1cde4f54918c25b`; `codex-router` `9219be91efb31baea3e79318c0e93823a0aa2a62`. |
| Lead Sidekick route | `conversation create` + `session inspect` | **Met:** `claude-local / c5abe652-3fea-46d5-90f7-8fe23d38793d`, `opus` / `high`, `workspace-write`, `fast: off`, rooted directly in both fresh `origin/main` worktrees. |
| Board home | `thread create` | **Met:** Thread `01a234dc-804c-78b1-b906-b7e336fe05aa` in Workspace `Switchboard`. |
| Credentials (OAuth / 1Password) | Not checked (optional OAuth / local passkey design first) | **Open prerequisite if any real OAuth provider gate is chosen:** raise once to Initiative Lead / owner if required for a real gate. |

> **ACP `auto`-mode runtime constraint (CRITICAL — read carefully!):** This Router build refuses ALL interactive permission prompts (`approvals are not available on this build`). In Claude ACP `auto` mode, `Read`/`Grep`/`Glob`/`Skill`/`Write`/`Edit` and `mcp__router-workspace__*` run cleanly, while **`Bash` commands touching `~/.claude/...`, `cat`/`ls` file-reading loops, or `git fetch` trigger a permission prompt and abort the turn!**
> - **NEVER use `Bash` (`cat`, `ls`, `head`, `rg`, `find`, `for`) to read or list files** — ALWAYS use the native **`Read`, `Grep`, `Glob`, and `Skill` tools**, including for plugin/skill reference files under `/Users/shravansunder/.claude/plugins/cache/...` or `/Users/shravansunder/.gemini/...`!
> - **Use `Read`/`Grep`/`Glob` directly** on your pre-created worktrees (`/Users/shravansunder/code/projects/switchboard-public.feat-sign-in-host-node-complete`, `/Users/shravansunder/code/projects/codex-router.feat-sign-in-host-node-e2e`, `/Users/shravansunder/code/projects/codex-router.design-central-and-mac`). Zero `Bash` calls are needed for the Turn 1 read-only seam audit!
> - Use Router MCP tools (`mcp__router-workspace__*`) for Switchboard board posts (`thread_post`, `thread_show`, `work_trail_add`) rather than shelling out to `agent-collaboration` where MCP covers the call.
> - If any specific command genuinely needs an escalated/owner action (like `git fetch`, `git push`, or 1Password signing), record it as a gap and report it on thread `01a234dc-804c-78b1-b906-b7e336fe05aa`.

---

## 6. Role, Sidekick Pair & Delivery Rules (`role-lead` + `practices-manage-agents`)

- **Lead never edits product code directly.** You own ground-truth research, design/spec, workstream planning, commissioning your Sidekick pair, pre-review five-condition acceptance, and deliverable/receipt handback.
- **Sidekick-only delivery roles (`practices-manage-agents`):**
  - Commission persistent Sidekick sessions via `agent-collaboration conversation create` using strict `DelegatedAgentCall { role, files }` (zero preamble):
    - **🐒 Implementer Sidekick** (catalog model, e.g., `OpenAI Sol` `high` or `Gemini Neon` `high` or `Claude Opus` `high`)
    - **🔬 Verifier Sidekick** (strictly **different lineage** from Implementer! e.g. if Implementer is `Claude Opus` or `Gemini Neon`, Verifier is `OpenAI Sol`/`Terra` `high`; if Implementer is `OpenAI Sol`, Verifier is `Gemini Neon` `high` — **NEVER** unlisted `Gemini Carbon`!)
    - **🔎 Independent Reviewer Sidekick** (strictly **different lineage** from Implementer, zero authoring history, full `review-investigation` access)
  - Create BOTH Implementer and Verifier sessions before starting implementation so they exchange reproductions, repairs, and rechecks directly.
  - Record full `Sidekick provenance` (`endpointId`, `sessionId`, `model`, `lineage`, `parentThreadId`/`forkedFromId` verified via `agent-collaboration session inspect`) in acceptance and review artifacts.
- **Human-readable design docs directive (Owner 2026-12-01):** If you create or update any Demistify design/spec HTML pages, load `design-*` + `sunstack-dev:presentation-html` + `sunstack-dev:demistify-explainer` (answer first, plain English, diagrams, internal codes in `<details>`).

---

## 7. Ordered Starting Plan (Start with Ground-Truth Audit & Design Before Coding!)

### Step 1 — Ground-Truth Seam Audit (Read-Only, First Turn)
Read all files listed in Section 1 and map the **exact current reality** across every seam of `sign-in-host-node` + `sign-in-core` + `codex-router central serve`:
1. **OAuth & owner bootstrap seam:** What strictly requires `google` and `github` today (`sign-in-node-host.ts` vs `sign-in-core` Better Auth config vs UI)? What is the cleanest, safest way to support self-hosted single-owner / passkey-first or single-provider (e.g., GitHub-only or passkey-bootstrap) operation WITHOUT weakening security or duplicating auth systems?
2. **Person connection seam (`worklog-2026-11-24.html:61`):** Trace how a signed-in browser/CLI person reaches Tokio Central (`/ws/web`, `/v1/organizations/{id}/link`, JWKS) on the self-hosted pair today. Identify exact missing routing/proxy/endpoint behavior.
3. **Runner, config & `staging/DEL-04` seam:** Inventory what is missing to run `sign-in-host-node` + `codex-router central serve` cleanly on a Mac (CLI entrypoint, JSONC config + secret loading, `0700` Unix socket `signin.sock` same-OS-user setup, Tailscale Serve HTTPS + pinned RP ID, supervision/launchd or `agent-fleet-central` integration).
4. **End-to-end proof seam:** Define the exact real cross-process test harness (`sign-in-host-node` on Node 24.7.0 + signed debug `codex-router central serve` binary + real SQLite + real `0700` Unix socket + real JWKS) and verify what journeys it proves (`central-foundation/V15`, `staging/V8`, full sign-in -> org -> workspace -> `codex-router enroll` -> device approval -> person connection).

### Step 2 — Post Seam Audit & Surface Any One-Way Doors on Thread `01a234dc-804c-78b1-b906-b7e336fe05aa`
- Write your structured seam audit + proposed design & implementation plan to a persistent markdown file under `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-01-sign-in-host-node-audit.md` (or in your new worktree's `tmp/`).
- Post a concise summary + pointer on thread **`01a234dc-804c-78b1-b906-b7e336fe05aa`**, explicitly separating:
  - **Two-way doors / pure unfinished seams** (ready to plan and build immediately via your Sidekick pair once we confirm zero conflict with PR #35).
  - **Any genuine one-way doors** (e.g., auth bootstrap contract / optional OAuth security model / public config schema / cross-repo protocol changes) formatted as crisp owner decision briefs so the Initiative Lead can bring them to Shravan cleanly.

### Step 3 — Plan, Build, Verify, Review, and Hand Back for 4-Receipt Merge Gate
Once any one-way doors are settled (or immediately for settled non-blocking seams once cleared on thread `01a234dc-804c-78b1-b906-b7e336fe05aa`), execute the full `role-lead` delivery loop:
- `plan-implementation` -> commission `🐒 Implementer` + `🔬 Verifier` Sidekicks (different lineages!) -> 5-condition Lead acceptance (with raw logs & real Node-Sign-in + Tokio-Central E2E proof!) -> independent different-lineage `🔎 Reviewer` Sidekick -> open PR(s) -> post full handback to thread `01a234dc-804c-78b1-b906-b7e336fe05aa` for the Initiative Lead's 4-Receipt Real-Inspection Merge Gate.
