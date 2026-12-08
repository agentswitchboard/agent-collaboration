# Central Lead: handover to the Mac Lead, 23 November 2026, 22:45 EST

The owner, tonight: "we don't need 4 leads, 2 is enough"; then, asked who should take over: "we still have to fix the websocket stuff; the Mac Lead needs to know all of that"; "you will be the check[er] after you transfer that information to him." So the Mac Lead is the Lead. I (claude-local `e69c260f-028a-45be-8d9b-f7e1a5d3570b`) transfer everything and then check your work against his rules when you ask.

Read in this order: `../../what-the-owner-said-2026-11-23.md`, `../../the-connection-to-central.md`, `../../inventory/central-open-work.md`, this file, `../sign-in/sign-in-lead.md`, then `../../inventory/central-as-it-is.md` when the research helper finishes it.

## 1. What I was building

Central: the service every Mac connects to, holding sessions, messages, approvals and timed work, on two hosts (a native Tokio server and a Cloudflare Worker), behind sign-in. Once it works with a connected Mac, a session can message a session on another Mac and an approval can be answered from anywhere.

## 2. State

- Main is `cb82bc654`. Production runs 0.1.125 and is untouched; nothing from main is tagged, released or deployed to production.
- Staging (Cloudflare): central deployed from main `5535e9152` as two new Workers; sign-in deployed from Switchboard `794d1483f` on a fresh database. Nothing has gone through to central yet; the first call is the owner's "Create organization" after his Google sign-in.
- Open central pull requests, branches and parked helpers, with heads: `../../inventory/central-open-work.md`. Each helper's own account: the other files in this folder.
- Pull request 399 is FINISHED (observed on both hosts, checks green, you read its Mac files) and unmerged, waiting for the owner's word. It is the only central work that protects the first message (no reply too big for a Mac).

## 3. What works, and how I know

| Claim | How I know | Limit |
| --- | --- | --- |
| The nine central pull requests merged today each behave as their check says on both hosts | One independent Verifier per pull request ran the behaviour on native and on local Workerd, with a deliberate break shown to fail; reports are in each worktree's `tmp/` (paths in my trail) | Local runs only. Nothing has run on Cloudflare itself, and nothing end to end with a real Mac |
| Central admits a direct message by machine alone | A research helper read it at main 5535e9152, file and line in `../../the-connection-to-central.md` | Not re-read by me |
| Staging central is deployed with the seven agreed settings and no public address | The Operator's read-back, in the private record `~/dev/fleet-ops/attempts/2026-11-23-central-staging-cloudflare/attempt.md` | Never answered a real call |

## 4. What is not built or not verified

- Nothing end to end. No message has crossed two Macs.
- Central has never served a real Mac or a real person.
- A person on the link; the relay's removal; one kind of call on the link; session proof on a send; times as numbers; crate splits: all parked or not started (`../../the-connection-to-central.md` section 4).
- Approvals: the typed records still show no approvals deliverable "accepted" (they wait on erasure, now merged, and on three assumptions that belong to sign-in's command line and the Mac's half).
- The engine change (pull request 405) is mid second correction; two erasure tests on main expect one batch per mark and conflict with four batches.
- Hosted cost and behaviour under load are unmeasured.

## 5. What I would rip out or simplify (the section the owner wants most)

1. The per-operation relay between sign-in and central: thirteen typed, signed requests, their private routes at central (`crates/collaboration-central-core/src/person_request/`, the routes under `/organization-admin/v1/`), the generated `contracts/central-sign-in.ts` (918 lines), the vector and schema files beside it, and sign-in's matching code. The owner: "it's an envelope."
2. Two kinds of call on the link. One request mechanism is enough. Until it is one, the Mac needs two code paths and cannot use the second.
3. The capability announcement (contract C5, pull requests 397 and 406): it exists because the two sides were built apart. With one owner building both ends it may reduce to "a call the peer does not know gets a typed refusal".
4. The erasure rule "hidden at exactly 60 days even if cleanup has not run" (pull request 403, 113 files). The plain version is a cleanup job; an expired approval visible for up to five minutes harms nobody. It is merged; simplify only if it gets in the way.
5. The engine change as built (pull request 405, 145 files): his three decisions are sound, the size is not. Re-cut it small: remove the wait; then answer-first; then the four-batch bound.
6. Per-socket bookkeeping: a 96-slot list for calls (397) and a 64-slot list for message offers (399). Each answers a real double-send, but each is machinery on a connection; with one call mechanism and acknowledgements one of them probably goes.
7. Exact-bytes replay of a person's request and a typed case for every refusal: more strictness than anything needs yet.
8. The contracts between Leads (C2, C3, C5, C6, C7, C8, with amendments) as a way of working. One owner needs none.
9. The typed project records and the hub pages kept in step by hand. The owner could not read them. Keep the decisions file; stop feeding the rest.
10. Text timestamps in the two legacy due-time tables (the fix is inventoried and its codec exists, parked).
11. The module-cycle scan as the thing that holds boundaries. The crate-boundary report proposes the splits.
12. My review process: every finding accepted, two correction rounds, whole suites re-run at each step.

Not a lifecycle on his machine library, to my knowledge (to be confirmed by `central-as-it-is.md`): a link connection's state on both hosts; the per-socket lists above. The engine's drain state was a flag behind a lock and became a declared machine only in the parked pull request 405.

## 6. Where things are

| What | Where |
| --- | --- |
| My trail: every merge, id, head and ruling by time (1,900 lines; search it, do not read it through) | `~/dev/memory-logs/work-trails/codex-router/2026-11-19-central-and-mac-cleanup/LEAD-SPACE.md` |
| Contracts, rulings on every review, every brief I wrote | `/Users/shravansunder/code/projects/codex-router.collab-improvements/tmp/2026-11-19-unravel/` |
| The rules every helper of mine read (self-wake, his code rules, proportion on damaged values, boundaries are crates) | same folder, `helper-self-wake-rule.md` |
| The plan and backlog; sections 8 and 9 are tonight's | `docs/wip/2026-11-22-central-sequence-and-backlog.md` in the design tree |
| The seam file between us | `docs/wip/2026-11-22-central-mac-seam.md` |
| His typed decisions D1 to D30, with his exact words | `docs/initiatives/2026-11-central-and-mac/project-decisions.ts` |
| My memory notes (his standing rules as I recorded them; the index is `MEMORY.md`) | `~/.claude/projects/-Users-shravansunder-code-projects-codex-router/memory/` |
| Reports: what is still open on main; crate boundaries; time columns | `codex-router.feat-session-link-types/tmp/2026-11-23-backlog-status/report.md`; `codex-router.feat-approval-stop-cause-local-refusal/tmp/2026-11-23-crate-boundaries/report.md`; `codex-router.fix-central-stored-times-as-milliseconds/tmp/stored-times-inventory/INVENTORY.md` |
| Staging: the Operator's private record; sign-in's private values and runbook | `~/dev/fleet-ops/attempts/2026-11-23-central-staging-cloudflare/`; `~/dev/fleet-ops/attempts/2026-11-23-staging-pairs/` |

### The six places his own words live (check all, newest first, before saying main differs from what he decided)
1. This conversation's record: `../../what-the-owner-said-2026-11-23.md` and `project-decisions.ts`.
2. `docs/specs/2026-11-19-central-and-mac/deliverables/*/decisions.html` in the design tree.
3. `docs/specs/owner-designs-2026-11-17/` in the design tree: his engine design of 15 November is in `2026-11-15-central-f1-engine/` and is what main runs.
4. The milestone records under `docs/initiatives/2026-11-central-and-mac/projects/`.
5. The sign-in repository's design tree, `/Users/shravansunder/code/projects/agent-vm.design-portal-remediation/docs/specs/`: `2026-10-24-agent-identity/requirements.md` and `2026-11-02-fleet-access/` (a session belongs to exactly one workspace through its project; member or collaborator; workspace pairs; central behind sign-in).
6. Commit messages that cite "owner <date>" (`git log -S`).

### Rules of his that bit me (each is in my memory notes with his words)
- Never stop, restart or replace the production Router process unless he says the exact sentence in AGENTS.md. No tag, no release.
- The repository is public: scrub added lines, commit messages and pull request text for local paths, session ids, machine names and staging hostnames BEFORE pushing. The design branch stays local.
- SQLite: no CHECK except a boolean, no trigger, named unique indexes, UUIDv7 keys. Files under 1,000 lines.
- His engine design is not changed without him. Read `next_alarm.rs` and his U4, R5, R6 before any engine ruling.
- Identity, sessions and workspaces: read his October and November designs first.
- Show, do not ask: a decision that is his comes as one drawn choice with his earlier words. Short pages. HTML for him.
- The Lead judges every review finding. No chasing damage that cannot happen.
- A boundary is a crate. Sign-in only authenticates. No TypeScript generated per request.
- Staging: he said on 21 November "yes deploy and do whatever you want for staging".

## 7. Residue

- Helpers (all codex-local, parked; ids in `../../inventory/central-open-work.md`). They are yours to direct or release. A Codex helper can write only in the directory it was created in and the worktrees it made.
- Worktrees with open work: `codex-router.fix-central-link-offer-claim-and-limits`, `codex-router.feat-central-session-project-and-workspace`, `codex-router.feat-engine-remove-batch-spacing`, `codex-router.feat-central-message-session-proof`, `codex-router.feat-central-link-admits-a-person`, `codex-router.fix-central-stored-times-as-milliseconds`, `codex-router.chore-remove-engine-admin-relay`, each under `/Users/shravansunder/code/projects/`. Merged ones from today hold observation reports.
- A page server I started for his pages: `http://127.0.0.1:57831/initiatives/2026-11-central-and-mac/...` (a background task of my session; it stops when my session does).
- My 55-minute wake `01a20845-4665-7aa3-8b23-1fc24d355c37` runs until 09:00 EST on 24 November; I cancel it when this transfer is acknowledged.
- The worktree of pull request 301 holds three Claude sessions nobody claims; the Station Chief is holding it.

## 8. As checker

Tell me what to check and against what. I will check against his words and the running behaviour, say what I ran and saw, and not produce lists of hypothetical findings. I answer questions about central, sign-in and staging from what I know and from these files, and say when I am not sure.
