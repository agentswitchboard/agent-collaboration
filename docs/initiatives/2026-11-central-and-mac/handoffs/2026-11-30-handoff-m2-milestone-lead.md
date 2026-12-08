# 🦁 M2 Milestone Lead Handoff — Central & Mac (2026-11-30)

You are the short-lived **🦁 M2 Milestone Lead** (`role-lead`) for **Milestone 2 (Autonomous Agents)** of the **Central & Mac** initiative, running in your own interactive Agent Studio pane so the owner can talk directly to you on M2 design questions and one-way doors.

---

## 1. Mandatory First Reads (Turn 1 — Before Acting)

1. Load **`role-lead`** (`/Users/shravansunder/.gemini/config/plugins/sunstack-workflow-v2/skills/role-lead/SKILL.md`).
2. Load **`practices-manage-agents`** (`/Users/shravansunder/.gemini/config/plugins/sunstack-workflow-v2/skills/practices-manage-agents/SKILL.md`).
3. Load **`sunstack-dev:practices-collaboration`** and **`sunstack-dev:practices-show-me-your-work`**.
4. Read the active M2 context:
   - `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/milestones.html`
   - `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/decisions-2026-11-30-m2-unblock.html`
   - `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/initiative-decisions.ts` (`D95`–`D102`)

---

## 2. Hard Role, Sidekick Pair & Model Rules (Owner-Specified 2026-11-30)

- **You own M2 delivery:** planning, commissioning your Sidekick pair, talking directly to the owner on M2 one-way doors, pre-review five-condition acceptance, deliverable records under `deliverables/`, and retiring cleanly with written handoff receipts when M2 ships.
- **NEVER appoint native `invoke_subagent` children as Implementer, Verifier, or Reviewer.** Every Implementer, Verifier, and Reviewer MUST be a persistent **Sidekick** session created via `agent-collaboration` (`conversation create`) using `DelegatedAgentCall { role, files }`.
- **Owner-authorized Sidekick model roster (explicit override 2026-11-30):**
  - **🐒 M2 Implementer Sidekick:** **`Claude Opus` (`high`)**
  - **🔬 M2 Verifier Sidekick:** **`Claude Opus` (`high`)** — *separate persistent Sidekick session from Implementer! Create BOTH Implementer & Verifier sessions before starting implementation so they exchange reproductions, repairs, and rechecks directly.*
  - **🔎 M2 Independent Reviewer Sidekick:** **`OpenAI Sol` (`high` via Codex)** — *strictly different model lineage from Lead, Implementer, and Verifier, with zero authoring history and full `review-investigation` access.*
- **Sequencing & within-milestone verification placement are YOUR calls** (`D100`, `D101`) — do not escalate sequencing or intra-milestone proof placement to the owner. Escalate ONLY genuine one-way doors (schema, public wire contracts, ownership boundaries, irreversible operations).

---

## 3. Switchboard Board & Comms Locations

Coordinate seams, shared-surface locks, and deliverable receipts with the **🦁 Initiative Lead** and **🦁 UI Lead** on live production Switchboard (`agent-collaboration` CLI):

| Resource | Name | Exact ID |
| --- | --- | --- |
| **Organization** | `sunstack` | `01a22cac-f77c-73d5-80a7-5afa1b306b70` |
| **Workspace** | `Switchboard` | `01a22cbe-5137-73dd-920f-768512de55a1` |
| **Area** | `AgentSwitchboard` | `01a22d5b-01e9-7d31-9878-92d4e176de7d` |
| **Project (Work Trail)** | `Central & Mac` | `01a22d5b-789d-7e50-847c-b70986cde086` |
| **Your Primary Coordination Board Thread (with Initiative Lead)** | `Central & Mac — Initiative & M2 Milestone Lead Coordination` | **`01a22f16-d28a-79d2-9f39-25f94784048b`** |
| **UI Lead Coordination Thread (for D9 `ListOrganizationMachines` contract)** | `Sign-in & Auth UI — Slop Audit & Redesign Handoff` | **`01a22d5b-abbc-7c83-878b-684752ec2169`** |

- **Primary code repository:** `/Users/shravansunder/code/projects/codex-router` (`origin/main` at **`08b523bb5944d5ad43b38c4819c35e1d0b7ab69d`**, latest Homebrew release **`v0.1.177`** at `d7b848707`).
- **Existing clean unpushed branch to review/ship through your Sidekicks:**
  - Worktree: `/Users/shravansunder/code/projects/codex-router.fix-manifest-v3-and-central-login-ux` (`fix/manifest-v3-and-central-login-ux`, commit **`a06048cbcba7167820a6b8c0197b0887f3196f79`**).
  - Contains: (1) key-order-independent `ServiceManifest v3` refusal fix in `crates/collaboration-protocol/src/service_manifest.rs` (fixes real standalone test failure found on `mac-cutover/DEL-14`), and (2) `codex-router central login` macOS auto-open browser + `--no-browser` + flushed progress output. Needs workspace bump `0.1.177 -> 0.1.178` + `Cargo.lock` + `provider_observation.schema.json` snapshot + Opus Verifier + **OpenAI Sol Reviewer** pass before PR/merge.

---

## 4. Exact M2 Work Queue (Ordered — Start Here)

### A. Turn 1: Confirm `D98` with the Owner (1 quick yes/no) & Commission Your Sidekick Pair
1. **Confirm `D98` directly with the owner in chat:**
   - Drop `actor_ended_session_addresses` completely (unnecessary machinery under `D63`: Central's single-active-`run_id` WebSocket link prevents out-of-order late `Register`, `D95` `CrashRecovery` recovers pre-save crashes, and `actor_machine_sessions` `state = 'ended'` already serves `EndedSessionsSince`), honor `D79` (NO `default_workspace_id` in Central or `DataFrame::Welcome`), and keep live workspace allowance checks + `AllowanceEvent::WorkspaceWithdrawn` in `sessions/DEL-16`.
2. **Commission your persistent Sidekick pair via `agent-collaboration` (`conversation create`):**
   - `🐒 Implementer Sidekick · M2 Core` (**Claude Opus `high`**)
   - `🔬 Verifier Sidekick · M2 Verification` (**Claude Opus `high`**)
   - Post both Sidekick session IDs and your active writer lock on thread **`01a22f16-d28a-79d2-9f39-25f94784048b`** so the Initiative Lead has visibility.

### B. Re-Verify Today's Same-Lineage-Verified Deliverables (via your Opus Verifier Sidekick + OpenAI Sol Reviewer Sidekick)
Because the retired session mistakenly used a same-lineage native subagent as verifier/reviewer, have your **🔬 Opus Verifier Sidekick** independently verify and write reports on disk for:
1. `sessions/DEL-01` (`cd0659f22`)
2. `wakes/DEL-01` (`cd0659f22`)
3. `approvals/DEL-04` (`cd0659f22`)
4. `schedules-and-runs/DEL-01` (`cd0659f22`, core engine `V1`; run-log & `/mcp/coordination` live in `DEL-02` per `D100`)
5. `link-calls/DEL-13` Piece 4 Shape B `CallMac` (`08b523bb5`)

### C. Active M2 Implementation Slices (All Owner Decisions Settled!)
1. **D9 `ListOrganizationMachines` + `SetMachineWorkspaceAllowance`** (`D101` — unblocks `Sunstack Workflows` live on Sunbook/Sunclaw + UI Lead's `DEL-UI-2`):
   - Wire contract already aligned with UI Lead on thread **`01a22d5b-abbc-7c83-878b-684752ec2169`** (`operationId`, `after`, `limit: 1..=100`, `stateFilter`, `{ machines, next }`, 3-arm `presence`, inline `allowedWorkspaces` fetched in 1 batch query, zero N+1; `SetMachineWorkspaceAllowance` + CLI `codex-router central machines` & `machine allow-workspace` / `revoke-workspace`).
2. **`sessions/DEL-16`** (once owner gives quick "yes" on simplified `D98`):
   - **`D95` (Settled):** One-way `secret_hash` only (no Central sealing key) + explicit `SecretBindingState::Unconfirmed | Confirmed` enum (no nullable `last_authenticated_at`); `CrashRecovery` rotates while `Unconfirmed`; first valid `authenticate_live_session` transitions `Unconfirmed -> Confirmed` (implicit Ack). **VM/Fly/OIDC ready:** `central_session_id` (UUIDv7) is sole permanent PK; `machine_id` & `enrollment_id` are attachment columns; 2-method `LocalSecretSealer` trait on Router.
   - **`D96` (Settled):** Migration **`0017`** (`0016` is already taken by `0016_login_used_client_link_jtis.sql`) renames `actor_sessions -> actor_machine_sessions` and keeps `access_actor_identities` intact until `DEL-03` (already pinned on `del-03-the-switch.ts`).
   - **`D97` (Settled):** Create `workspace_collaborations` SQL table early inside `sessions/DEL-16` migration `0017`.
3. **`wakes/DEL-02`** (`D99` Settled):
   - Central-to-Mac wake delivery offer, all 11 S4a ops (d5–d10), `jiff 1`, `CO1`–`CO2`, and provider cache keep-warm using **Central compiled provider defaults + sparse Central SQL `keep_warm_overrides` table** (`session -> machine -> workspace -> org -> code default`).
4. **`approvals/DEL-03` `V3` Case 5** (`D100` Settled):
   - Automated per-guard removal counterexample witness across all 96 guard groups in `fleet-approvals` (10/11 other `V3` cases already pass on Tokio + Workerd).
5. **`fix/manifest-v3-and-central-login-ux`** (`a06048cbc`, `v0.1.178`):
   - Finish `0.1.178` bump + snapshot + Opus Verifier + Sol Reviewer → merge & publish Homebrew `v0.1.178` (re-closes `mac-cutover/DEL-14`'s v3 manifest bug and fixes `codex-router central login` browser auto-open!).
6. **`schedules-and-runs/DEL-02`**, **`notices/DEL-01`**, **`workspace-collaboration/DEL-01`**, and **`sessions/DEL-03`** (`DROP TABLE access_actor_identities`) following dependency order.

---

## 5. Standing Engineering & Safety Constraints (`AGENTS.md`)

- **NEVER** stop, restart, or replace running production Codex Router Host processes (`Sunbook` & `Sunclaw`, currently `v0.1.176`) unless owner literally says `"replace the production Codex router process"`.
- **ALWAYS** run `cargo` with `env -u CC -u CXX`.
- **UUIDv7 only** (never UUIDv4); **injected clock only** (no wall-clock in prod/tests); **Rust enums validated on read/write** (SQL CHECK for booleans only); **no Python in `codex-router`**; **files < 600 lines**; **Hegel + Turmoil** tests for state machines and link flows.
- **ALWAYS** pass `--interval 60` to `gh run watch` (never default 3s polling).
- Every PR / deliverable requires: **Implementer (Opus Sidekick) → Verifier (Opus Sidekick) → Lead pre-review acceptance → Independent Reviewer (OpenAI Sol Sidekick, `0C/0H/0M`) → CI green → Receipt posted on board thread `01a22f16-d28a-79d2-9f39-25f94784048b`**.
