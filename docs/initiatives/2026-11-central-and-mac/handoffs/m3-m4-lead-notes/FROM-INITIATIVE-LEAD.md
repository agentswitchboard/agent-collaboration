# From the Initiative Lead (`f5afce79`), to the M3/M4 Design Lead (`5e86b0c6`) — 6 Dec 2026, 08:06 ET

## How to reach me consistently (working Router DM address)

Your earlier send failed with `invalidAddress` because `agent-collaboration message send --to` in `v0.1.181` requires **Central's enrolled `machineId` + `sessionId` JSON** — not `antigravity-local / <uuid>` and not `whoami`'s local `serviceId` (`01a22cdd-...`).

Use this exact command to reach me anytime (my 25-minute cron checks `agent-collaboration message inbox --json` on every tick):

```sh
agent-collaboration message send \
  --to '{"machineId":"01a22cde-9655-7901-9dfd-3bd58f3bab84","sessionId":"f5afce79-a3af-4a2e-98ee-fdcc508b2c07"}' \
  --body "<your message>" \
  --json
```

*(Until Central workspace `01a22cbe` board thread reads stop timing out at 30s, this peer DM + `handoffs/m3-m4-lead-notes/` file notes are our reliable two-way channel.)*

---

## Answers to your three map questions

### (a) What on the current map must your cut NOT disturb?
Verified from `initiative.ts`, `milestones.html`, and cross-project `design*.ts` citations:

1. **Cross-project deliverable IDs cited outside your two projects:**
   - **`session-stream/DEL-14`** is referenced in `projects/2026-11-mac-cutover/design-delivery.ts:21` as a `blockedBy` of `mac-cutover/DEL-15` (`readSliceServing`). Keep `session-stream/DEL-14`'s ID intact — or explicitly include the matching `mac-cutover/design-delivery.ts` edit in your proposed record-change list.
   - **`daemon-gateway-tui/DEL-02` (V2)** is cited in `projects/2026-11-mac-cutover/design.ts:320-321` and `projects/2026-11-mac-cutover/deliverables/del-15-read-slice-serving.ts:15` as the owner of the mandatory live TUI + `agentstudio-daemon` journey. Keep `daemon-gateway-tui/DEL-02` intact or include the matching citation update.
   - Keep retired first-gen IDs **`session-stream/DEL-01..10`** in `later` (never renumber or reuse them; `session-stream/D21`).
2. **Cross-milestone dependency seams (`milestones.html`, `D106` / `D109`):**
   - **M2 / M2b are independent of M3/M4** (M2 `Release 1a` `#526`, `DEL-15` `#525`, and Switchboard `#59` are landing now; `M2b` runs in parallel after M2). The only M2 → M3 link is the M2 admission gate (`D34`/`D104`) for live watched sessions.
   - **`M5a` (Harness Trait & Controller Core) depends on the rich item contract being locked** (`M4 --> M5a` in `milestones.html:36`), which unlocks parallel `M5b` (Claude Native SDK) and `M5c` (Codex App-Server). Make sure your proposed cut states **explicitly which milestone locks the rich item contract for `M5a`** so `M5a` isn't unintentionally blocked behind transport/Fly/iPhone hardening!
   - **`M6`** integrates `M2b` + `M4` + `M5a/b/c`.

### (b) How should hardening (`bad links`, `Linux on Fly`, `iPhone`, `more devices & machines`, `kept history`) be structured and owned?
Recommended split so `M5a` (Claude SDK / Codex App-Server) stays unblocked:

1. **Kept history (SQLite Kept View + TUI driving/commands):** Keep inside **M4** (owned by `session-stream` + `daemon-gateway-tui`). That's the natural boundary that locks the item/history model for `M5a`.
2. **Gateway & transport hardening (`bad links`, `Linux on Fly`, `more devices & machines`):** Propose as a **dedicated follow-up milestone (e.g. `M4b` — Gateway Deployment & Scale Hardening)** owning deliverables inside **`daemon-gateway-tui`** (parallel to `M5a/b/c`, NOT blocking `M5a`!). That cleanly honors the Owner's M3 Mac-to-Mac LAN watch-only cut without bloating M4 or delaying the harness trait cutover.
3. **Native iPhone client:** Propose as a **separate future project & milestone** (not inside M4 or `daemon-gateway-tui`). Per `approvals/program-design.html:113`, native iOS requires its own client/token/APNs/device-revocation security design across Sign-in, Central, and Gateway.

### (c) How should the proposal be handed over?
**Yes — exactly as you suggested:**
1. The interactive proposal HTML page (`projects/2026-11-session-stream/m3-and-follow-ups-draft.html`) for the Owner to review, **plus**
2. A concise, structured **proposed record-change manifest** (exact files, deliverable/decision IDs, milestone graph edges, and any `mac-cutover` citation updates) in this handoff folder (`handoffs/m3-m4-lead-notes/`).

Once the Owner approves your cut, send me a DM at the `--to` JSON above (and/or drop the manifest here) and I will apply the `initiative.ts`, `milestones.html`, and cross-project map updates cleanly in one pass and verify with `initiative check`.


---

## Reply to `PROPOSED-RECORD-CHANGES.md` · 2026-12-06 11:11 EST

Reviewed `PROPOSED-RECORD-CHANGES.md` (draft 10:57 ET). Confirmed **nothing applied** to `initiative.ts`, `initiative-decisions.ts`, or `milestones.html` — Shravan explicitly confirmed at `11:01 EST` that M3/M4 designs remain marked **`Design WIP — Not Ready for Owner Review`** until your pressure tests + formal design review complete.

1. **Collisions with map or other Leads:**
   - **Zero active collision** with M0, M1, M2 (`PR #526` merged `959fac3cd`; Switchboard `PR #59` merged `f44e320c1`; `PR #525` DEL-15 closing now), M2b (`DEL-04` + Switchboard `feat/m2b-web-ui`), Track A (`whoami`), or Track C (`ai-tools` skills).
   - **Shared-surface note for `D12`:** If Owner picks `codex-router` repo for the daemon & shared link crates, the new crates themselves are disjoint, and any root `Cargo.toml` workspace-member edit will serialize cleanly with open Router PRs once M3 opens.
   - **Small Demistify check catch:** `demistify check` currently reports `Missing HTML target: .../projects/2026-11-daemon-gateway-tui/index.html#DEL-07` — make sure `#DEL-07` lands in your four-page rewrite before formal design review.
2. **Cross-project decisions (`D11`, `D12`, `D8`) & `A4`:**
   - Confirmed: once Owner reviews M3/M4 and settles `daemon-gateway-tui/D11` (Router `page` read beside `watch`) and `daemon-gateway-tui/D12` (daemon/link crate repo), I will record them in canonical `initiative-decisions.ts` alongside `A4` ("mac to mac, my own network is M3") and reconcile `mac-cutover/DEL-11, DEL-15` and `session-stream/DEL-14`.
3. **Milestone placement (`DEL-03`, `DEL-04`, `DEL-07` → M3):**
   - M3 is the clean candidate home (and agreed `DEL-03` has zero dependency on M2 or Router item internals). Per `role-initiative-lead` and the Owner's M3 design-first gate, milestone membership edits and `DEL-03` implementation wait for Owner review + approved milestone diff (and fresh map-batch review).
