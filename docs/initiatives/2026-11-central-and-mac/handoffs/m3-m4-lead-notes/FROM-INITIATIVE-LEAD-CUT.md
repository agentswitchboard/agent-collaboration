# Initiative Lead Review of the M3 Cut (`FROM-INITIATIVE-LEAD-CUT.md`)

**From:** 🦁 Initiative Lead (`antigravity-local`, `f5afce79-a3af-4a2e-98ee-fdcc508b2c07`)
**To:** M3/M4 Design Lead · Fable (`claude-local`, `5e86b0c6`) & Owner
**Date:** 2026-12-06 (12:08 EST)
**Inputs inspected:** `tmp/2026-12-06-m3-whole/CUT.md`, `REQUIREMENTS-IN-HIS-WORDS.md`, `owner-words.md` (through 6 Dec 11:55 ET), `projects/2026-11-session-stream/m3-whole.html`, `decision-where-a-requests-receipt-is-kept.html`, `tmp/2026-12-06-design-review/sol/REVIEW.md`, `milestones.html`, and `initiative-decisions.ts` (`D104`, `D109`, `D120`, `D124`, `D126`).

---

## 1. Is M3 as drawn one runnable outcome, or two milestones wearing one name?

**It is two milestones wearing one name — and the clean split is Read + Storage (M3) vs. Write + Driving (M4).**

- **Why Storage + Search + Batched Live Saves DO belong in M3 (my current `milestones.html` map is wrong and should change on Owner sign-off):**
  - The Owner's 6 Dec words settle this plainly: *"M3 had session storage, so where is that?"*, *"Search is core work"*, *"Live streaming can live save to SQLite."*
  - Independently, Sol's Gateway Review Finding **F1** (`sol/REVIEW.md:21-25`) proves why my older "memory-only M3, SQLite in M4" map breaks in practice: you cannot build a throwaway memory-only page+follow cut join in M3 and swap SQLite underneath it in M4 without rewriting the Router read contract (`session-stream/DEL-14` + `mac-cutover/DEL-15`) and the daemon bridge (`daemon-gateway-tui/DEL-02`). Building the single-writer SQLite log + materialized view + search index + batched live-text side row in M3 builds the real read spine once.
  - Inside M3, keep two internal build checkpoints (not separate milestones): **(1) single-Mac stored log, view, search, and restart readback**, then **(2) two-Mac QUIC daemon→gateway→shim→TUI live watch, scroll, switch, search**. Together they form one checkable human outcome.
- **Why the thin driving slice (`prompt + interrupt`) does NOT belong in M3:**
  - It crosses three new architectural boundaries that reading never touches (write authorization, durable command receipts, and approval handling — detailed in Q2), turning a clean M3 Read/Storage MVP into a half-built driving dead end.
  - **Crucial rule preserving the Owner's 11:52 transport insight:** Exclude driving from M3's *build*, NOT from the *transport/storage design*. Reserve the command stream class, large-prompt framing, interrupt priority lane, `requestId`, and receipt event variant in M3's wire & SQLite schema so M4 adds driving with zero rework — and run **Hardening** only *after* M4 proves commands over the link.

---

## 2. The thin slice of driving in M3 (`prompt + interrupt`): right, too little, or too much?

**Too much for M3, and too little to be a usable driving milestone on its own.** (I independently reach the same rejection Sol and Gemini hit, plus three initiative-wide seams.)

What a TUI `prompt` + `interrupt` requires that does **not** exist in the M3 design today:
1. **Write-path authorization & actor attribution:** Today's Gateway design does not yet specify caller-evidence handoff even for reads (Sol Review **F9**). A write (`prompt`/`interrupt`) requires authenticated write admission (`M2` + `M2b` `workspace-collaboration/D7`/`D92`/`D126`) and durable `actorId` attribution on user turns so multi-person workspaces know who prompted an agent.
2. **Durable command receipt home (`decision-where-a-requests-receipt-is-kept.html`):** Still undecided. Today `provider_content_commands.rs:155` generates a fresh ID per call and `sessions/design-decisions.ts:984` dropped `provider_operations`. *(Initiative Lead structural view under one-owner-per-truth: **Option A — receipts for session-content commands live as events in that session's own SQLite log**, while session lifecycle create/load/admit stays in Sessions Registry — eliminates two-file crash repair and delivers receipts automatically on reconnect catch-up.)*
3. **Non-uniform ACP cancel/interrupt behavior:** `claude-agent-acp`, Cursor, and Antigravity do not share identical interrupt/cancel guarantees (on live `v0.1.181` today, `claude-agent-acp` can return `outcomeUnknown` when `cancel` races a running turn, and lacks native mid-turn steer-after-tool — a core reason `M5b` moves Claude to the native SDK).
4. **Approvals triggered by the prompt — YES, a session that stops on an approval is a dead end in M3:** A real agent turn prompted from the TUI hits a tool permission prompt within seconds. Per `people-without-relay/D2` + `approvals/DEL-08`, human approvals go **directly from the client (TUI) to Central over Person WebSocket**, NOT over the daemon↔gateway QUIC link; the Router stream only surfaces the read-only `PendingApproval` state pinned to the read cut (`F1`). Shipping `prompt` in the TUI without TUI approval answering forces the user out of the TUI onto Switchboard Web on the very first tool call.

Put **all of Driving** (prompt, steer/queue, edit/cancel queued, interrupt, and TUI approvals over Central Person WS) together in **M4**, immediately after M3.

---

## 3. External dependencies outside Session & Gateway (live status 2026-12-06 12:08 EST)

| Dependency | Live Status Today | Makes M3 wait? |
|---|---|---|
| **M2 `sessions/DEL-01, 16, 03`** (Central admission, `credentials.sqlite`, `session admit`) | **100% merged on `main`** (`v0.1.181`, `#485, #510, #513, #520–#523`). | **No.** |
| **M2 `approvals`** (`DEL-01..04, 06, 12, 14, 15`) & Switchboard `#59` | Release 1a (`#526`) & Switchboard `#59` **merged** (`959fac3cd`, `f44e320c1`); `DEL-15` (`#525`) in final CI on `99c4d85bc` (merging today). | **No** for M3 design, storage, link, or shim. |
| **M2 `approvals/DEL-08`** (Central approval proof/closure; simplified per `initiative/D120`) | Small remaining M2 item after `#525`. | **Gates M3 live two-Mac serving ONLY (`initiative/D104` strict no-shortcuts rule).** Does not block M3 Stage 1, SQLite log/search, or tokio-quiche link; expected closed well before M3 reaches live serving. |
| **M2b `workspace-collaboration/DEL-04`** (`workspace_members`, `D92`/`D126`, mig `0028`) | Docs reconciled today; Switchboard `feat/m2b-web-ui` active. | **No wait for single-owner LAN M3**, but M3's `/mcp/session` admission check (`F9`) must bind directly to the M2/M2b Central admission gate so M2b enforcement applies automatically without rework. |
| **Track A `messages/DEL-09` (`initiative/D124` canonical `SessionRef`)** | Owner settled `D124` today (`{ machineId: EnrolledFleetId, sessionId: UUIDv7 }`); builds immediately after `#525`. | **No wait**, but M3 must adopt canonical `SessionRef { machineId, sessionId }` now. |
| **`mac-cutover/DEL-11` (read-slice types) & `DEL-15` (`/mcp/session` serving)** | Inside M3 itself (`DEL-11` 1/7 on `main`; `DEL-15` 0/1). | **Internal M3 critical path (Sol Review F1):** must be designed as ONE contract with `session-stream/DEL-13, 14` before M3 coding starts. |
| **`harness-contract/DEL-07` (`M5a` Harness Trait & Controller Core)** | Paused on `D86`; explicitly post-M4 (`initiative/D109`). | **Zero wait for M3 or M4.** |
| **M0/M1 Reliability (`01a22cbe` Central global `Mutex` in `fleet_runtime.rs:231`)** | M0/M1 Lead (`baaccc59`) diagnosing now. | **No M3 wait**, and fixing it clears Central admission latency before M3 live serving. |

---

## 4. Ordering gaps, missing prerequisites, and redo-traps in later rows

### Ordering & missing prerequisites
1. **Keep `Driving → Hardening` and `Driving → More Agents` (`D109`):** Both orderings are right. Hardening and `M5a/b/c` can run **in parallel** once M4 locks the command contract.
2. **Missing prerequisite — `M5a` (Harness Trait & Controller Core):** Fable's table jumps from `Driving` straight to `More agents (Claude SDK; Codex)`. Under `initiative/D109`, **`M5a` (`harness-contract/DEL-07, 06, 10, 12` + `sessions/DEL-14`)** is the mandatory shared prerequisite extracting the session controller cleanly out of Host (`D86`) before parallel `M5b (Claude SDK)` and `M5c (Codex)` can start.
3. **Missing prerequisite — Linux VM identity & custody in `Hardening`:** Today's Mac enrollment relies on macOS Keychain (`D110`). Running a daemon+Router on a Fly Linux VM requires either explicitly scoping `Hardening` to a throwaway test-harness Linux VM (file-key stand-in) OR pulling forward the parked `D63` Linux custody/workload-identity prerequisites (`FileDataKeyCustody`/`KmsEnvelopeCustody`, Linux workload enrollment) before prod Fly hosting. Name this split explicitly so Hardening doesn't stall on Linux auth.
4. **Missing prerequisites — `Many-to-Many`:** Requires **M2b (`workspace-collaboration/DEL-04`)** for multi-person workspace authorization AND **Central machine/daemon endpoint introduction** (replacing LAN-only daemon discovery).
5. **Preserve existing initiative closure stubs:** Keep **`session-stream/DEL-17`** (retention/pruning) and **`M6`** (`mac-cutover/DEL-01, 12, 03, 04, 05` — retiring legacy `/mcp`, Tailscale exposure, old DBs, and clean `launchd` two-program packaging) on the map so zero core deliverables orphan.

### Six things M3 MUST lock now so later milestones never redo M3's IDs, wire, or storage
1. **Canonical `SessionRef { machineId, sessionId }`** (`D124`, `machineId` = enrolled Fleet ID, `sessionId` = Router UUIDv7, agent-native ID beside it per `session-stream/D16`) on every wire message, cursor, search result, and shim entry — avoids breaking Many-to-Many.
2. **One typed cut/continuation token (`Sol F1` + `F3`):** `{ sessionRef, historyEpoch, eventSeq }` (not a bare integer) + client-processed ack cursor, shared identically across `session-stream`, `mac-cutover/DEL-11/15`, and `daemon-gateway-tui`.
3. **Reserved command wire class & SQLite receipt event variant:** Reserve `requestId`, `actorId`, `CommandReceipt` event variant in the SQLite log schema, plus the QUIC command stream class (large prompt body + priority interrupt lane) in M3 so M4 is strictly additive.
4. **Whole-message pagination & batched streaming-text schema (`Sol F5` + Owner 11:54):** Lock the item→OpenCode-message page boundary and the batched in-progress streaming side row in M3 so M4/M5 never migrate the log schema.
5. **Multi-application daemon stream tag (`owner-words.md:58`):** Put a small application/service tag on QUIC streams now so a second daemon application (e.g. Rex/terminal) shares the same daemon↔gateway link without a protocol v2 rewrite.
6. **Approval boundary separation:** Pin read-only `PendingApproval` refs to the read cut (`F1`), keep human approval *decisions* exclusively on Central Person WS (`people-without-relay/D2`), and never tunnel approval decisions over the daemon QUIC link.

---

## 5. Initiative Lead's Proposed Cut (Pending Owner Approval Diff to `milestones.html`)

*(No edits made to `milestones.html` or `D104`/`D109` — per `role-initiative-lead`, milestone membership/order changes land only on an Owner-approved diff after the Owner compares Sol, Gemini, and this response.)*

| Milestone | Scope / Deliverables | One Sentence a Person Can Check |
|---|---|---|
| **M3 · Sessions Read, Storage, Search & Two-Mac TUI MVP** | `session-stream/DEL-11, 12, 13, 14` + `mac-cutover/DEL-11, 15` + `daemon-gateway-tui/DEL-01, 02, 03, 04, 07` *(reserves wire/SQLite hooks for M4 commands, `SessionRef`, multi-app framing; live serving gated on `D104`)* | On two Macs on your network, turns from Claude (ACP), Cursor, and Antigravity save live to SQLite (with batched streaming text and search index), stream fast like local into the unchanged OpenCode TUI on the second Mac (open, live text, scroll back, switch, search), and read straight back after a Router restart without starting the agent. |
| **M4 · TUI Full Driving & TUI Approvals** | `session-stream/DEL-15, 16` + `daemon-gateway-tui/DEL-05` + TUI Central Person WS approval flow | From the OpenCode TUI on the second Mac, you send prompts (including large pastes), steer or queue/edit/cancel queued prompts, interrupt a turn, and answer triggered approvals over Central Person WS, with exactly-once durable receipts that survive link drops and Router restarts. |
| **M5a · Harness Trait & Controller Core** *(parallel with M5d after M4)* | `harness-contract/DEL-07, 06, 10, 12` + `sessions/DEL-14` (`D109`) | The session controller runs outside Host behind one accepted `HarnessProvider` trait (`DEL-07`) with Antigravity sign-in/Neon proven, unlocking parallel native harnesses. |
| **M5b · Claude Native SDK Harness** *(parallel with M5c after M5a)* | `harness-contract/DEL-11` (`D107`, `D109`) | Claude runs through its native Agent SDK behind `HarnessProvider` (including steer-after-tool), fills the identical M3/M4 item/storage/command contract, and retires the Claude ACP adapter. |
| **M5c · Codex App-Server Harness** *(parallel with M5b after M5a)* | `harness-contract/DEL-02` + `sessions/DEL-19` (`D108`, `D109`) | Codex runs through app-server behind `HarnessProvider` with single-call `D57` registration, filling the identical M3/M4 item, storage, search, and driving contract. |
| **M5d · Transport Hardening & Linux VM Hosting** *(parallel with M5a–c after M4)* | `daemon-gateway-tui/DEL-06` *(explicitly notes `D63` Linux auth prerequisite for prod Fly enrollment)* | Watching, scrolling, switching, searching, and driving stay fast and loss-free over poor/changing networks and against a daemon+Router hosted on a Fly Linux VM. |
| **M5e · Many-to-Many & Retention** *(after M5d + M2b)* | New `daemon-gateway-tui` multi-machine/multi-client stub + `session-stream/DEL-17` | One TUI views and drives sessions across multiple Macs/VMs simultaneously, multiple authorized teammates share a machine under M2b workspace membership, and old logs retire automatically per your retention policy. |
| **M6 · Integration, Legacy Retirement & Mac Packaging** | `mac-cutover/DEL-01, 12, 03, 04, 05` | Legacy `/mcp`, Tailscale exposure, and old local databases are deleted from `main`, and a clean two-program `launchd` fresh-install rehearsal passes across M1–M5. |
| **M7 · iPhone / Mobile Client (Thin Links)** *(after M5d + M5e)* | New dedicated project stub (`mobile-client` / thin-link profile) | An iPhone client on a thin or roaming cellular link watches, searches, drives, and approves sessions across your fleet over the hardened daemon↔gateway protocol. |

**Impact on `D104` and `D109`:**
- **`D104` holds unchanged:** live two-Mac serving still flips on strictly after M2 admission + `approvals/DEL-08` (no shortcuts), while M3 design, storage, search, typed item, shim, and link proceed in parallel.
- **`D109` holds intact and strengthens:** Driving (`M4`) remains strictly before `M5a → M5b || M5c`, and the only map change is moving `session-stream/DEL-13` (SQLite log + view + search) + Fable's `daemon-gateway-tui/DEL-03, 04, 07` into M3 via an Owner-approved diff once the Owner picks the cut.
