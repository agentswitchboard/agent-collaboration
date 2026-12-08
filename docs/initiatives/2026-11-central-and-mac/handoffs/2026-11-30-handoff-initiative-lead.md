# 🦁 Initiative Lead Handoff — Central & Mac (M1 → M2 Rotation, 2026-11-30)

**Previous Initiative Lead session (retired):** `b106a39a-133a-4627-8219-29af98041dcc` (rotated out after 8,200+ steps / compaction drift; all its crons and background tasks were killed).

---

## 1. Mandatory First Reads (Turn 1 — Before Acting)

1. Load **`role-initiative-lead`** (`/Users/shravansunder/.gemini/config/plugins/sunstack-workflow-v2/skills/role-initiative-lead/SKILL.md`).
2. Load **`practices-manage-agents`** (`/Users/shravansunder/.gemini/config/plugins/sunstack-workflow-v2/skills/practices-manage-agents/SKILL.md`).
3. Load **`sunstack-dev:practices-collaboration`** and **`sunstack-dev:practices-show-me-your-work`**.
4. Read the initiative root:
   - `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/initiative.ts`
   - `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/initiative-decisions.ts` (specifically `D95`–`D102`)
   - `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/decisions-2026-11-30-m2-unblock.html`

---

## 2. Hard Role & Model Rules (Why We Rotated — Do Not Repeat)

- **You are 🦁 Initiative Lead ONLY.** You own `initiative.ts`, the milestone map, shared-surface writer locks, cross-milestone seams, the shared decision ledger, independent **OpenAI Sol** full/map reviews, and receipt-verified milestone bookkeeping.
- **You NEVER write product code inside milestone chunks, and you NEVER appoint native `invoke_subagent` children as Implementer, Verifier, or Reviewer.** Those three roles are strictly persistent **Sidekick** sessions created via `agent-collaboration` (`conversation create`) using `DelegatedAgentCall { role, files }`.
- **Owner-authorized Sidekick model roster (explicit owner override on 2026-11-30):**
  - **🐒 Implementer Sidekick:** `Claude Opus` (`high`)
  - **🔬 Verifier Sidekick:** `Claude Opus` (`high`, separate persistent Sidekick session from Implementer)
  - **🔎 Independent Reviewer Sidekick:** **`OpenAI Sol` (`high`, via Codex — strictly different lineage from Lead, Implementer, and Verifier!)**
- **Paired interactive 🦁 M2 Milestone Lead:** The owner is opening a separate interactive Agent Studio pane for the **🦁 M2 Milestone Lead** (see sibling handoff `2026-11-30-handoff-m2-milestone-lead.md`) so the owner can talk directly to the M2 Milestone Lead. You coordinate with the M2 Milestone Lead over the Switchboard board thread below — never hijack M2 implementation or verification back into your session!
- **Rotate cleanly at the end of M2.** Never set immortal multi-day crons.

---

## 3. Live Switchboard Boards, Threads & Production IDs

All live Switchboard coordination runs on production `central.getagentswitchboard.com` via `agent-collaboration` (CLI live on `Sunbook` `v0.1.176`; set `ANTIGRAVITY_CONVERSATION_ID` or `SWITCHBOARD_SESSION_ID` if needed, or your Claude/Codex session ID is auto-detected):

| Resource | Name | Exact ID |
| --- | --- | --- |
| **Organization** | `sunstack` | `01a22cac-f77c-73d5-80a7-5afa1b306b70` |
| **Workspace (Primary)** | `Switchboard` | `01a22cbe-5137-73dd-920f-768512de55a1` |
| **Workspace (New — blocked on Sunbook until `SetMachineWorkspaceAllowance`)** | `Sunstack Workflows` | `01a22e91-11fc-771b-87f1-339246386a04` |
| **Area** | `AgentSwitchboard` | `01a22d5b-01e9-7d31-9878-92d4e176de7d` |
| **Project (Work Trail Home)** | `Central & Mac` | `01a22d5b-789d-7e50-847c-b70986cde086` |
| **Initiative ↔ M2 Milestone Lead Coordination Thread** | `Central & Mac — Initiative & M2 Milestone Lead Coordination` | **`01a22f16-d28a-79d2-9f39-25f94784048b`** |
| **UI Lead Coordination Thread (Sign-in & Switchboard UI)** | `Sign-in & Auth UI — Slop Audit & Redesign Handoff` | **`01a22d5b-abbc-7c83-878b-684752ec2169`** |
| **Enrolled Macs** | `Sunbook` / `Sunclaw` | `01a22cde-9655-7901-9dfd-3bd58f3bab84` / `01a22cde-c5a2-7891-a4b7-9e3e12345ce8` |

### Repository & UI Lead Locations on Disk
- **Initiative & Design Docs Repo:** `/Users/shravansunder/code/projects/codex-router.design-central-and-mac` (docs under `docs/initiatives/2026-11-central-and-mac/`)
- **Primary `codex-router` Repo:** `/Users/shravansunder/code/projects/codex-router` (`origin/main` at **`08b523bb5944d5ad43b38c4819c35e1d0b7ab69d`**, latest Homebrew release **`v0.1.177`** at `d7b848707`)
- **UI / Sign-in Repo (`agentswitchboard/switchboard`):**
  - PR #32 branch worktree (P0 Sign-in & Admin UX): `/Users/shravansunder/code/projects/switchboard-public.fix-p0-signin-and-admin-ux` (`fix/p0-signin-and-admin-ux`, head **`155d1245f61849affe7f76e7155291edd688a064`**)
  - UI Lead's `DEL-UI-1` branch (`feat/del-ui-1-switchboard-ui-prototype`, `19aba3f`) touches ONLY `packages/switchboard-ui/` (zero overlap with PR #32). **UI Lead is waiting on thread `01a22d5b-abbc-7c83-878b-684752ec2169` for the merged `main` SHA of PR #32 before starting `DEL-UI-2`!**
- **Prod `switchboard-auth` deploy config (no secrets on disk):** `/private/tmp/switchboard-prod-deploy-20261130/auth-final/wrangler.json` — **CRITICAL BUG TO FIX AT DEPLOY:** `SIGN_IN_CONFIGURATION.organizationIds` still has bootstrap UUID `01a22c74-fc17-777f-b869-6f750a783f57` instead of real prod `sunstack` org **`01a22cac-f77c-73d5-80a7-5afa1b306b70`**. Update `organizationIds` when deploying `switchboard-auth` after PR #32 merges!

---

## 4. Immediate Priority #1 — Commission Full Independent Cross-Model Review (**OpenAI Sol `high`** Sidekick)

Today's merges and PR #32 only received same-lineage native subagent verification/review (which broke `practices-manage-agents` and `D94`). **Before treating ANY of them as accepted or merging PR #32:**

1. Commission a fresh **`🔎 Reviewer Sidekick · OpenAI Sol (high)`** via `agent-collaboration` (Codex / OpenAI Sol, zero authoring history, `role-reviewer` with `review-investigation` scope) to perform a **FULL independent review** of:
   - **Target A (Unmerged — blocks UI Lead & prod auth deploy):** `agentswitchboard/switchboard#32` (`fix/p0-signin-and-admin-ux`, commit `155d1245f61849affe7f76e7155291edd688a064`, CI run `46541159311` — check completion first!).
     - Once Sol Reviewer approves (`0C/0H/0M`) AND CI `46541159311` is green: squash-merge PR #32, post the merged `main` SHA on UI Lead thread `01a22d5b-abbc-7c83-878b-684752ec2169`, and deploy `switchboard-auth` live with `organizationIds` fixed to include `01a22cac-f77c-73d5-80a7-5afa1b306b70`, then smoke-verify live `https://auth.getagentswitchboard.com` (`GET /` → `303 /sign-in`, `GET /api/auth/error?error=state_mismatch` → `200` HTML `no-store`, `GET /owner-ready` → `303 /sign-in`, `POST /api/staging-verification/owner-session` → `404`).
   - **Target B (Merged today — retroactive cross-model audit before accepting receipts):** `codex-router` `origin/main` commits `e502d5e51..08b523bb5`:
     - PR #483 (`e502d5e51`, `v0.1.175`): `central workspace create`, `area create`, `project create`
     - PR #484 (`e47a2bf81`, `v0.1.176`): interactive `agy` admission + `SWITCHBOARD_SESSION_ID`
     - PR #485 (`cd0659f22`, `sessions/DEL-01`): `SessionService::list_sessions`, `revoke`, `V2`/`V15`
     - PR #486 (`d7b848707`, `v0.1.177`): `--router-root` on `enroll`, host flag guard, default `--target`, real `doctor`
     - PR #487 (`08b523bb5`, `link-calls/DEL-13` P4 Shape B `CallMac`): `IncomingMacCall`, `MacCallAnswer`, `MacCallTable`, Turmoil `V13`
   - **Target C (Initiative Map & Decisions Batch):** `docs/initiatives/2026-11-central-and-mac/` (`initiative.ts`, `initiative-decisions.ts` `D95`–`D102`, `decisions-2026-11-30-m2-unblock.html`, deliverable states).

2. **Hold receipt-verified acceptance** for `sessions/DEL-01`, `wakes/DEL-01`, `approvals/DEL-04`, `schedules-and-runs/DEL-01`, and `link-calls/DEL-13` P4 until BOTH:
   - M2 Milestone Lead's **🔬 Opus Verifier Sidekick** re-verifies them with written reports on disk, AND
   - Your **🔎 OpenAI Sol Reviewer Sidekick** returns a clean verdict.

---

## 5. Settled Owner Decisions (2026-11-30) & One Remaining Open Item (`D98`)

Already applied to `initiative-decisions.ts` via `demistify initiative answer --write` (0 errors):
- **`D95` (Settled):** One-way `secret_hash` only (no Central sealing key) + explicit `SecretBindingState::Unconfirmed | Confirmed` enum (no nullable `last_authenticated_at`). Keep `central_session_id` (UUIDv7) as permanent PK with `machine_id`/`enrollment_id` as attachment columns for future Fly/OIDC VM hydration, and 2-method `LocalSecretSealer` seam on Router.
- **`D96` (Settled — A):** Migration `0017` renames `actor_sessions -> actor_machine_sessions` and keeps `access_actor_identities` until `DEL-03` (`del-03-the-switch.ts` now explicitly tracks migrating ~60 callers & `DROP TABLE access_actor_identities`).
- **`D97` (Settled — B):** Create `workspace_collaborations` SQL table early inside `sessions/DEL-16` migration `0017`.
- **`D99` (Settled — A):** `wakes/DEL-02` cache keep-warm uses Central compiled provider defaults + sparse Central SQL `keep_warm_overrides` table (`session -> machine -> workspace -> org -> code default`).
- **`D100` (Settled — A):** Moving verification within the same milestone is Lead authority (`schedules-and-runs/DEL-01` core engine is distinct from `DEL-02`'s run-log/MCP; build `V3` Case 5 guard-removal witness for `approvals/DEL-03`).
- **`D101` (Settled — A):** Sequencing is Lead authority (do not escalate sequencing to owner). Ship D9 `ListOrganizationMachines` + `SetMachineWorkspaceAllowance` alongside M2.
- **`D102` (Settled — A):** Keep legacy `collaboration-central` & old staging workers on `askluna-production` untouched for a 48h cool-off, and **back up its database locally** before any future deletion.
- **OPEN (`D98` — M2 Milestone Lead settles with owner directly):** Previous card was cluttered; we discovered `actor_ended_session_addresses` is unnecessary machinery (`D63`) because single-active-`run_id` WebSocket ordering + `D95` `CrashRecovery` + `actor_machine_sessions` `state = 'ended'` already cover it, and `default_workspace_id` on `Welcome` contradicted `D79`. M2 Milestone Lead will get the owner's quick "yes" to drop `actor_ended_session_addresses` and honor `D79` before starting `sessions/DEL-16`.

---

## 6. Standing Guardrails (Non-Negotiable)

- **NEVER** stop, restart, or replace running production Codex Router Host processes (`Sunbook` & `Sunclaw`, currently `v0.1.176`) unless owner literally says `"replace the production Codex router process"`.
- **NEVER** delete old `collaboration-central` or legacy staging workers on `askluna-production` without explicit owner confirmation AND a local DB backup first (`D102`).
- **NEVER** run `gh run watch` without `--interval 60` (avoid GitHub API 403 rate limits).
- **ALWAYS** run `cargo` with `env -u CC -u CXX`; UUIDv7 only; injected clock only; no Python in `codex-router`.
- **NEVER** print secrets, raw `op://` refs, Cloudflare account IDs, or personal emails in logs, pages, or PRs.
- To serve the Demistify docs locally for the owner when needed, run a clean static server on `127.0.0.1:8782` pointing at `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac`.
