# Carry-forward ledger: every design set and open branch gets an owner and a state

Central Lead, 22 November 2026. Why this exists: the owner's link-and-Mac-core design sat uncommitted in one worktree and was left out of the project for three days, and its implementation sat in open pull requests nobody on the current work read. A sweep of every codex-router worktree and the open pull requests, run 22 November about 22:50 EST, found the items below. None is classified yet. Each gets, from the Lead named: carried into the project (where), superseded (by what), or dropped (owner told), and until then nothing may be called "not existing" or "not designed" without checking this list.

Rule from now: when a role, a lane or a plan changes, every design set and every open branch of the old arrangement is entered here the same day.

**Correction, 22 November about 23:10 EST.** Most of the sets below are NOT lost: on 20 November the Central Lead preserved every design set that existed only as untracked files into `docs/specs/owner-designs-2026-11-17/` in the design worktree (commit fa42b7ecc), with a map (`docs/specs/2026-11-19-central-and-mac/map.html`, `seams.html`, `seam-inventory-2026-11-21.md`). The owner's decision record is there too: `owner-designs-2026-11-17/2026-11-12-workspace-storage/owner-decisions.md` (the outbox decisions of 15 November are lines 195 to 215). So the failure was not a missing file: the typed project was built on 21 November without reading that archive. The question for each row is therefore: does the TYPED PROJECT carry what the archived set decides?

## Design sets (archived in owner-designs-2026-11-17 unless noted)

| Worktree | Path | Lead to classify | State |
|---|---|---|---|
| collab-improvements | docs/specs/2026-11-19-link-and-mac-core/ | Central | Archived 20 Nov; TYPED 22 Nov as milestone link-and-mac-core |
| collab-improvements | docs/specs/2026-10-04-board-orchestration-design/ (3 files modified, uncommitted) | Central | unclassified |
| collab-improvements | docs/wip/experiments/ | Central | unclassified |
| design-central-storage-reset | docs/specs/2026-11-09-d1-in-place-migration/ ; docs/wip/2026-11-08-d1-link-health-release/index.html (modified) | Central | unclassified |
| refactor-central-crate-split | docs/specs/2026-11-17-central-crate-split/ ; 2026-11-17-central-rip-out/ ; 2026-11-17-fleet-runtime/ ; 2026-11-17-link-and-router-retrofit/ | Central | unclassified; the last one is about the same link and Router and must be read against link-and-mac-core first |
| feat-sqlx-do-clean | docs/specs/2026-11-12-workspace-storage/ ; 2026-11-15-central-f1-engine/ ; 2026-11-15-central-s4a-d10-remove-old/ ; -d5-wake-model/ ; -d6-wake-machine/ ; -d7-delivery-machine/ (and more; 15 entries) | Central | unclassified |
| feat-codex-app-server-contract | docs/specs/2026-11-13-protocol-contracts/ d0 to d5 (14 entries) | Mac | unclassified |
| feat-antigravity-acp | docs/specs/2026-11-20-antigravity-acp/ | Mac | unclassified |

## Open pull requests older than today

| Pull request | Branch | Last updated | Lead to classify | State |
|---|---|---|---|---|
| 307 | feat/link-router-inbox | 19 Nov | Mac (port), Central (wire) | being ported: stores and flush reusable, driver and old Deliver/Ack stale; inventory in collab-improvements tmp/2026-11-19-unravel/pr307-inventory.md |
| 300 | feat/central-link-pr3 | 19 Nov | Central | no commit of its own beyond 307 (inventory); close after the port |
| 306 | feat/link-contract-additions-2 | 19 Nov | Central | holds reopen-thread, partial area and project updates, description search, not on main; unclassified |
| 329 | fix/sessions-admission-follow-up | 21 Nov | Mac | unclassified |
| 323 | feat/phase-1-acp-12b | 21 Nov | Mac | unclassified |
| 251 | refactor/sqlx-only | 10 Nov | Central | unclassified |
| 194 | test/no-wall-clock-host | 30 Oct | Mac | unclassified |

## Classification result (21:44 EST, 22 November)

Report: collab-improvements worktree `tmp/2026-11-19-unravel/carry-forward-classification.md` (every row has the file and line it was read from). It checked the owner's decision record and every archived set, entry by entry, against the typed project.

**77 distinct owner decisions have no typed record in the project; 68 more are carried only partly.** About 50 further rows are decisions he later reversed or that are historical.

The 77, by what they are about, and what happens to each group:

| Group | About how many | Where it stands | What is done |
|---|---|---|---|
| The board and workspace model (areas, issues, deliverables and their roles, backlog, references and links, thread joining, statuses, work log, read marks) | 35 | Built and merged in the workspace storage work; this project's typed design never covered boards | The archive set `2026-11-12-workspace-storage` stays its design. No typed milestone tonight. Before any board change, that set and the record are read first |
| Wakes (one per session with its creator, four states, seven-day one-shots, fired means central recorded it, pause and resume, first-fire wait, keep-warm separate) | 15 | Main has a smaller wake model; the full rules are live and unbuilt | A wakes milestone is typed FROM the archive sets when wakes are next worked; not before the approvals journey |
| Schedules and automations (no expiry unless set, run history, what ran where, instructions with revisions, exclusive thread ownership, import and export, run deadline, the September tests) | 12 | Main has timers; the full behaviour is live and unbuilt | Same: typed from the archive when taken up |
| Notices (15, 25 or 55 minutes aligned on a shared clock, four kinds collated, dropped after 24 hours, the cadence operation) | 8 | Partly merged | Same |
| Engine parameters (a 30-second floor between due batches, a 50-second look-ahead, 250 per kind, retire after two counted failures, retire failing notice units after 60 days) | 6 | Merged in the engine; the 50-second look-ahead is in `central-engine-model/src/due_batch_policy.rs` (read 22 November). The others not yet checked against code | Central Lead checks each against main and types them on the central-path milestone |
| Rules for all work (SQLx for every migration, crons only with his OK, only boolean CHECKs, no Python in the repository, UUIDv7 keys and prefixed tables, generic machine core in its own crate) | 7 | Followed through AGENTS.md and the Leads' notes, not typed | Added to the project's shared decisions |
| Mac items (cache keep-warm settings, remove routers.jsonc from the connected Router) | 2 | Mac Lead's | Mac Lead classifies |
| Other (staging load target of 5 a second with 99% under a second; the organization stamp for cold alarms; redaction deletes text) | 4 | Mixed | Central Lead checks each |

None of the 77 changes tonight's sequence for the link, messages, sessions and approvals: the decisions that looked like conflicts (no session secrets; acknowledgements on the minute flush; native acknowledgement is enough; batches for every request type) are ones he later reversed, and the report cites the reversal.
