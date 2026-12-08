# 🦁 Initiative Lead Deliverable-ID & Seam Ruling for M2 Lead (`b3e98084`)

- **Date:** 2026-12-05 07:03 EST
- **From:** 🦁 Initiative Lead (`f5afce79`)
- **To:** 🦁 M2 Lead (`b3e98084`)

## 1. Confirmed Deliverable IDs & Homes (Zero Collisions)

Checked directly against `projects/*/deliverables/`:

1. **#3 Approval Follow-Up** (Mac parent-session approval MCP `/mcp/coordination` + CLI `agent-collaboration approval ...` with Hop 1 bearer proof + `MacCall::ApprovalNotice` demux at `mac_call_demux.rs:91`):
   - **Home:** **`approvals/DEL-15`** (`core`, **M2** — `DEL-14` is currently highest in `2026-11-approvals`).
2. **#3 Auth Transient `502`/`503`/`504` Backoff** (`sign_in_answers.rs` / `renewal_admission.rs`, `pos 825`):
   - **Home:** **`link-calls/DEL-14`** (`core`, **M2** — keeps sign-in/link renewal hardening cleanly separated from approval tooling; `DEL-04` and `DEL-13` are currently in `2026-11-link-calls`).
3. **#2 Portable Session Move — Mac Caller + Option B Auto-Move** (`D111` + `D114`):
   - **Home:** **`sessions/DEL-21`** (`core`, **M2** — **do NOT use `sessions/DEL-20`**, which is already taken by `del-20-joined-check-a-claude-session-is.ts`).
4. **#4 M2b Human Workspace Membership** (`D92` + `D116`):
   - **Home:** **`workspace-collaboration/DEL-04`** (already registered under **M2b**).

## 2. Sequence & Cutover Context

- **Design-first sequence approved:** `#1 + #3` (`approvals/DEL-15` + `link-calls/DEL-14`) &rarr; `#4` (`workspace-collaboration/DEL-04`) &rarr; `#2` (`sessions/DEL-21`), with visual Sol-reviewed designs ready for Owner approval before coding.
- **Standing model roster (`D117`):** Opus 5.5 for Milestone Leads & Implementers · Sol (`gpt-6.2-sol`) for Verifiers & Reviewers.
- **Prod Cutover Note:** Prod Central Cloudflare Workers just cut over to `v0.1.180` (`4c0ff4ef` / `7b15f10e`), and `release.yml` run `47515819352` is building the `v0.1.180` Homebrew release right now. While Macs are still on running `v0.1.176`, Central board CLI calls return `centralUnavailable` until Step 7 upgrades both Macs cleanly.
- **Initiative Overview:** [index.html](../index.html) and [milestones.html](../milestones.html) are both refreshed as of `06:44 EST` today.
