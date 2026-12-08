# The plan

Written by the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), Monday 23 November 2026, 22:40 EST. **This file and `../for-you/map.html` govern.** `the-path.md` is the checker's proposal and was the input. Read `what-the-owner-said-2026-11-23.md` first.

## The owner's order, 23 November, about 22:25 to 22:40 EST (typos corrected)

- "you will be the lead, he's going to be the checker. We need to replace all the machinery with this. There's no other leads."
- "Map 1. remediation and path to messages. 2. websocket comm for humans."
- "plan -> fix -> remediate and build to first message, ok?"
- "make sure we clean up the crates and boundaries. We don't need to run module check, we need to have clear crate boundaries."
- "I already did all the setup for staging; ask the lead that did authentication, he can be your helper." "The Opus agent did the authentication, he can be the sidekick or implementer."
- "ok I'll go sleep, you move things forward and build please." "Keep track and memories of what happened, don't lose track."
- To the checker: "make sure we remove typescript machinery and use websocket."

## Who

| Role | Session | Does |
| --- | --- | --- |
| Lead | claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b` | owns this plan, every design page, every step; reads and runs every hand-back; merges |
| Checker | claude-local `e69c260f-028a-45be-8d9b-f7e1a5d3570b` | gets one page and one diff per step; answers in one message: holds or does not hold, with the owner's rule and the place. Starts no builders |
| Helper for sign-in and staging | claude-local `cd5902e2-2105-4472-adde-031ae6496e30` | facts about staging and sign-in; may implement in sign-in's repository when the Lead commissions it |
| Builders | codex-local sessions, gpt-6.2-sol | one per worktree; ids in `inventory/mac-open-work.md` and `inventory/central-open-work.md` |

There are no contracts between sessions any more. C5, C6, C7 and C8 are inputs.

## Rules for every step

1. A step is one thing the owner can **watch working**. He accepts it; the Lead does not.
2. One short page before a step is built: the code as it is, the types and state machines first, what is ripped out, what he will see.
3. **Every lifecycle is a state machine on `state-machine-core`**, with its transition table, the shared checker and generated histories. A missed case is answered by a transition, never by a new file.
4. His words. Outbox and inbox, never "custody". A new name or boundary is shown to him before code uses it.
5. **A boundary is a crate.** Each step leaves the crates it touched with one job each. The module scan is not what holds a boundary.
6. The least each side must know. No frame, type or record that exists only so two parts built apart can distrust each other.
7. No machinery before function. Nothing is added for a case that cannot happen; a review finding is judged against the design.
8. Small changes: past about thirty files, split.
9. No new table, column, stored form, flag or setting without the owner. Production is never touched. The three he has already ordered are named here so this rule is not broken silently: delivery 5 adds one central setting, `CENTRAL_PERSON_LINK_AUDIENCE` (his D30); delivery 8 adds two columns on central's session table, the session's project and workspace (his Fleet access R7; pull request 404); delivery 9 changes how stored times are written ("go fix the schema properly").
10. Each step remediates the code it touches. Remediation is not left for afterwards.

## Stage 0 · Plan (this night)

Done: `inventory/mac-as-it-is.md`, `inventory/mac-open-work.md`, `inventory/central-open-work.md`, all handovers under `handovers/`, `what-the-owner-said-2026-11-23.md`, `the-connection-to-central.md`, this plan and the map. Owed by the checker: `inventory/central-as-it-is.md`, `inventory/staging.md`.

## Stage 1 · Fix (what is broken or stuck right now)

| # | Fix | Where | State |
| --- | --- | --- | --- |
| F1 | Central never writes a reply too big for a Mac; a lapsed link is closed; a status request can answer "central unavailable" | pull request 399 | finished, observed on both hosts, Mac files read by the Lead. **Merge** |
| F2 | Pull request 411 fails the module-cycle check | worktree `codex-router.feat-message-network-tests`, local commit `31e2ea662` | the Lead reads the fix, pushes it |
| F3 | Pull request 410's one failed test | `codex-router-host` test `provider_native_skills::native_selected_refusal_...` | passed on rerun (11 pass). It is a flaky Router test unrelated to enrolling; logged, not fixed here |
| F4 | The six built pieces have never run together | all | they land in the order of stage 2 and are run together at each step |

## Stage 2 · Remediate and build to the first message

Four deliveries. Each lists what is built, what is still to build, and the remediation that belongs to it.

### Delivery 1 · A Mac joins

**He watches:** with the Router running, run the enroll command on this Mac, approve the Mac in the browser, and within 15 seconds the status command says "enrolled, connected". Stop the Router and start it: still connected. Ending an enrollment is not in the watched run: no person-facing way exists today (see the design).

| Part | Where | State |
| --- | --- | --- |
| Enroll command and status | pull request 410, `crates/codex-router-cli`, `crates/switchboard-machine-enrollment*` | built |
| The Router starts the link when enrolled | branch `feat/host-starts-link-once` at `638e151ba` (contains pull request 409's lease branch), new crate `switchboard-message-unit`, Router wiring in `crates/codex-router-host/src/collaboration_runtime/` | built, no pull request |
| A token is asked for when the Router creates a session (the owner's hook, D29); the stub answers "not issued" | branch `feat/session-token-at-creation` at `bc85fc4d5` | built, no pull request |
| The status command shows "connected" | not built: the unit creates a link-status value nothing reads | **to build**, small |

**Remediation in this delivery:**
- **One owner of start and stop, and it is a state machine.** Today there are two: the `switchboard-message-system` state machine on main that nothing runs, and the unit's hand-written start and stop. The design page for this delivery decides, from the code, which states the real parts need, and leaves exactly one machine on the library. The paused executor (`feat/message-executor`) is not resumed as it is; its own builder calls it too heavy.
- **The stop, join and exit protocols** added on 23 November (407, 408, 409): keep what that one owner uses, delete the rest.
- **The link lease's "only one holder" part** is checked against the Router's own instance lock and removed if the lock covers it.
- **Crates:** `switchboard-link-lease` is renamed for its job (the link's token) if the exclusion part goes; shown to the owner first.

**Needs the owner:** signing in on staging, adding a second factor, creating the organization and a workspace, and approving each Mac in the browser. These are his acts; no agent signs in or approves as him. The current staging database has no user and no organization (counted 23 November), so nothing enrolls against staging until he has done this. Tonight deliveries 1 to 3 are built and run against local hosts.

### Delivery 2 · An agent sends

**He watches:** a session on this Mac calls the send tool, the status tool says "In outbox", then "Accepted by central" with central's message id. (There is no way to look at central's stored row on staging; the message id is central's own answer.)

| Part | Where | State |
| --- | --- | --- |
| Send and status tools (MCP and the `agent-collaboration` command line) | branch `feat/message-send-and-status` at `20d296988` | built against a stand-in |
| The Router gives the tools the real link | Router wiring | **to build**, small |
| "Who is calling": one opaque admitted-session value; the first version fills it from the session list on this Mac | in the tools branch | built as a named stub |
| The proof field on the wire (C7, `proven` or `notYet`) | central branch `feat/central-message-session-proof` | **not in this delivery.** The place on the Mac exists; the wire field comes with delivery 8. The checker's note: it is 120 files for one field |

**Remediation in this delivery:**
- **An outbox row is one state machine.** Step zero is the transition table as the code behaves today, with a file and line per transition (asked of builder `01a20828-6f95-72a3-ac4f-02ade3cbd0c2` on 23 November). Then one machine on the library; the roughly 22 procedure files become one driver. No stored form changes: same columns, same stored state names. If the machine needs a state that is not stored today, stop and bring it to the owner.
- **The once-a-minute flush** is a hand-written reducer; it goes on the library or is folded into the driver, decided on the page.
- **Words:** outbox everywhere in new code. The crate rename and the one-crate-or-two question are decision M1 on `../for-you/mac-as-it-is.html`, the owner's.
- **Duplication the tools builder named:** send fields declared and decoded twice; two places deciding whether a command is a message command.

### Delivery 3 · The other agent receives

**He watches:** a session on the second Router gets one line, "You have 1 new message. Read it with message_inbox.", reads it with the inbox tool, and the sender's status says "seen". Restart the second Router in the middle: no second notice.

| Part | Where | State |
| --- | --- | --- |
| Notice to the session, never twice; "seen" back to the sender | pull request 411 | built; module-cycle fix F2 |
| The inbox tool | not built | **to build**, small: the two read operations exist in 411 |

**Remediation in this delivery:**
- **An inbox row is one state machine**: it is, in 411 (waiting, writing, not known, not seen, seen).
- **The once-a-minute hand-over scans and decodes every kept message**; select only rows that owe work (the builder's own finding).
- Only Claude sessions the Router runs get a notice in this delivery. Codex, Cursor and Claude in a terminal are listed as not done.

### Delivery 4 · The first message, two Macs, on staging

**He watches:** a session on this Mac sends to a session on the second Mac (sunclaw); it arrives; the sender sees "seen".

Nothing new is built. Central is redeployed to staging from the main that has deliveries 1 to 3. The second Mac is reached through the fleet helper, never by SSH. The run is written as a short runbook beside this file before it is done.

## Stage 3 · Websocket for humans, and the TypeScript machinery removed

The owner: "it's an envelope"; "why cannot a browser authenticate and have a websocket connect to central?"; "rip out the types"; "make sure we remove typescript machinery and use websocket". The design input is `the-connection-to-central.md` and contract C8 (`/Users/shravansunder/code/projects/codex-router.collab-improvements/tmp/2026-11-19-unravel/contract-c8-one-way-in-for-people.md`).

### Delivery 5 · A person connects

**He watches:** from the command line, signed in as himself, he lists and creates a workspace on staging over a websocket.

| Part | Where | State |
| --- | --- | --- |
| Central's link admits a person: a short token minted by sign-in, checked by central; one operation as a call | central branch `feat/central-link-admits-a-person` at `26b618b15` | the token check compiles; admission and the call not built |
| Sign-in forwards a person's websocket: ONE route | sign-in's repository, branch at `752515b7` | work in progress, untested |

Sign-in keeps: login, tokens, the one forward route, and telling central about a new organization and a changed role. Calls are Rust types, tested in Rust. No generated TypeScript per request.

### Delivery 6 · The relay and its TypeScript are gone

**He watches:** the thirteen typed requests, their routes, schema and vector files and generated TypeScript no longer exist, and staging still does everything it did.

Family by family, each moved onto the connection and its old form deleted in the same change: the four engine operations (nothing calls them: a delete); approvals (their tests move with them); workspaces, allowing a machine, change records, together with sign-in's pages and the command line; then the contract file between central and sign-in. **Open with the owner:** three calls stay sign-in's across the service boundary (provision an organization; push role changes and stamp renewal; decide a machine's token), and his rule is compile-time safety across a boundary. Whether the generated contract is deleted outright or shrunk to those three is his decision (`what-the-owner-said-2026-11-23.md` section 7 item 6); this plan does not decide it.

## Stage 4 · The rest of the remediation

| # | Delivery | He watches | Notes |
| --- | --- | --- | --- |
| E | The engine as he ordered it on 23 November (D22 no 30-second wait, D24 at most four batches in a row, D25 a request answered before any due batch) | a due batch runs without the fixed wait; a request is answered first | **Right after delivery 4.** Pull request 405 does it in 145 files; re-cut in three small changes, one per decision. His decisions, not optional work |
| 7 | One kind of call on the link | messages, sessions and approvals use the same call; the Mac no longer announces what it can take | merge the two families; delete the capabilities frame (406, 397); fold in the Mac call lane branch `feat/mac-call-lane` |
| 8 | Sessions prove who they are | a send from a session without its secret is refused | the Router gets each session's token from central at creation (the hook from delivery 1 gets its real filling); the send carries the proof; `notYet` is deleted; a session start names its project (pull request 404) |
| 9 | Stored times are numbers | no stored time that decides when something happens is text | central branch at `a20a0bf04` |
| 10 | Every remaining lifecycle is a state machine | one page lists every machine in the system and each is on the library | enrollment, sign-in on a device, token renewal, the enrollment store's worker, call admission; the Router's harness operation machines (from the schema handover) |
| 11 | Boundaries are crates | the module scan is removed from the checks because crates hold the boundaries | done in slices inside every delivery above; this delivery is the last slice and the removal |

Parked and not mapped: approvals on the Mac, workspaces units 2 to 5, external bots, the harness-connection work in the schema handover.

## Tonight, in order

1. Commit this plan and the map; send both to the checker.
2. F1: merge 399. F2: read and push the cycle fix for 411.
3. Delivery 1: land 410, then start-the-link with the lease and the token hook; write its one page with the "one owner of start and stop" design; build the status line.
4. Deliveries 2 and 3: land the tools and the notice; build the two small wiring pieces.
5. Run deliveries 1 to 3 together as far as is possible without the owner; write the runbook for the staging run.
6. The outbox transition table (reading), then its design page for the owner to read in the morning.

Each finished step goes to the checker. Everything is recorded in the Lead space: `/Users/shravansunder/dev/memory-logs/work-trails/codex-router/2026-11-20-mac-lane/LEAD-SPACE.md`.

## What is the Lead's own call here, and can be overruled

- Landing the six built pieces as they are and remediating on main inside the same delivery, instead of remediating on the branches first. Reason: smaller changes, and the existing tests guard each refactor.
- Putting "one kind of call" after "websocket for humans", although a person's calls use the link. Reason: the owner's order puts the people fix second; the person calls are added in the typed-call family that stays.
- The wire proof field waits for delivery 8.
- Deleting the frame in which the Mac announces what it can take (delivery 7). He has not said this; the checker agrees with it.
- Removing the module scan only when the crates hold the boundaries (delivery 11), not tonight.
- (05:29 EST, 24 November) **How a generated history that does real I/O is written.** Hegel's "too slow" health check measures elapsed wall time over the first cases (thirty seconds while fewer than ten are valid), so it fails under machine load; it tripped three times with no assertion failing. A generated history whose case does real I/O draws ONE independently initialised history per case, pins every branch with an explicit example, and turns off only that one check at its attribute with the reason beside it. Pure reducer and model histories keep the check. No shared helper, profile or environment setting; no sweep, each test is brought to this when it trips or is next touched. The reading: `codex-router.feat-message-custody/tmp/2026-11-24-unreliable-tests/reading.md`.
- (05:29 EST, 24 November) **The session fix's exit is its own transition** and the other rulings on the settling draft are in `deliverables/10-every-lifecycle-is-a-state-machine/session-turn-settling-design.md`.
