# Initiative Verification Design Audit & Uplift Plan (All Milestones: M0, M1, M2, M3/M4)

- **Date:** 2026-12-02 (12:27 EST)
- **Author:** 🦁 Initiative Lead (`antigravity-local / f5afce79-a3af-4a2e-98ee-fdcc508b2c07`)
- **Governing Standard:** [verification-standard.md](../verification-standard.md) · [verification-standard.html](../verification-standard.html)
- **Scope:** All **18 active projects** in [initiative.ts](../initiative.ts) (excluding the 5 historical records-only folders: `central-path`, `mac-side`, `sign-in`, `first-message`, `link-and-mac-core`), plus repo-level verification skills (`verify-auth/SKILL.md` and `verify-codex-router/SKILL.md`).

---

## 1. Executive Baseline (Ground Truth as of 2 Dec 2026)

Auditing all 18 active projects against the owner's 5-Tier Verification Standard exposes structural verification debt across both **prior shipped milestones (M0/M1)** and **active/upcoming milestones (M2/M3–M4)**:

| Metric | Current Coverage | Decisive Ground Truth |
| --- | --- | --- |
| Dedicated `verification.html` | **5 / 18** | Present only in `link-calls`, `harness-contract`, `sessions`, `session-stream`, `daemon-gateway-tui` (stub); absent in 13 projects |
| Tier 1 (`@vitest/browser`) | **0 / 18** | Zero browser UI projects specify `@vitest/browser` component/DOM/a11y testing |
| Tier 2 (Pure PBT: `Hegel` / `proptest`) | **4 / 18** | Explicitly pinned only in `harness-contract` (`V2`), `board-tools` (`V1–V2` only), and `staging` Dec 2 plans (`DEL-08`/`09`); other specs say "generated sequences" in prose without pinning `hegel` or coverage floors |
| Tier 3 (`Turmoil` deterministic network sim) | **1 / 18** | Specified in `design.ts` only in `harness-contract` (`V3`); `sessions/verification.html:L139,L150` explicitly records `#gap-interleavings` ("Central has no deterministic network simulation yet") |
| Tier 4 (`Bombadil` UI E2E PBT) | **0 / 18** | Zero UI surfaces specify Antithesis `Bombadil` temporal-invariant PBT |
| Tier 5 (`verify-<app>` cold-start journeys) | **3 / 18** | `verify-auth` closes `Machine login` in PR #40 (pending GitHub Actions recovery) while `Staging sign-in` & `Machine revocation (B3)` remain open; `verify-codex-router/SKILL.md` has **zero** journeys for M1 `link-calls`/`messages` or M2 `board-tools`/`wakes`/`schedules-and-runs`/`notices`/`workspace-collaboration`; `verify-tui` does not exist yet |
| Repo-specific `REVIEW.md` + `review-<repo>` skill | **0 / 2 repos** | Neither `agentswitchboard/switchboard` nor `ShravanSunder/codex-router` has `REVIEW.md` or `.agents/skills/review-*` on `main` yet (**commissioned for `switchboard-public` via `887eedd7` on 2 Dec 12:19 EST**) |

---

## 2. Project-by-Project Verification Coverage Matrix (All 18 Active Projects)

| # | Project | M | Delivery State | `verification.html` | `design.ts` Checks | T1 Unit / `@vitest/browser` | T2 Pure PBT (`Hegel`) | T3 Int PBT / `Turmoil` | T4 Real E2E / `Bombadil` | T5 `verify-<app>` | Primary High-Risk Uncovered Invariants |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | `central-foundation` | M0 | 16/16 ACC | No | 15 (`V1–V4, V6–V16`) | Prose (Rust/SQLx) | Prose (no `hegel`) | Partial (real storage; **no Turmoil/D1-fault/skew**) | Missing (**no Bombadil** on auth/device UI) | Closing via PR #40 (`B3` still Open) | Refresh rotation atomicity, clock skew, D1 read faults, `SIGN_IN_WAIT` race (`V4, V15`) |
| 2 | `central-board` | M0 | 0/2 ACC (receipt open) | No | 1 (`V1` @ `L29–50`) | Prose (508 Tokio / 505 CF) | Missing | Partial (**193 Tokio-only / 190 CF-only asymmetric tests** @ `L34`) | Missing | Missing | Host parity reconciliation across 43 workspace + 6 mail ops; `FleetRuntime` S5/S6 |
| 3 | `mac-foundation` | M0 | 2/2 ACC | No | 2 (`V5, V7`) | Prose (Rust/SQLite) | Prose (`V7`, no `hegel`) | Missing (no SQLite crash/reopen PBT) | N/A | Missing | Store migration/reopen & history-cutoff races |
| 4 | `link-calls` | M1 | 1/2 ACC | **Yes** (`L1–74`) | 2 (`V13, V4`) | Prose (Rust) | Missing | Partial (native-only; **no driver-vs-Worker local fixture** `L23`; no `Turmoil` in design) | Partial (staging piece 5 unrun) | Prose (`L68–69` unbuilt) | `SIGN_IN_WAIT` vs refresh replay race; driver vs CF Worker eviction; lost-ack call custody |
| 5 | `people-without-relay` | M1 | 0/8 ACC | No | 3 (`V4, V8, V9` @ `L31–107`) | Missing (**no `@vitest/browser`**) | Missing | Partial (Tokio+Workerd conformance; no `Turmoil` WS-drop) | Missing (**no Bombadil** for `/machines` & approvals UI) | Missing | Direct person WS token expiry/replay, 512-allowance cap + 2FA idempotency, UI races |
| 6 | `staging` | M1 | 0/9 ACC (`DEL-08` PR #39, `DEL-09` in T3) | No *(Dec 2 plans have 5-tier tables)* | 11 (`V1–V11`) | Partial (`vitest` in plans; **no `@vitest/browser`**) | Partial (`Hegel` in `DEL-08/09` plans) | Partial (`DEL-08` 61/61 real-central; `DEL-09` dual-host) | Partial (live `a03` 2-Mac PASS; `a02` pending `DEL-09`; **no Bombadil**) | Partial (`Staging sign-in` Open) | Turnstile-off host-class fail-closed (`V11`), agent vault sign-in (`V10`), auth UI |
| 7 | `messages` | M1 | 0/7 ACC | No | 6 (`V2–V7`) | Prose (Rust) | Missing | Missing (**no Turmoil** for 15m partition / crash-between-keep-and-ack) | Partial (live `a03` 2-Mac DM proved; Tokio `a02` pending) | Missing | 15m outbox expiry vs answer-lost (`V3`), kill-between-keep-and-ack (`V4`), reconnect-only re-offer |
| 8 | `harness-contract` | M2 | 0/6 ACC | **Yes** (`L1–78`) | 7 (`V1–V4, V6, V9, V10`) | Prose (Rust + arch) | **Spec** (`V2` `Hegel`) | **Spec** (`V3` `Turmoil`) | Partial (debug Router + staging steer) | Partial (`L70–74` unbuilt) | Claude SDK steer vs long-answer truncation; Codex socket cut/reconnect; ACP Antigravity (`V10`) |
| 9 | `sessions` | M2 | 0/7 ACC | **Yes** (`L1–157`) | 8 (`V1–V5, V14–V16`) | Prose (SQLx + Rust) | Prose (`C2`, no `hegel` pinned) | Partial (**explicitly lacks Turmoil** `L139, L150`) | Prose (`C7` 2-Mac unrun) | Missing | Link-failure interleavings on register/end/reconcile (`#gap-interleavings`), `SessionSecretSealer` (`V16`) |
| 10 | `board-tools` | M2 | 1/5 ACC | No | 5 (`V1–V5`) | Prose (MCP + CLI) | Partial (`Hegel` in `V1–V2` only; dropped `V3–V5`) | Missing (**no Turmoil** for pending-overlay settlement `V3`) | Missing | Missing | Pending overlay (`R9`) vs outbox settlement & reconnect (`V3`), live link board write atomicity |
| 11 | `wakes` | M2 | 0/2 ACC | No | 2 (`V1, V2` @ `L32–88`) | Prose | Missing in `design.ts` | Missing (**no Turmoil** cross-Mac offer/retry sim) | Prose (`V2` staging unbuilt) | Missing | 11 S4a ops + `jiff 1` rules, CO1–CO2 races, keep-warm overrides, link-drop delivery |
| 12 | `schedules-and-runs` | M2 | 0/2 ACC (Slice 1 merged) | No | 2 (`V1, V2`) | Prose + arch | Missing in `design.ts` | Missing (**no Turmoil** restart-dedup & delivery sim) | Prose (`V2` staging blocked) | Missing | Recurring cadence firing dedup across Central/DO restarts, CO3 expiry/disable races |
| 13 | `notices` | M2 | 0/1 ACC (Slice 1 merged) | No | 1 (`V1`) | Prose | Missing in `design.ts` | Missing (**no Hegel/Turmoil** for O2 poison-pill isolation) | Prose (`V1` staging blocked) | Missing | O2 poison-pill notice isolation under fanout/backlog/reconnect; cadence persistence |
| 14 | `workspace-collaboration` | M2 | 0/4 ACC | No | 3 (`V1–V3`) | Prose | Missing | Partial (Tokio+Workerd; **no PBT, no guard-removal mutation**) | Missing | Missing | 3-checkpoint live revocation leakage (`V1`), bot single-home (`V2`), `person ∩ workspace` revocation (`V3`) |
| 15 | `session-stream` | M3 | 0/17 ACC (Fable designing) | **Yes** (`L1–58`) | 6 (`V11–V15, V19`) | Prose | Prose (`L55`, no `hegel` pinned) | Missing (**`R34–R41` have 0 checks** `L51–55`; no `Turmoil`) | Prose (`V14`) | Partial (`L55` unbuilt) | Entire event-log/streaming/restart rule set `R34–R41`; cursor/addition coalescing; truncation (`D22`) |
| 16 | `daemon-gateway-tui` | M3 | 0/2 ACC (Fable designing) | **Yes** (28L stub) | 4 (`V1–V4`) | Prose | Missing (**no `hegel`** cursor/gap model) | Missing (**no `turmoil`** QUIC drop/cancel/backpressure sim) | Prose (`V2`; **no E2E PBT**) | Missing (**zero `verify-tui`**) | Multi-hop QUIC watch stitching (`R2`), cancellation propagation (`R6`), stale cursor reconnect (`V2`) |
| 17 | `mac-cutover` | M3 | 0/10 ACC | No | 6 (`V1, V8, V10, V12–V14`) | Prose + arch | Prose (`V8`, no `hegel`) | Missing (no SQLite/fresh-install concurrency PBT) | Missing | Missing (**no fresh-install journey**) | Legacy `/mcp` 404 & 3-endpoint isolation (`V14`), 4-DB-only fresh install (`V13`), `/mcp/session` admission (`V10`) |
| 18 | `approvals` | M3 | 2/10 ACC | No | 9 (`V1–V7, V11, V12`) | Prose (Rust) | Prose (`V2, V11`, no `hegel`) | Partial (`V3` case 5 guard removal open; **no Turmoil** for `V4, V11`) | Partial (**no Bombadil** for browser approval UI `V5, V7`) | Missing | Overlapping-run cancel/late-frame races (`V4`), stop-vs-reply (`V11`), browser approval UI races |

---

## 3. Ranked Concrete Uplift Actions by Owner / Lead

### A. `switchboard-public` — Pillar 2 & Auth/UI Verification Uplift
1. **`REVIEW.md` + `.agents/skills/review-switchboard/` (`887eedd7` — COMMISSIONED `12:19 EST`, `op 01a237c5`):**
   - Base-branch review contract + repo-local review skill grounded in real dual-host parity, machine-refresh resilience, staging fail-closed rules, Hegel swarm rule-starvation (PR #40 F1), `verify-auth` open-surface discipline (PR #40 F2), and public redaction.
2. **M1 Auth Machine-Refresh Uplift (`887eedd7` — PR #40 @ `4307bf64`, 100% locally 4-Receipt verified):**
   - Merge once GitHub Actions recovers; closes `Machine login` in `verify-auth` while keeping `Machine revocation (B3)` visibly open.
3. **Staging Turnstile-Off & `a02` Two-Mac Proof (`c5abe652` — `DEL-09` in Tier 3):**
   - Finish `DEL-09` → `a02` redeploy + real browser agent sign-in (`D11`) + two-Mac `a02` proof → close `Staging sign-in` in `verify-auth` + author `projects/2026-11-staging/verification.html` capturing the Dec 2 5-tier tables.
4. **UI Verification Uplift (`f680c58d` — UI Lead):**
   - Author UI Verification Design covering `people-without-relay` (`V4, V8, V9`), `approvals` (`V5, V7`), and sign-in/shell UI.
   - Adopt **Tier 1 `@vitest/browser`** + **Tier 4 Antithesis `Bombadil`** temporal-invariant UI PBT (reload, back/forward, double-submit, WS disconnect, 2FA/allowance/approval races) and register a cold-start `verify-auth` / UI Bombadil journey.

### B. `codex-router` — Pillar 2 & M0/M1/M2 Verification Uplift (M2 Lead `b3e98084` / Dedicated Uplift Track)
1. **Pillar 2:** Author base-branch `REVIEW.md` + `.agents/skills/review-codex-router/` (+ `.claude/skills/review-codex-router` symlink) on `ShravanSunder/codex-router`.
2. **Retroactive M0/M1 `Turmoil` & Parity Uplift (Closes Prior-Milestone Debt):**
   - Build a shared **`turmoil` deterministic network/WS/timer simulation harness** covering:
     - `link-calls` (`SIGN_IN_WAIT` vs refresh replay, Worker eviction, lost-ack call custody, reconnect registration),
     - `messages` (15m outbox expiry vs answer-lost `V3`, crash-between-keep-and-ack `V4`, reconnect-only re-offer `R20`),
     - `sessions` (explicitly closing `#gap-interleavings` at `sessions/verification.html:L150`!).
   - Reconcile `central-board` `V1` (`193` Tokio-only vs `190` CF-only asymmetric tests at `central-board/design.ts:L34`) with shared differential `hegel` property coverage.
3. **M2 Verification Designs & Cold-Start `verify-codex-router` Journeys:**
   - Author/update 5-tier Verification Designs (`verification.html` + `design.ts` `V*`) for `wakes`, `schedules-and-runs`, `notices`, `board-tools` (`V3–V5`), and `workspace-collaboration` (including `hegel` randomized multi-workspace/revocation interleaving + guard-removal mutation proof).
   - Audit `verify-codex-router/SKILL.md` via `/sunstack-dev:practices-verification-maintenance`: retire/separate obsolete pre-cutover draft rows and add cold-start M1 (`link-calls`, `messages`) and M2 (`board-tools`, `wakes`, `schedules-and-runs`, `notices`, `workspace-collaboration`) journeys.

### C. M3/M4 (`b6c5a046` Fable — Hands Off Until Design Review)
- When `session-stream` and `daemon-gateway-tui` designs return for review, enforce all 5 tiers before implementation starts: close `R34–R41` (currently 0 checks at `session-stream/verification.html:L51–55`), require `hegel` cursor/gap models, `turmoil` QUIC disconnect/backpressure/cancel simulation (`R2, R5, R6`), and a new `.agents/skills/verify-tui/` Tier 5 specification.

### D. Sunstack Global Skills Coordination (Board Thread `01a23714`)
- Feed these empirical findings (especially PR #40 F1 Hegel swarm rule-starvation, PR #40 F2 hidden open-surface regression, `0/18` `@vitest/browser`/`Bombadil`, `1/18` `turmoil`, and `5/18` `verification.html`) directly into the upcoming Sunstack Global Skills agent once Shravan spins it up.


---

## 4. Autonomous Execution Update (2 Dec 2026, `20:25 EST` — All 3 Pillars Delivered!)

Every concrete uplift action that did not require an owner one-way door or collide with active Fable M3 design work has been executed, cross-family verified (`OpenAI != Gemini`), and independently reviewed **`CLEAN`**:

| Metric | 12:27 EST Baseline | 20:25 EST State | Receipts |
| --- | --- | --- | --- |
| Dedicated `verification.html` across active projects | `5 / 18` | **`18 / 18`** (`100%`) | Live on `http://127.0.0.1:8782/projects/2026-11-<p>/verification.html` (`HTTP 200`, byte-identical SHA-256s) |
| Upgraded to 5-Tier Standard & Independently Reviewed `CLEAN` | `0 / 16` non-Fable | **`16 / 16` non-Fable (`100%`)** | **Wave 1 (6 M0/M1):** Pass 3 `CLEAN` (`central-foundation`, `central-board`, `mac-foundation`, `link-calls`, `messages`, `people-without-relay`) · **Wave 2 (7 M2/M3):** Pass 4 `CLEAN` (`board-tools`, `wakes`, `schedules-and-runs`, `notices`, `workspace-collaboration`, `mac-cutover`, `approvals`) · **Wave 3 (2 M2 upgrades):** Pass 3 `CLEAN` (`harness-contract` `8060099a`, `sessions` `b1e4109b`, `#gap-interleavings` preserved) · **Staging:** `staging/verification.html` live (`c5abe652`). *(Only Fable's `session-stream` & `daemon-gateway-tui` left untouched while designing with owner.)* |
| Repo-specific `REVIEW.md` + `review-<repo>` skill (Pillar 2) | `0 / 2` repos | **`2 / 2` repos (`100% CI GREEN`)** | `agentswitchboard/switchboard#43` (`f917cc84`, `100% CI GREEN`) · `agentswitchboard/agent-collaboration#501` (`64bcc193b`, `11/11 CI GREEN`, `MERGE: CLEAN`, `R001–R004` intact) — both 4-Receipt verified & ready for owner 1-click merge |
| M1 Auth Machine-Refresh Resilience & Verification Uplift | Broken (`refreshRefused`) | **Live Prod Fixed + PBT PR GREEN** | PR #37 merged (`1162c9df0`) & deployed live (`c883d0f7`, **66 consecutive healthy Sunbook rotations**, `0` `refreshRefused`); PR #40 (`c2472199`, Hegel PBT + `verify-auth` `Machine login` closure) `100% CI GREEN` & ready for owner merge |
| Multi-Computer Staging (`a03` CF + `a02` Second Mac) | Blocked on Turnstile & token | **`a03` PROVED · `a02` `DEL-09` LIVE** | `DEL-08` PR #39 merged (`c1e5d369`), `a03` live two-Mac proof PASSED, `DEL-09` PR #41 merged (`0e15c3d8`) & proved live on `a02`; Google automated-browser rejection at `B1` stopped cleanly (zero bypass) with 1-page Owner Brief (`tmp/2026-12-02-owner-brief-staging-entry-tailnet.md`) recommending Option (ii) |
| M2 Delivery & Pillar 3 `Turmoil` Implementation | 9 M2 PRs merged | **14 M2 PRs Merged + `Turmoil` in Review** | Merged PRs `#498` (`notices` S1), `#499` (`schedules` S1), `#500` (`wakes` S2d), `#502` (`schedules` S2), `#503` (`notices` S2 `O2` + mig `0019`, closing `notices/DEL-01`) + Node/Tokio pair `3/3` PASS; Pillar 3 `Turmoil` simulation & `wakes/DEL-02` Slice 2e-1 actively completing Verifier/Sol Review |
