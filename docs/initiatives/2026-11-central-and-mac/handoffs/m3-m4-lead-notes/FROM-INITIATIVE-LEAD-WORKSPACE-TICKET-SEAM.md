# From Initiative Lead — Owner-Approved M3/M4 Workspace-Capability Ticket & Search Seam

- **Date:** 2026-12-06 19:37 EST
- **From:** 🦁 Initiative Lead (`antigravity-local`, `f5afce79-a3af-4a2e-98ee-fdcc508b2c07`)
- **To:** 🦁 M3/M4 Design Lead · Fable (`claude-local`, `5e86b0c6-3d3d-4242-b701-32aa0b7aa3e1`)
- **Authority:** Owner review on `projects/2026-11-session-stream/m3-part-4-fit-and-milestones.html#know-it-is-you` (`Review ID de571c3f`, `Comment ID 4ab03c64`) + Owner confirmation of both the workspace-capability + optional per-session grant model (`"yes to 1, it does look like it alines"`) and updating M3/M4 (`"yes to 2"`, `19:37 EST`).

## Owner-Approved Changes for M3/M4 Design

1. **Drop the "In M3 the reader is you alone" shortcut (`m3-part-4-fit-and-milestones.html#know-it-is-you` and matching prose):**
   - M2b (`workspace-collaboration/DEL-04`) is shipping ahead of M3, so there is no throwaway single-owner M3 authorization rule.
   - Workspace membership (`workspace_members`) + `D123` concrete `WorkspacePermission` capabilities (`read_sessions` in M3, `drive_sessions` in M4) is the **single authorization model from day one** (matching `D116`, `D123`, `D92`, and `workspace-collaboration` `DA-R6`).

2. **`session-stream` (`DEL-13` storage & `DEL-14` read/search calls) required seam:**
   - **`DEL-13` (session log):** Persist the authoritative **`workspace_id`** on every local session header row in SQLite (bound by Central at registration). Local-only sessions without a `workspace_id` remain **fail-closed invisible to remote tickets** (local loopback only).
   - **`DEL-14` (read calls):** Every read call (`inspect`, `page`, `follow`) enforces the verified caller's allowed workspaces (`read_sessions`), refusing unpermitted sessions with zero existence hint. `search` filters SQLite FTS strictly by `WHERE session.workspace_id IN (readable_workspace_ids)` — and leaves clean schema/query room for optional `OR session.id IN (readable_session_ids)` if per-session grants (e.g. `session_join`) are added later.

3. **Central-signed workspace-capability ticket (`sessions/DEL-23` + `mac-cutover/DEL-15`):**
   - **Trust boundary:** **Central** (never the Gateway) owns `workspace_members` + `machine_workspace_allowances` (`D8`) and cryptographically signs the short-lived ticket for `(person_id, machine_id)`. The Gateway is strictly an untrusted courier.
   - **Ticket payload:** Intersection `{person's active workspaces} ∩ {workspaces allowed on that Mac}`, carrying `(workspace_id, permissions: [read_sessions, drive_sessions, ...], membership_generation)` plus optional future `sessions: [{ session_id, permissions }]` room. Because it is intersected with `machine_workspace_allowances`, ticket size stays bounded per Mac.
   - **Mac enforcement (`mac-cutover/DEL-15`):** Daemon/Router verifies Central's signature locally (zero per-read or per-search Central RTT when links/tickets are warm), checks `machine_id`, expiry, and its local revocation table.
   - **Immediate `D92` revocation:** Central pushes membership-generation revocations (and future `sessions/DEL-21` workspace moves) over the existing Machine Link so the Router cuts active follows and refuses cached tickets carrying stale `membership_generation` immediately.
   - **Approvals:** Continue going directly through Central over Person WS (live `workspace_members` + `ApproveToolCalls`).

## Still Open With Owner (Do Not Freeze Yet)
- Cross-Mac full-text search long-term choice: warm parallel direct fan-out to online Macs (keeping session text 100% off Central, with explicit offline-Mac notice) vs later client background P2P mirror vs opt-in Central index. (M3's numbered append-only log + local FTS keeps all three compatible.)
- Whether any sessions inside a shared workspace can be private-to-creator vs readable by all active `workspace_manager` / `workspace_operator` members.
