# Commission: 🦁 M2 Staging & `v0.1.180` Cutover Readiness Milestone Lead (`role-lead`)

- **Commissioned by:** 🦁 Initiative Lead (`antigravity-local / f5afce79-a3af-4a2e-98ee-fdcc508b2c07`)
- **Date / Time:** 5 December 2026, 02:55 EST
- **Role & Charter:** `role-lead` (`/Users/shravansunder/.gemini/config/plugins/sunstack-workflow-v2/skills/role-lead/SKILL.md`), operating under `practices-manage-agents` (`/Users/shravansunder/.gemini/config/plugins/sunstack-workflow-v2/skills/practices-manage-agents/SKILL.md`).
- **Target Integration Pin:** `agentswitchboard/agent-collaboration` `origin/main` @ **`6766fecb1dd175a9979401e2e862b313edbb6122`**
  - Workspace package version: **`0.1.180`** (already bumped in `#521` and preserved in `#522`)
  - Central SQL migrations: **`0001–0027`** (gap-free; `0027_portable_sessions_and_workspace_bots.sql` landed in `#521`)
  - Landed M2 Goal #1 + Goal #2 chain on `origin/main`:
    - **PR `#519`** (`9f175b6f6`): Approvals `DEL-12` Mac Approval Core
    - **PR `#520`** (`60b595f6c`): Dedicated `chmod 0600` `credentials.sqlite` (`switchboard-credentials-store`), `ProviderKind::Antigravity` registration, widened `fast` `Option<String>` text, `D76` running-session settings authority
    - **PR `#521`** (`6cf0487b7`): Central migration `0027` Portable Sessions (`D111` Option A `AuthorizeSessionReattachment` / `ReattachSession`) + `Workspace Bot` (`actor_workspace_bots`, `D112`) + version `0.1.180`
    - **PR `#522`** (`6766fecb1`): Hop 1 per-session MCP Bearer/stdio proof + authenticated fail-closed same-Mac `create_admitted()` intake + Goal #2 Cross-Mac `CreateSession` over Central `CallMac` (`#487`) + ABA/detached grant fencing
- **Dedicated Worktree:** `/Users/shravansunder/code/projects/codex-router.m2-staging-v01180` (checked out at `6766fecb1dd175a9979401e2e862b313edbb6122`)
- **Board Coordinates (`central.getagentswitchboard.com`):**
  - Workspace `Switchboard`: `01a22cbe-5137-73dd-920f-768512de55a1`
  - Project / Work-Trail `Central & Mac`: `01a22d5b-789d-7e50-847c-b70986cde086`
  - Staging Thread: `01a234dc-804c-78b1-b906-b7e336fe05aa`
  - M2 Thread: `01a22f16-d28a-79d2-9f39-25f94784048b`

---

## Mandatory Scope — Fresh-Store Two-Mac Staging Proof (`a02` Tokio + `a03` Cloudflare) & 5:00 AM Cutover Readiness

Per `initiative/D110`–`D117`, execute fresh-store staging verification on **BOTH** staging hosts (**`a02` Tokio on `Sunclaw`** AND **`a03` Cloudflare Workers**, migrating fresh from `0001` through `0027` — check `.agents/skills/verify-codex-router/SKILL.md` and `crates/tailnet-verification-host/README.md` for declared-target and debug-signing rules!) proving:

1. **Goal #1 — Real-Session Wakes & Keep-Warm + Hop 1 MCP + `0600 credentials.sqlite`:**
   - Isolated debug Router builds signed via `scripts/cargo_debug_signing_runner.sh --sign-only <binaries>` (NEVER unsigned; NEVER touching production `~/.codex-router` or running prod `codex-router`!).
   - Real session creation via Central-authenticated `create_admitted()` (confirm unproven callers and non-owner `bypassPermissions` fail closed / Central-approval gated; zero local-socket bypass) across **Claude**, **Cursor**, and **Antigravity ACP** (as host credentials/binaries permit; list any unavailable vendor binary honestly as unverified with exact reason).
   - Verify `chmod 0600` `credentials.sqlite` stores `machine_identity` + `session_credentials` with **ZERO** auth secrets in `machine_local.sqlite` or `provider-operations.sqlite`.
   - Verify Hop 1 per-session MCP proof works end-to-end (no shared secretless URL, no secret in bash `env`).
   - Verify **live Wakes + Keep-Warm** fire and deliver cleanly across two Macs (`Sunbook` &harr; `Sunclaw`) on both **`a02` (Tokio)** and **`a03` (Cloudflare Workers)**, including reconnect/reopen durability.
2. **Goal #2 — Cross-Mac `CreateSession` over Central `CallMac` (`#487`):**
   - Signed-in Owner AND live Parent Session on Mac A (`Sunbook`) creates a live registered session / Delegate on Mac B (`Sunclaw`) over Central `CallMac` &rarr; verifies automatic Parent &rarr; Delegate creation when workspace allowance & non-full-access rules hold, verifies refusal when unallowed/bypassPermissions, and verifies the newly created remote session receives DMs and Wakes!
3. **Central Approvals (`DEL-12` / `DEL-08` staging proof) & Portable Sessions (`0027`) / `Workspace Bot` (`D112`):**
   - Verify Central Approvals (`100%` Central, zero local bypass) end-to-end on staging.
   - Verify fresh `0001–0027` schema health, `actor_workspace_bots` / `Workspace Bot` wire contract, and Central `AuthorizeSessionReattachment` / `ReattachSession` on staging (explicitly noting that the shipping Mac-side CLI/Host reattach caller & replacement-credential upsert command is still a separate follow-up slice if not yet wired).
4. **5:00 AM Owner One-Command Cutover Readiness Runbook:**
   - Produce a crisp, verified cutover readiness receipt & exact command checklist at `docs/initiatives/2026-11-central-and-mac/projects/2026-11-staging/v0.1.180-cutover-readiness.md` (exact `main` SHA, exact `0001–0027` staging receipts on `a02` & `a03`, exact `v0.1.180` tag + `.github/workflows/release.yml` + `node verification/tooling/publish-homebrew-tap-local.ts` + prod Central cutover steps, plus any open risks/unverified items).

---

## Hard Safety & Governance Boundaries (NON-NEGOTIABLE)

1. **ZERO PRODUCTION MUTATIONS — HELD STRICTLY FOR OWNER 5:00 AM GO:**
   - **NEVER** deploy production Central (`central.getagentswitchboard.com`).
   - **NEVER** push git tag `v0.1.180`, trigger `.github/workflows/release.yml`, or push `homebrew-taps`.
   - **NEVER** stop, restart, or replace running production `codex-router` on **`Sunbook`** or **`Sunclaw`**.
   - **NEVER** print secret values, raw `op://` refs, account UUIDs, or credential-bearing command output.
2. **Standing Model Roster (`initiative/D117`) & Strict Sidekick Provenance (`practices-manage-agents`):**
   - Commission your own Sidekicks only (**never** native subagents for Implementer, Verifier, or Reviewer!):
     - **🐒 Implementer (only if a concrete staging defect requires a targeted PR fix):** **Opus 5.5** (`claude-local`, Claude lineage)
     - **🔬 Verifier:** **Sol** (`codex-local`, `gpt-6.2-sol` high, OpenAI lineage)
     - **🔎 Reviewer (if any fix PR is opened):** **Sol** (`codex-local`, `gpt-6.2-sol` high, OpenAI lineage)
   - **Preflight Auth Note:** Check `claude-local` and `codex-local` at startup (earlier at `01:16 EST`, one `codex-local` session hit a `Daybreak Blue` hardware-key auth message). If `codex-local` or `claude-local` hits an auth/hardware-key gate, **report the exact capability gap immediately to 🦁 Initiative Lead (`f5afce79`)** — never silently substitute a subagent or violate different-lineage provenance!
3. **Disk Preflight:** Lane 2 (`887eedd7`) is running `/sunstack-dev:practices-cleanup` on `codex-router.m2-goal2-remote-create` (`56 GiB`) right now. Confirm `df -h /` shows **`>= 40 GiB` free** before running `cargo build` (wait 2 minutes if Lane 2's cleanup is still finishing).
4. **If Any Real Staging Defect Is Found:** Open a narrow, clean PR off `origin/main` with full 4-Receipt Gate & Sidekick provenance and post on M2 thread `01a22f16-d28a-79d2-9f39-25f94784048b` + DM `f5afce79` for immediate merge.
5. **No Idle Spinning:** Post milestones on Staging thread `01a234dc-804c-78b1-b906-b7e336fe05aa` + DM `f5afce79`, clean up any temporary debug hosts/worktree build bulk via `/sunstack-dev:practices-cleanup` when finished, and park cleanly idle once the verified staging receipts + 5:00 AM cutover runbook are delivered!
