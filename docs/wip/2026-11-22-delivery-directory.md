# Delivery directory: central's side

Kept by the central Lead. Last updated 22:13 EST, 22 November 2026. One row per unit of work: where it is discussed (board project), where it is built (branch, pull request), who builds it, and its state. The order of work is in [the delivery sequence](2026-11-22-delivery-sequence.md); questions between the two Leads are in [the seam file](2026-11-22-central-mac-seam.md); follow-ups are in [the backlog](2026-11-22-central-sequence-and-backlog.md). The Mac's side has its own directory, kept by the Mac Lead.

Board: "Central and Mac: delivery", one project per phase (projects 1 to 6). A seventh project, "Harness and Codex provider (Phase 1)" (01a2066d-3165-7ded-bab5-b31603f19899), is the Schema Lead's; both Leads are advisors on it. The two Leads' thread has a 30-minute notify.

## Phase 0: land what is in review

| Unit | Typed deliverable | Branch / pull request | Builder | State |
|---|---|---|---|---|
| Machine login with typed close codes | central-path DEL-03 | 360 | released | merged, accepted |
| Shared approval request types | approvals DEL-01 | 361 | types and store builder | merged; typed acceptance waits on the Mac Lead confirming approvals A3 and A4 (seam row 19) |
| Approval lifecycle machine | approvals DEL-02 | 362 | same | merged; acceptance recorded at 213f69315, same wait |
| Engine-owned due table | central-path DEL-15 | 363 | released | merged, accepted |
| Stop cause "ask withdrawn" | approvals DEL-01 | 364 | same | merged |
| Contract C1: held session starts and endings | approvals DEL-01 | 366 | same | merged |
| Session lifecycle types (Create, Bind, End) | sessions DEL-01 | 368 | session types builder | merged 22:13, main 7ca82cbce |
| Typed calls on the machine link, both directions | central-path, new deliverable owed | feat/link-typed-calls, 367 | link builder | reviewed and corrected; needs main merged again (two conflicts with 368); Verifier observation running |

## Phase 1 and 2: a real Mac connects; one message between two Macs

| Unit | Typed deliverable | Branch / pull request | Builder | State |
|---|---|---|---|---|
| Central's half checked against the owner's message design, rule by rule (R1 to R25) | link-and-mac-core | report only | research helper | commissioned 22:20; decides what central still builds |
| Central's half of the program design and the verification design for the message system | link-and-mac-core | design worktree | central Lead | owed; written after the rule check returns |
| Strict decoding of older frame families (link review finding 8) | central-path | not started | link builder, after 367 | queued |
| One frame size limit as a constant on both hosts | backlog 22 | not started | | queued |

## Phase 3: sessions

| Unit | Typed deliverable | Branch / pull request | Builder | State |
|---|---|---|---|---|
| Session service (create, bind, end, facts) | sessions DEL-02a | feat/fleet-actor-identity | session service builder | reviewed, seven corrections done; final proof on new main, then READY and I push |
| Central composes the link calls on both hosts, step 1: the session calls (Create, Bind, End) reach the session service | sessions DEL-02a | not started | link builder, after 367 and the session service are on main | owed: found by the Mac Lead at 22:19, 367 composes no production dispatcher |
| Terminal sessions adopted for messaging only | backlog 4b | not started | | queued behind the service |

## Phase 4 and 5: one approval; a parent answers its delegate

| Unit | Typed deliverable | Branch / pull request | Builder | State |
|---|---|---|---|---|
| Central's approvals store, its only writer, the one-hour limit | approvals DEL-03 | feat/fleet-approvals-store-core | types and store builder | reviewed (eleven findings, ten taken, ruling written); correction pass running; session admission step waits for the session service on main |
| Central composes the link calls, step 2: RegisterRun and the approval calls reach the store (this is 'approvals on the machine link') | approvals DEL-04 | not started | | after step 1 and the store; only then can a Mac reach 'registered' against a real central |
| Person entry: list, read, decide, with the person admitted by type | approvals DEL-05, sign-in DEL-06 | not started | with the Sign-in Lead | contract C3 owed first |
| The parent's side: read and notice | contract C2 | not started | | contract owed first |
| The stream item for a waiting approval | contract C4 | not started | | contract owed first |

## Not central's

The Mac's message half (machine identity, outbox, inbox, connection, the core database) and the deletion of the old Mac storage are the Mac Lead's, in the link-and-mac-core milestone's deliverable files. Sign-in is the Sign-in Lead's.
