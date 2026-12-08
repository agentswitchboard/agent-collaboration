# Proposed record changes from the M3/M4 Lead to the Initiative Lead

Draft of 6 December 2026, 10:57 ET. **Nothing here is applied to `initiative.ts`, `initiative-decisions.ts`, the milestone map or another project's records.** It is for you to apply after the owner has reviewed the design. Items marked OWNER need his decision first.

## What exists now (typed, in `projects/2026-11-daemon-gateway-tui/`, written by me today)

Needs N3 to N6; rules R2 (reworded) and R7 to R19; realizations M2 (reworded) and M4 to M11; planned checks V2 (rewritten) and V5 to V9; decisions D2 to D17; assumptions A2 to A11; deliverables DEL-02 (id kept, scope changed), DEL-03, DEL-04, DEL-07 (core), DEL-05, DEL-06 (later). Assumption A12 added after the pressure tests. The four design pages are being rewritten from these.

## 1. Owner decisions to record as initiative decisions (his exact words are in the project's `design-decisions.ts` and in the session transcript)

| His words (6 Dec) | Where it is recorded today | Proposed |
|---|---|---|
| "Yes, mac to mac, my own network is M3" | only as my open assumption `daemon-gateway-tui/A4` | an initiative decision; then A4 is settled by a link to it |
| tokio-quiche settled (`daemon-gateway-tui/D2`); no credits (`D4`); a mix (`D5`); state machines testable with Hegel (`D6`); scrolled-to history wanted (`D7`) | project-local, owner-words | stay project-local unless you want them shared; no other project relies on them yet |

## 2. Open owner decisions that cross projects (OWNER)

- **`daemon-gateway-tui/D11`, where a page of history comes from.** Recommended: the Router answers pages (a bounded read beside watch; not `load`). Crosses to `mac-cutover/DEL-11` (its open issue already names "page reads"), `mac-cutover/DEL-15` (serving), `session-stream/DEL-14` (watch then starts at a cut with no view before it) and `session-stream/R38`. Both advisers chose it (Sol round 54; Gemini `SEAM-1.md`). If he chooses it, it is a shared decision and belongs in `initiative-decisions.ts`.
- **`daemon-gateway-tui/D12`, where the daemon and the shared link crates live.** Recommended: the Router's repository. Touches the Mac Lead's crate map.
- **`daemon-gateway-tui/D8`, the bar for the first link.** Project-local.

## 3. Milestone map

- New `core` deliverables need a milestone (zero orphans): `daemon-gateway-tui/DEL-03` (the link itself), `daemon-gateway-tui/DEL-07` (the shim asks the gateway for each page the screen asks for) and `daemon-gateway-tui/DEL-04` (switching). Proposed: all three in **M3**. DEL-03 depends on nothing in the Router or M2 (the wire carries items as unopened bytes) and can start now; DEL-07 is blocked only by DEL-01; DEL-02 (unchanged id) is blocked by DEL-01, DEL-03, DEL-07 and the M2 work.
- `later`: `daemon-gateway-tui/DEL-05` (driving a session over the link; M4 with `session-stream/DEL-15` and `DEL-16`), `daemon-gateway-tui/DEL-06` (hardening: your "M4b", parallel to M5a/b/c).
- Unchanged from your reply of 6 December: `session-stream/DEL-14` and `daemon-gateway-tui/DEL-02` keep their ids; the native iPhone client is a separate project; kept history is M4.
- The rich item contract that M5a needs locked: unchanged by this design (the link carries items whole, `R5`).

## 4. `initiative.ts` lines for this project (yours to edit)

- `achieves`, proposed: "A person watches a live session on another Mac in the TUI: its newest page, live text as it is written and older history on scrolling up, over one tokio-quiche connection between the TUI's gateway and a daemon on the session's Mac, with recorded turns first (Stage 1)."
- `acceptance`, proposed (awaiting owner sign-off): "Open the TUI and see real recorded Claude, Cursor and Antigravity turns with full tool rows through the local gateway (Stage 1); then, on two Macs on your own network, watch a live admitted turn on the other Mac: the newest page, live text, older history when you scroll up, and a pulled cable shown as lost and resumed with nothing repeated."

## 5. Statements on other pages that the new records contradict

From Gemini's conflict list (`tmp/2026-12-06-gemini-verify/PRESSURE-1.md`, item 5; its anchors, not all opened by me) and my own reading:
- `mac-cutover` R43, DEL-11 and DEL-15, and `session-stream/m3-stage-1-design.html`: the read slice is inspect, load (start a saved session) and watch (kept history, end-of-history marker, live). Under D11 option A a fourth read, `page`, is added and watch starts at a cut with no history before it. `load` is not reused. (`mac-cutover/R43`'s words "Watching never creates or loads a session; load is a separate admitted request" opened by me.)
- `session-stream/session-design-proposal.html` leaves whole text against additions as an open owner choice while `session-stream/D29` (agent-decided) and R37 say additions; the link is neutral to it (items and live pieces are bytes it never opens), so no change is needed here, but the two session-stream statements should agree.
- `daemon-gateway-tui/DEL-01`'s third issue no longer extends the quinn proof peer; its QUIC cases moved to DEL-03 (V6, V8).
- `session-stream/transport.html#watch-stream` sends the whole view before the cut on the watch stream; under D11 option A the watch starts at the cut and the view comes as pages.
- `daemon-gateway-tui` pages `gateway-design-proposal.html`, `link-on-tokio-quiche-draft.html` and `session-stream/m3-and-follow-ups-draft.html` describe a credit ledger; they are superseded by the typed design and will carry a callout saying so.
