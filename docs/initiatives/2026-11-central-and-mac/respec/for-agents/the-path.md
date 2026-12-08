# The path, as the central Lead mapped it for the owner on 23 November (input to the Lead's plan)

The owner, 23 November, about 22:25 EST: "you be check[er], he will be lead. Map out the path, I agree with you. Make sure we remove typescript machinery and use websocket." To the Mac Lead the same minute: "Map 1. remediation and path to messages. 2. websocket comm for humans"; "make sure we clean up the crates and boundaries. We don't need to run module check, we need to have clear crate boundaries."

The Mac Lead is the Lead and owns the plan: `plan.md` and `../for-you/map.html` GOVERN. This file is the checker's proposal, the one the owner said he agrees with, written down so nothing in it is lost. Details of every server-side item: `the-connection-to-central.md`. State of every parked branch: `inventory/central-open-work.md`.

## Rules for every step (the owner's, from tonight)
- Surgical changes; clearly bounded deliverables; step by step. Each ends in something he can watch.
- One page of design before a step starts, beginning from the code as it is, types and state machines first.
- Small changes; split anything past about thirty files.
- The Lead builds; the checker checks against his rules in one message: holds or does not hold, with the rule and the place.
- No contracts between sessions, no generated TypeScript per request, no machinery before function.

## Part 1 · To the first message

| # | Deliverable | He can watch | What changes | What exists already |
| --- | --- | --- | --- | --- |
| 1 | A Mac joins | Enroll this Mac, approve it in the browser, status says connected | The enroll command; the Router starts the link once when enrolled | Built, unmerged: pull requests 409 (lease), 410 (enroll), start-the-link with the token hook. Staging is deployed; his sign-in creates the organization, then a workspace |
| 2 | An agent sends | A session sends; central shows the message stored | The send and status tools | Central's side is on main. Pull request 399 (finished, observed) stops a reply too big for a Mac from dropping its link: merge it before this step |
| 3 | The other agent receives | The message appears in a session on the second Mac | The notice (pull request 411, built) and the inbox tool | Central's offer and receipt are on main |
| 4 | First message, two Macs, on staging | He watches it arrive | A run, with a redeploy of central from the main that has steps 1 to 3 | The staging runbook pieces are in the Operator's and sign-in's private records |

One choice inside step 2 for the Lead: the session-proof field on the send (contract C7) is signed and built as types, but it is 120 files for one field. The owner allowed the first version to go without enforced proof as long as its place exists. The place on the Mac (one point that says which session is calling) costs nothing on the wire; adding the wire field can wait for step 8.

## Part 2 · Remediation, in this order

| # | Deliverable | He can watch | What changes | What exists already |
| --- | --- | --- | --- | --- |
| 5 | Websocket for humans: one way in | Create a workspace from the command line over a websocket | Central's link accepts a person (short token minted by sign-in, checked by central); sign-in gets ONE pass-through route; the first operation as a call | Contract C8 with the exact token and rules; central branch at 26b618b15 (verifier compiles); sign-in branch at 752515b7 (work in progress, untested) |
| 6 | The TypeScript machinery and the relay are gone | The thirteen typed requests, their routes, vector and schema files and generated TypeScript no longer exist; staging still works | Family by family, each moved onto the connection and its old form deleted in the same change: engine (nothing calls it: a pure delete), approvals (move their tests too), workspaces and machine approval together with the pages and the command line, then the contract file shrunk to the calls that stay sign-in's (provision an organization, push role changes, renew its stamp, decide a machine's token) | Sign-in's list of every file that exists only for the relay is in `handovers/sign-in/sign-in-lead.md` and the Sign-in Lead's message quoted in my trail at 21:50 |
| 7 | One kind of call on the link | Messages, sessions and approvals use the same call | Merge the "request" family into the typed-call family (or the reverse; the Lead decides from the code); the Mac gets ONE way to call central | Nothing built. The Mac Lead started a call lane on the Mac on 23 November; fold it into this |
| 8 | Sessions prove who they are | A send from a session without its secret is refused | The Router gets each session's token from central when it creates it; the send carries the proof; the "not yet" case is deleted; a session start names its project | Pull request 404 (session start names its project, corrected); contract C7 types at f5f588a44; the Mac's start machine on main |
| 9 | Stored times are numbers | No stored time that decides when something happens is text | The two legacy due-time columns first, then the rest in groups | Inventory of 139 time columns and the codec, parked at a20a0bf04 |
| 10 | Boundaries are crates | The module check is no longer needed to hold boundaries | Mechanical moves with no behaviour change, in the order of the crate-boundary report | The report: 36 central packages, no grandfathered cycles, the scan takes 331 seconds |

Step 10 can be done in slices between other steps wherever a step is about to add a responsibility to a crate that already has several; the owner asked for clear crate boundaries tonight, so do not leave it all for last.

## Parked work and what the proposal does with it

| Work | Proposal |
| --- | --- |
| Pull request 399, link rules | Merge before step 2 |
| Pull request 404, a start names its project | Hold for step 8 |
| Pull request 405, the engine without the 30-second wait | Hold; after step 4 re-cut it in three small changes (remove the wait; answer first; the four-batch bound). His three decisions stand (D22, D24, D25) |
| C7 types, C8 branches, stored-times branch | The starting points of steps 8, 5 and 9 |
| Approvals on the Mac, workspaces units 2 to 5, external bots | After this path; not mapped here |

## What the checker still owes the Lead
- `inventory/central-as-it-is.md`: a research helper is reading the code; the checker reads the result and checks a sample against code before the Lead builds on it.
- `inventory/staging.md`: what is deployed, how to redeploy and roll back, from the Operator's record and sign-in's handover.
