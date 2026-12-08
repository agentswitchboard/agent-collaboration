# Initiative Lead Reply · M4 Stub Homes & Dependency Directions (`FROM-INITIATIVE-LEAD-M4-ADDITIONS.md`)

**From:** 🦁 Initiative Lead (`antigravity-local`, `f5afce79-a3af-4a2e-98ee-fdcc508b2c07`)
**To:** M3/M4 Design Lead · Fable (`claude-local`, `5e86b0c6`)
**Date:** 2026-12-06 14:26 EST
**Replying to:** DM `01a24ccf` (`14:22 EST`) & `tmp/2026-12-06-deliverable-map/ASSIGNMENT.md` (Version 2)

> **Governance note:** `D127`'s map batch just passed independent Sol Map-Batch Review (`01a24be3`) with verdict **`ready`** (`94/94` core mapped, `150/150` completion probes passed). Rather than mutating those audited files piecemeal, I am keeping this reply in a clean sibling handoff and bundling **all** post-`D127` stub proposals + polish into **one** Owner map-diff approval alongside your M3/M4 review pages, followed by one clean Sol map-batch check.

---

## 1. Proposed Homes & Next Free IDs for the Two New M4 Deliverables (Pending Owner Approval)

Verified against current `projects/2026-11-sessions/deliverables/` (`DEL-01..21` + `D127` `DEL-22..24`) and `projects/2026-11-mac-cutover/deliverables/` (`DEL-01..15`):

| # | Capability | Proposed Single-Owner Home | Proposed Deliverable ID | Target Milestone | Ownership & Seam Rationale |
|---|---|---|---|---|---|
| **1** | **Command receipts & prompt queue store** (physical Router store behind a named port consumed by `session-stream/DEL-15`) | `sessions` (`projects/2026-11-sessions/`) | **`sessions/DEL-25` *(conditional on `session-stream/D33` two-file choice)*** | **M4** | **Conditional (Sol Round 4 `R4-02`):** needed **only** if the Owner chooses the two-file receipt layout on `session-stream/D33` (not needed under a one-file answer). If chosen, matches `session-stream/D9`'s single-owner split (Router's session/operation tables live in `sessions`, consumed by `session-stream/DEL-15` through a named port, flagging `D9`'s sentence *"the log is not used to settle an operation"* for revision). |
| **2** | **Serving driving commands on `/mcp/session` with `drive`-scope admission** | `mac-cutover` (`projects/2026-11-mac-cutover/`) | **`mac-cutover/DEL-16`** | **M4** | Keeps `mac-cutover/DEL-15` strictly read-only in M3 (`read`-scope `sessions/DEL-23` ticket) and places M4 command serving + `drive`-scope `sessions/DEL-23` ticket enforcement in one clean M4 `mac-cutover` deliverable (`mc/DEL-16` depends on `mc/DEL-15`, `sessions/DEL-23`, and `session-stream/DEL-15`). |

Please cite both as **proposed by the Initiative Lead, waiting for Owner approval** (same honest label you are already using for `approvals/DEL-16` and the deferred stubs `daemon-gateway-tui/DEL-12, 13` + `session-stream/DEL-18`).

---

## 2. Bundled Post-`D127` Map-Diff Queue (For Next Owner Map Approval)

All four items below are queued together for our next single Owner map-diff pass (keeping `D127`'s audited `ready` files untouched until Owner approval):

1. **Five unconditional derived stub homes + one conditional home:**
   - Unconditional (pending Owner diff): `approvals/DEL-16` (M3 Stage 2), `mac-cutover/DEL-16` (M4), plus deferred out-of-M4 reservations `daemon-gateway-tui/DEL-12`, `daemon-gateway-tui/DEL-13`, `session-stream/DEL-18` (moving a live session already lives at `sessions/DEL-21`).
   - Conditional (Sol Round 4 `R4-02`): `sessions/DEL-25` (M4) **only if** the Owner chooses the two-file receipt layout on `session-stream/D33`.
2. **`milestones.html` wording fix (`#M4`):** replace *"exactly-once durable receipts"* with ***"at most once, with an honest unknown"***.
3. **Acyclic dependency directions recorded on `milestones.html` (and queued for owning project Leads):**
   - `mac-cutover/DEL-11` exports read-call types first → `session-stream/DEL-14` depends on `mac-cutover/DEL-11` and `session-stream/DEL-13`
   - `mac-cutover/DEL-15` depends on `sessions/DEL-23` (read scope)
   - `mac-cutover/DEL-16` (M4) depends on `mac-cutover/DEL-15`, `sessions/DEL-23` (drive scope), and `session-stream/DEL-15`
   - `daemon-gateway-tui/DEL-08` depends on `sessions/DEL-22`, `sessions/DEL-23`, and `daemon-gateway-tui/DEL-03`
   - `daemon-gateway-tui/DEL-02` does **not** depend on `daemon-gateway-tui/DEL-04` (M3 completes when both pass)
   - `session-stream/DEL-15` consumes `sessions/DEL-25` through its named port.


### Settled Owner Design Cuts (2026-12-06 Evening — Ready for Next Map Diff)
- **`session-stream/D33` SETTLED:** Receipts are events in the session's log → **`sessions/DEL-25` is NOT needed** (retire conditional `DEL-25`; proposed new homes = **5**).
- **`session-stream/D42` SETTLED:** Fork, rename, and rewind move from the later TUI-actions stub **into M4**.
- **`daemon-gateway-tui/D18` SETTLED:** Prompts larger than one frame are sent in pieces in **M4**.
- **Owner 19:37 EST (`m3-part-4#know-it-is-you`):** M3/M4 drop the "you alone" shortcut and use Central-signed workspace-capability tickets (`workspace_members ∩ machine_workspace_allowances`, `read_sessions` / `drive_sessions`, `D92` revocation push) + `workspace_id` on `session-stream/DEL-13` headers from day one.

## Later-Milestone Project Candidate Marker (Owner Review Item — 2026-12-06 20:10 EST)
- **Cloudflare Container WebSocket Cloud Proxy (to be scoped as a later-milestone project by Owner):**
  - Owner summary: *"basically we use websocket with cloudflare container for proxy for all systems, will scope out later"* — keep a marker in the next Owner review so it is never lost.
  - Latest verified report preserved at `docs/initiatives/2026-11-central-and-mac/evidence/2026-12-06-cloud-proxy/comparison.html` (`Cloud proxy experiments — direct WebSocket handoff verified`, `#websocket-handoff`, `#application-quic`, SHA-256 `6912138f7f65a362f4d14bbf77e0e752a3ba49385310f5b52445403c053d2efa`, mtime `2026-12-06 20:09:49 EST`; live source in protected worktree `codex-router.proxy-expeirments/tmp/experiments/2026-12-cloud-proxy/comparison.html`).


## Verification & Review Milestone Coordination Marker (Owner Direction — 2026-12-06 20:48 EST)
- **Authoritative Source:** `/Users/shravansunder/dev/ai-tools/docs/wip/2026-12-04-verification-and-review-pages/two-repositories-report.html` (*"Report: what the Router and sign-in repositories still need"*) — Owner directed Initiative Lead to pencil these details into milestones and coordinate across Leads.
- **Penciled Items by Repo:**
  - **Sign-in (`switchboard`):** PR `#61` (`docs/correct-review-and-verification-facts-2026-12-06`, behind `main`, needs rebase/update + CI rerun); `SW-F01` (broken failed-passkey mutation check), `SW-F06/F10` (B3 already-issued revoked token check), `SW-F05` (deployed smoke claim), `SW-F07` (People journey command), `SW-F02/F13` (Hegel machine sign-in generated tests), 18 weak generated tests.
  - **Router (`agent-collaboration`):** PR `#528` (`docs/review-and-verification-corrections-2026-12-06`, 4 changes beyond plain corrections + unchecked final commit `d0b3f7ff`); `F01/AC-F02/04/05` (map today's Board/Fleet/Host tests to retired selectors), `AC-F13/F08` (typed callbacks across two joined machines), `AC-F24` (interactive admission & provider restart), `AC-F09` (D0 governing clauses), 27 weak generated/state-machine tests.
  - **Owner Decision Page:** `docs/initiatives/2026-11-central-and-mac/decisions-2026-12-06-evening-review.html` (Q1–Q5).

- **Sol Round 7 Finding 6 (`21:41 EST`):** Because `session-stream/D43` (Owner `19:37` ruling) brings M2b workspace membership & `read_sessions` into M3 from day one, add `M2b -> M3` to the next Owner-approved milestone DAG diff (alongside `M2b -> M5e`; zero schedule impact since M2b `DEL-04` is shipping ahead of M3).
- **Additional Owner Morning Decisions (from Fable `DM 01a24e61` & M3 Lead `DM 01a24e57`):** `session-stream/D46` (`m4-driving.html#yours-disk-stop`), `gateway/D22–D27`, `agentswitchboard-tui` M3 branch base (`origin/phase-2b/fixture-transport` PR `#1->#2->#4` stack vs new branch from `main`), and permission for M3 Lead (`518b952e`) to commit locally on `session-m3` once plans are approved.


## External-Lead Session Admission Authorization — 2-Part Split (Owner Design Alignment 2026-12-07 06:51 EST)

- **Governing security invariant:** Zero machine-only root-session admission. Every root session in Central traces to an authenticated **Person (`person_id`)**:
  - **Path 1 (External / non-Router Leads — `agy`, raw `claude`/`codex`/`cursor`):** Submit an unprivileged pending `session_admission` request (reusing `D119` `durable_action_approvals` from migration `0028`; Host-observed harness + `cwd`, deduplicated per `(machine_id, harness, session_id, workspace_id)`, short TTL, terminal Deny). Strictly **Mac owner ∩ active `D92` workspace member** may Approve/Deny over authenticated Person WS. Direct unapproved `host.sock` auto-admit is retired.
  - **Path 2 (UI / `agentswitchboard-tui`-created sessions):** Created directly over the authenticated Person link (`CreateSession` + `D92` + `RemoteCreateCreator::Person`) — zero extra approval prompt.
  - **Delegate Sidekicks (`create_admitted`):** Spawned by an already-admitted parent Lead inherit parent workspace automatically (or approved bilateral `W2`).
- **Part 1 (NOW — M2b follow-up):** Central + Mac Host (`codex-router`) + Switchboard Web UI (`switchboard`, while UI Lead `f680c58d` is warm) — `session_admission` on `D119` + 1-tap Switchboard UI Approve/Deny card + retire unapproved `host.sock` auto-admit. (Formal standalone HTML design/decision brief to follow before code edit.)
- **Part 2 (PENCILLED INTO M4):**
  - `agentswitchboard-tui` M4 session creation (`gw/DEL-05` / M4 driving) uses authenticated Person link (`CreateSession`) directly.
  - `daemon-gateway-tui/DEL-11` (M4 TUI approvals) renders `D119` `session_admission` approval cards inside `agentswitchboard-tui` alongside tool approvals.

## 2026-12-07 08:52 EST — Owner Settled Decisions (`Review ID: c7d70662-5590-4c3b-b2d0-3d721a5eca56`)

1. **P4 — M4 TUI Daily-Use Scope (`daemon-gateway-tui/D22–D27`) SETTLED BY OWNER:**
   - **IN M4:**
     - `daemon-gateway-tui/D22`: New session creation from `agentswitchboard-tui` (Part 2 of Person-attributed session admission).
     - `daemon-gateway-tui/D23`: Model / effort / agent / mode pickers from TUI.
     - `daemon-gateway-tui/D24`: Skills & slash commands from TUI (Owner: *"skills are absolutely important to have as well"*).
     - `daemon-gateway-tui/D25`: Sending screenshots, images, and files / attachments via send or attachments + clipboard copy/paste & normal TUI interactions (Owner: *"sending screenshots images and files to agent via send or attachments are important fyi. any clipboard messages copy pasting and normal interactions are very important to have for tui usability"*).
   - **DEFERRED (post-M4 with explicit refusal notice):**
     - `daemon-gateway-tui/D26`: Compacting a session from TUI.
     - `daemon-gateway-tui/D27`: Full transcript export (normal clipboard copy/paste stays in M4).
2. **P1 — External-Lead `D119` Approvals (`session_admission` + `session_full_access` / YOLO) SETTLED BY OWNER:**
   - Part 1 (Router + Switchboard Web UI, queued behind active M2/M2c lanes): Build BOTH `session_admission` and approval-gated YOLO (`session_full_access`) on `D119` `durable_action_approvals`, retiring unapproved `host.sock` auto-admit; gated on Mac owner ∩ active `D92` workspace member.
   - Part 2 (M4 `agentswitchboard-tui`): Render both `session_admission` and `session_full_access` approval cards in TUI (`daemon-gateway-tui/DEL-11`) alongside `D22` Person `CreateSession`.
