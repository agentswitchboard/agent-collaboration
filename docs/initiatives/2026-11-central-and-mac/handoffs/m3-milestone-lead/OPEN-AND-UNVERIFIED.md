# Open and unverified

Sources: the typed records of both projects, the read-only check run at about 20:11 ET on 6 Dec, the reviewer's [round 5](../../../../../tmp/2026-12-06-design-review/sol/round5/REVIEW.md) and [round 6](../../../../../tmp/2026-12-06-design-review/sol/round6/REVIEW.md), the Initiative Lead's notes in [m3-m4-lead-notes](../m3-m4-lead-notes/), and [owner-words.md](../m3-m4-lead-notes/owner-words.md). ss = session-stream, gw = daemon-gateway-tui, mc = mac-cutover.

## 1. Open with the owner, touching M3

| Item | What is open | What waits on it | Source |
| --- | --- | --- | --- |
| gw D12 (**DECIDED by the owner, 6 Dec 20:44: the TUI's repository**; updated 20:53; see CHANGES-AFTER-HANDOVER.md) | Where the daemon and the shared link code live: decided, the TUI's repository, beside the gateway. Still to be designed: release and install on the session's Mac, the signing rule's home, bringing the Turmoil network into that repository | Design-blocks gw DEL-03 and DEL-02 in the check; crate and release placement | gw design-decisions.ts D12 (`owner-open`); check "Waiting on owner" |
| Five proposed homes | His yes on approvals DEL-16 (M3), gw DEL-12, ss DEL-18, gw DEL-13 (later stubs), mc DEL-16 (M4) | approvals DEL-16 is an M3 member and holds gw DEL-02's waiting-approval line (A26) | [m3-m4-deliverables.html#yours-homes](../../projects/2026-11-session-stream/m3-m4-deliverables.html#yours-homes); [FROM-INITIATIVE-LEAD-M4-ADDITIONS.md](../m3-m4-lead-notes/FROM-INITIATIVE-LEAD-M4-ADDITIONS.md) |
| Cross-Mac search, long term | Fan out to online Macs, a client mirror later, or an opt-in Central index; M3's local log and search keep all three possible | Nothing in M3 if the local-search design holds | [FROM-INITIATIVE-LEAD-WORKSPACE-TICKET-SEAM.md](../m3-m4-lead-notes/FROM-INITIATIVE-LEAD-WORKSPACE-TICKET-SEAM.md), "Still open" |
| Private sessions | Whether sessions in a shared workspace can be private to their creator | The read and search filter (ss D43) leaves room for per-session grants | Same file, "Still open" |
| gw D19 values | The placeholder p90/p99 numbers stand until the first measured two-Mac run; then he sets them | Final acceptance of gw DEL-02 and DEL-04 | gw D19 |
| ss D40 | Accepted with "Sounds good. Pros and cons?"; the record says he may revisit | ss DEL-13 force policy | ss D40 |
| Plugins in M3 | At 20:03 he wrote "we can build plugins later but it has nothing to do with send"; the Lead told him which M3 parts rest on our plugin (confirming what the screen holds, search, the approvals line) for him to object; no reply recorded | gw DEL-01, DEL-07 | owner-words.md, 20:03 |
| gw A2, A3 | The Lead's readings of "a mix" (D5) and of which history is wanted (D7), settled only when he confirms them | gw DEL-02, 03, 04, 07 | gw design-assumptions.ts |

Also owner-open, M4 only, added to the gateway records while this was drafted (20:13): gw D22 to D28 (new session from the TUI, pickers, skills and slash commands, attachments and @-files, compact, export, rewind). gw D18's total size limit is not chosen.

## 2. Open assumptions on M3 deliverables

Mapping of assumption to deliverable is the check's. All are `open`.

Session stream ([design-assumptions.ts](../../projects/2026-11-session-stream/design-assumptions.ts)):

| Id | On | One line | What closes it |
| --- | --- | --- | --- |
| A5 | DEL-13 | A newer Router reads logs an older one wrote | One recorded log per released Router version kept in tests, read by each new version |
| A12 | DEL-13 | Saving an event with its view and search entry is quick enough to come first | Measured on the real database with real items from every agent (26 Nov numbers used made-up text) |
| A13 | DEL-13 | An agent's replay can be matched to saved items turn by turn | Replay a known history through each harness and compare ids |
| A14 | DEL-13 | The draft tick targets 100 ms; not an upper bound; the recording-behind gate applies | Real Router: drafts 100 ms apart, overwrite vs append, several turns, a large tool, kills; set a budget from it |
| A19 | DEL-13 | A busy store is retried for about 250 ms | Nearest: the writer-queue measurement under load and kills |
| A15 | DEL-14 | A page holds at most 64 items and 512 KiB | Pinned-page measurement on long mixed sessions on the real Router |
| A16 | DEL-14 | A pin lasts 5 minutes | Same measurement |
| A17 | DEL-14 | One connection holds at most 8 pins | Same measurement |
| A23 | DEL-14 | All connections hold at most 64 pins | Same measurement |
| A18 | DEL-14 | A search gives at most 2,000 hits, 50 a page, kept 30 s | Search on the real Router while it writes |

Gateway ([design-assumptions.ts](../../projects/2026-11-daemon-gateway-tui/design-assumptions.ts)):

| Id | On | One line | What closes it |
| --- | --- | --- | --- |
| A1 | DEL-01 | OpenCode stays pinned at 521ceac until re-pinned | The TUI repo pins it and the mapping tests run against it |
| A2 | 02, 03, 04, 07 | "A mix" = live pushed, history pulled per page, quiche does the limiting | Owner confirms the reading |
| A3 | 01, 02, 03, 04, 07 | Scrolled-to and just-opened history is wanted as promptly as live text | Owner confirms the reading of D7 |
| A4 | 02, 03, 04 | The first link is two Macs on his own network, watch only | Initiative decision recording "Mac to Mac, my own network is M3" |
| A5 | 03 | Stock BBR v2 does not stall on a home network | First live journey (V2) |
| A6 | 02, 03, 04, 07 | Window, stream and memory limits (64 KiB/stream, 1 MiB/connection, 3 MiB gateway, 4.5 MiB daemon) | Stock-socket tests (V8) with peak memory inside the limit |
| A7 | 02, 03 | A page as of event N and a follow from N join with no gap | The Router's page call (ss R52) shown joining a follow |
| A8 | 02, 03, 04, 07 | The pinned screen asks 20 messages a page and accepts a short page with a cursor | A shim test |
| A9 | 02, 03 | Abandoned request releases within 2 s; a page fails after 30 s | V8 and V2 |
| A10 | 02, 03, 08 | The Central-signed workspace ticket is Sessions' design (DEL-23); stand-in until then | Sessions DEL-23 and mc DEL-15 designs |
| A11 | 03 | The app can wake its connection without a packet | V8 case freeing room while the peer is silent |
| A12 | 03 | Live text and the on-screen page can share one rank | Slowed-path cases of V8 |
| A13 | 02, 03, 04, 07 | Page 64 items / 512 KiB; assembly 4 MiB | V7, V10, real agents' groups |
| A14 | 01, 02, 03, 04, 07 | Shim waits 600 ms for our plugin's confirmation | Marker check (V12) in the compiled app |
| A15 | 01 | Shim pauses a session's events 30 ms before building a page | Second Mac under load and compiled app (V10) |
| A16 | 01, 04, 07 | "Open in the transcript" only within 600 messages | Search check (V14) |
| A20 | 02, 03 | Follow's first frame fails after 5 s; opening after 30 s | V8 and V2 |
| A21 | 03 | The room left for control and live text (W/2 - P) | Real sockets between two Macs (V8, V13): time bound, native memory, repeated cycles |
| A22 | 07 | The gateway copy's size per session: not chosen | Measure real sessions |
| A23 | 07 | How many changes to unloaded items are kept: not chosen | A number chosen and V7 |
| A24 | 02, 08 | Sessions DEL-22 exists | The record exists; then named in `blockedBy` |
| A25 | 02, 08 | Sessions DEL-23 exists | The record exists; then named in `blockedBy` |
| A26 | 02 | Approvals DEL-16 exists | Owner's yes and the record |
| A29 | 03 | A ready page gets a turn after at most 4 live offers | Hegel test (V5) and V8 |
| A30 | 01, 04, 07 | Four TUI behaviours our plugin relies on but the TUI does not promise, each pinned and failing closed | Compiled app |
| A32 | 01, 02, 03, 04, 07 | A history load racing a refresh is handled exactly | Compiled app |

## 3. Shown only in script runs, a model, or counts on a loaded Mac

| What | What was shown, and where | What would prove it on the product |
| --- | --- | --- |
| The page-landing handshake (gw A30, A32; R22, R52, R53) | Probe round 9, script runs of the unchanged TUI at store level: load racing refresh 30/30, wrong designs 0/20 each, aborted load 30/30, reconnect 20/20 ([p27-29.out](/Users/shravansunder/code/projects/agentswitchboard-tui/tmp/2026-12-06-probes/p27-29.out), REPORT-9) | The compiled app with real store projection (V10, V12); reviewer r5: "No actual compiled app, real two-Mac or real Router data" |
| Shim timing (gw A14, A15, A16) | One Mac, script runs (REPORT-2, REPORT-3) | Second Mac under load and the compiled app (V10, V12, V14) |
| The link's reserve (gw A21, A6) | Rounds 22 to 24: counts only, no timing, on an overloaded Mac; memory is arithmetic, not measured | Real sockets between two Macs (V8, V13), with a time bound, native memory and many abandon-and-renew cycles |
| The draft journal (ss R46, V37) | Sol's round 73 model: Replace/Append semantics, 99 kill schedules per layout | V37 on the Router's real writer and log; V35 real power cut |
| Flush timing (ss D38, D40, A14) | One model run: forced batch about 5 ms typical, 25 ms p99, one 350 ms wait; force-when-waiting 8 to 11 ms typical, 17 to 22 ms p99; 12 to 50 of 400 drafts over 100 ms under every policy | A14's measurement on the real Router; V35 on a sacrificial machine |
| Save cost (ss A12) | 26 Nov, made-up text: 0.5 ms typical, under 8 ms p99, stalls of 4.2 s never reproduced | Real database, real items, all agents |
| Search fields and draft exclusion (ss V24, V37) | Planned cases only | V24, V37 on the product |

## 4. Seams to other projects not typed yet

| Seam | What M3 needs | State | Source |
| --- | --- | --- | --- |
| mc DEL-11 | Five read calls (inspect; page pinned at N; follow from an exact position; search; waiting approvals at N), one set of endings, positions honoured after restart, machine + session + attachment generation on every call | Record still says inspect, load, watch; seam request sent, no answer recorded | [SEAMS-FOR-OTHER-PROJECTS.md](../m3-m4-lead-notes/SEAMS-FOR-OTHER-PROJECTS.md) section 1 |
| mc DEL-15 | Serve only to a caller with a valid person ticket (sessions DEL-23); read scope in M3 | `blockedBy` lacks sessions DEL-23 | Same, section 1; Initiative Lead's dependency list |
| sessions DEL-22 | A person's readable sessions with machine id, session id, attachment generation, title, state; introduction address | No record | Same, section 2 |
| sessions DEL-23 | Short-lived Central-signed workspace ticket; fields, refresh, revocation | No record; model owner-approved 19:37 | Same, section 2; workspace-ticket note |
| approvals DEL-16 | Approvals waiting on one session for one person; "unavailable" distinct from "none" | No record; home waits for the owner | Same, section 3 |

## 5. Where sources disagree

| Deliverable | The check (20:11) | The reviewer (round 6, 19:02) | The records and pages |
| --- | --- | --- | --- |
| gw DEL-03 | design-blocked on D12 | Candidate plan yes; placement waits D12 | Overview page snapshot (19:50) also says D19 needs a decision; D19 decided 20:02 |
| gw DEL-07, DEL-04 | dependency-blocked; no decision listed | Name D19 for final timing | Overview snapshot lists D19 as needing a decision (stale) |
| gw DEL-02 | 8 typed deliverables and D12 | Also sessions DEL-22/23, approvals DEL-16; does not name D12 | Typed `blockedBy` lacks the three Central pieces (held via A24 to A26) |
| gw DEL-08 | Only gw DEL-03 | External hold on sessions DEL-22/23 | Initiative Lead: depends on sessions DEL-22, DEL-23 and gw DEL-03 |
| mc DEL-15 | mc DEL-11, ss DEL-14, sessions DEL-03, approvals DEL-08 | Also sessions DEL-23 | Initiative Lead and deliverables page add sessions DEL-23 |
| mc DEL-11 | implementation in progress | Owning Lead must adopt five calls | Record keeps the three-call contract |
| ss DEL-13 | dependency-blocked on DEL-11; five assumptions | Full plan waits D40/D41 and R6-01 | D40/D41 decided 19:09; R48, M19, V25 now carry the gate and its wrong-build case, V24 the field cases (20:14); no reviewer recheck. Deliverables page still says D40/D41 "come first" |
| ss DEL-14 | typed deps only | Full plan waits read-type adoption | Stale "earlier overview" on [overview.html](../../projects/2026-11-session-stream/overview.html) shows old titles and omits DEL-13 (check: generated views stale) |
| ss DEL-11 | implementation in progress | Yes | Stale earlier overview says "paused" |
| sessions DEL-25 | n/a | Conditional on D33 | D33 chose one file; ss A24 refuted, so not needed; the deliverables and overview pages still call it conditional |

`initiative status` could not run: three tries exited 1 with "Input changed during design check" while the design Lead edited the records. A re-run of the check at 20:19 exited 1 on "Missing HTML target: .../m4-driving.html#actions" and printed no deliverable states, so the 20:11 run (exit 0) is the last good one.
