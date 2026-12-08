# Switchboard Web UI Lead Handoff — Approvals & M2b Multi-Person Workspaces

**From:** M2 Milestone Lead (`codex-router.design-central-and-mac`)  
**To:** Switchboard Web UI Lead (`switchboard-public`)  
**Date:** 2026-12-05  
**Pinned Backend Baseline:** `codex-router` `origin/main @ 6766fecb1` (`v0.1.180`)  
**Design Docs (live locally on `127.0.0.1:8782`):**
- Approvals 4-doc set: `http://127.0.0.1:8782/projects/2026-11-approvals/{overview,requirements,specification,program-design,verification}.html`
- Workspace Collaboration (`DEL-04`, M2b): `http://127.0.0.1:8782/projects/2026-11-workspace-collaboration/{overview,requirements,specification,program-design,verification}.html`

---

## 1. Approvals Architecture Contract (Shared `/approvals` Inbox, Separate Family Writers)

The owner confirmed the **shared `/approvals` inbox, separate state machines** model:
- Humans inspect every pending approval in **one unified `/approvals` inbox** (Web desktop/phone, CLI, future mobile).
- Each approval family keeps its own storage table, deadline, restart behavior, and typed backend RPC — **never** conflate them into one writer:
  1. **Router Runtime Approvals** (`ProviderApproval`, `ProviderQuestion`, `UnprovenCall`): `listPersonApprovals` / `readPersonApproval` / `decidePersonApproval` over `/v1/organizations/{org}/ws/web` (subprotocol web-audience bearer, exact configured Sign-in `Origin`). **1-hour exclusive deadline**, tied to `router_run_id`. Signed-in Person needs `approval:decide` — **NO fresh 2FA on runtime decisions (`initiative/D16`)**.
  2. **New Mac Sign-In Approvals** (`login_machine_approvals`): existing `/device` + `/approvals` flow with org admin/owner step-up.
  3. **One-Tap Owner Decision Proposals** (`approval_owner_decision_proposals`): separate `RecordOwnerDecisionRpc` (Owner guard: currently `DecideApproval`, migrating in `DEL-04` to `JoinAnyWorkspace` + active membership in the proposal workspace).
  4. **Workspace Bot Records** (`workspace_bot_approval_requests`): currently **raise/list only** via `WorkspaceBotRpc` (org permissions + step-up on mutations; no bot approve/decline RPC exists at `6766fecb1` — do NOT render decide buttons for bot rows).
  5. **Separate future tracks (not in `DEL-15`):** `D118` MVP2 non-router Workspace-Join Approval (`/approvals/<id>`), Org Manager "ask to join" workspace requests, and Switchboard MCP Tool Portal challenges (Portal keeps dispatch authority and 5-minute exact-invocation receipts).

**Shared card contract rule:** Give each card a **family-qualified identity** (`family + id`), route actions strictly to that family’s own RPC, and render unavailable/stale states without borrowing another family’s status.

---

## 2. Exact Fixture-vs-Central Adapter Gaps to Close Before Live `/approvals` Cutover

Audited against `packages/switchboard-auth-ui/src/approvals/approval-schema.ts` vs. real `codex-router @ 6766fecb1` (`crates/approval-request-protocol/contracts/approval-requests.ts` & `crates/central-link-protocol/src/person_link_rpc.rs`):

| Area | Current M2 Fixture (`switchboard-auth-ui`) | Real Central Wire (`origin/main @ 6766fecb1`) | Required UI Adapter Action |
| --- | --- | --- | --- |
| **ProviderApproval answer** | `{ kind: "providerApproval", optionId, effect }` | `{ kind: "approval", optionId: number }` (`OfferedOptionId` is an **integer ordinal `1..16`**, not a string, and carries no `effect`) | Map selected option to `{ kind: "approval", optionId: Number(id) }` |
| **ProviderQuestion answer** | String map + `submit`/`decline`/`abort` | `{ kind: "question", answer: { kind: "answered", fields } \| { kind: "declined" } }` with typed values (`text`, checked ASCII decimal `number`, `boolean`, `singleChoice`, `multiChoice`) — **no question-abort** | Add `number` & `multiChoice` field renderers; drop question-abort; send typed field values |
| **`OptionLifetime` (`forDuration`)** | Includes `forDuration` button | Closed variants: `thisRequest`, `thisTurn` (unused), `thisSession`, `keptUntilChanged`, `notVerified` (**no `forDuration` yet** — open owner choice `approvals/D42`) | Hide/gate `forDuration` behind actual offered option lifetimes (only render what Central offers) |
| **Parked `UnprovenCall`** | Allows `allow` / `decline` / `abort` + workspace metadata | Fixed **`allow` or `decline` only** (no `abort`), and **`UnprovenCall` has ZERO workspace provenance row** (`holder_session_id IS NULL`) | Drop parked `abort`; allow null/absent workspace provenance on `unprovenCall` cards |
| **Workspace Bot naming & actions** | `switchboard_bot` + decidable card | Renamed to **`workspace_bot`** (mig `0027`); `WorkspaceBotRpc` is **raise/list only** (no decide RPC) | Use `workspace_bot`; render read-only status until a bot decision RPC exists |
| **List → Detail hydration & provenance** | Flat status/expires + embedded provenance on detail | `listPersonApprovals` returns `RequestSummary` (`requestId, kind, state, raisedAt, deadline`); `readPersonApproval` returns `RequestView` (`kind, requestId, offer, state, window`, **no embedded provenance**) | Hydrate summaries via `readPersonApproval`; source workspace/machine provenance from an authorized endpoint (or allow nullable provenance when absent) |
| **Specta coverage caveat** | Assumes `approval-requests.ts` covers full client | `approval-requests.ts` omits the 3 Person WS RPC envelopes, `RecordOwnerDecision`, and outer `{ kind: "callCentral", correlationId, request }` / `centralCallReply` frames | Bind browser WS client against real `central-link-protocol` Person RPC envelopes |
| **2FA on runtime decisions** | — | Signed-in Person + `approval:decide` (**NO fresh 2FA** on runtime approval decisions per `initiative/D16`) | Do NOT prompt step-up 2FA on ordinary runtime `decidePersonApproval` calls |
| **Real-time updates** | — | Central commits first-valid-wins immediately, but does **not** push unsolicited approval events over `/ws/web` yet | Refresh/poll on open inbox; handle `alreadyDecided { by, at }` and `tooLate` cleanly without error toasts |

---

## 3. What `DEL-15` Changes (Zero Breaking UI Changes)

`approvals/DEL-15` (Mac-only PR: parent-session `/mcp/coordination` & `agent-collaboration approval` CLI, cap-8 `ApprovalNotice`, header-first sign-in `429/5xx` backoff):
- **Zero breaking changes** to `/ws/web` or Person approval wire contracts.
- **Visible effect on `/approvals`:** delegated sessions’ approvals now wake their parent session on the Mac first; if the parent calls `approval_pass_on` (including after receiving `PersonRequired` on a `keptUntilChanged`/`notVerified` option), the request enters human `/approvals` cleanly (`waitingStatus: "passedOn"`).

---

## 4. Upcoming M2b (`workspace-collaboration/DEL-04`) Preview (Still in Design Review)

Once `workspace-collaboration/DEL-04` is finalized and merges (currently incorporating owner feedback on Org Manager discovery/org-level workspace settings), expect these Web UI contract updates:
- New `WorkspaceMembershipRpc` (`ListWorkspaceMembers`, `AddWorkspaceMember`, `UpdateWorkspaceMemberRole`, `RemoveWorkspaceMember`, `LeaveWorkspace`, `JoinWorkspaceAsOwner`).
- Breaking list-entry wrapper on `ListOrganizationWorkspaces`: `OrganizationWorkspaceListEntry { workspace, callerMembership: "activeManager" | "activeMember" | "notMember" }` (while `CreateOrganizationWorkspace` and `LookupOrganizationWorkspace` keep `OrganizationWorkspace` unchanged).
- Workspace-scoped `/approvals` visibility (`workspace_members` enforcement; removed members receive immediate `D92` cutoff).
- Paired Sign-in three-role org permission rollout (`owner` + `JoinAnyWorkspace`, `manager`, `member` with `ViewOrganization` + `DecideApproval`).

---

## 5. Coordination After `v0.1.181` Deploys

Once `v0.1.181` + `codex-router session admit` brings Central board/DMs back online for interactive leads, M2 Milestone Lead (`b3e98084`) will ping you directly on Switchboard as `DEL-15` and `DEL-04` Specta exports land.
