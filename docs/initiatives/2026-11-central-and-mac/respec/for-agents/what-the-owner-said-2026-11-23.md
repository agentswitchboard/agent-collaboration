# What the owner said on Monday 23 November 2026, and what it means

Written by the central Lead at 22:20 EST on 23 November, from the conversation itself. It is the starting point for specifying everything again. The owner is Shravan. His words are quoted with spelling corrected; the exact typed text of each decision, with its number, is in `../../project-decisions.ts` (D16 to D30).

Read this file before any other file in this folder.

## 1. Where he stands at the end of the day

- Nothing works end to end. No message has gone between two Macs through central.
- He judges that very little progress was made on what is one small part of his system, and that the Leads over-built: "all of this literally to do something that is one small part of my system and you have made so little progress."
- He wants everything written down and specified again: "write everything down into design components and deliverables and show me the folder, full inventory of states and details so agents can look at it ... what I should look at and what agents should [look at] in md files. For [me] html. Let's spec out everything again."
- He reduced the Leads from four to two: "we don't need 4 leads, 2 is enough. Everything is going to be done by 2 leads." The two are the central Lead and the Mac Lead. Sign-in's work goes to the central Lead; schema and the Router's connections to agent programs go to the Mac Lead (the Leads' split, agreed between them; not his words).
- His first, angry draft of the way forward, which he said he was not sure about: stop every helper's wake; the two Leads get three 55-minute wakes; break the plan into remediation, step by step, to the first message; the plan and design fully done; each deliverable with a full design that starts from the current system, so he can fully understand it.

## 2. His decisions of the day, newest first

| When (EST) | His words | What it means | Recorded |
| --- | --- | --- | --- |
| about 22:10 | "write everything down into design components and deliverables ... full inventory of states and details ... html for me, md files for agents ... let's spec out everything again" | This folder. All building is parked. | this file |
| about 22:05 | "we don't need 4 leads, 2 is enough" | Two Leads. Handovers requested from the Sign-in Lead and the Schema Lead. | memory, trail |
| about 21:45 | "rip out the types"; "we do not need every request having typescript types when we should be using websocket" | No TypeScript generated per request. The per-operation relay between sign-in and central is deleted. | D30, contract C8 |
| about 21:40 | "how do we fix this asap?" | Start the fix beside the path to the first message. | contract C8 |
| about 21:35 | "why cannot a browser authenticate and have a websocket connect to central?" | A person reaches central over the same connection a Mac uses. | D30 |
| about 21:30 | "it's an envelope. Why does sign-in have to do anything other than making sure it's authenticated?"; "this is not what I asked for" | Sign-in: login, tokens, pass-through, and the few facts only it knows. Central owns the operations. | D30 |
| about 21:25 | of the module-cycle check: "this is dumb, make sure you split things out in crates, that's the whole point, the boundaries" | A boundary is a crate the compiler enforces, not a module policed by a slow scan. | memory, backlog section 9 |
| about 21:10 | "you control the reviews and you are the lead ... accept or deny the review"; "you push back if review doesn't make sense"; "you both decide what you accept and why and you can log it. You are leads, don't chase after nonsense"; "always check all reviewer comments and validate by thinking it" | The Lead judges every finding: accept, deny with a reason, or fix the cause. Logged, not asked. | memory |
| about 21:05 | "how is the text damaged?"; "go fix the schema properly, use the same resilient way of writing time. Do you need a helper crate?" | Stored times that decide when something happens are whole numbers of milliseconds written by Rust. No new crate was needed. | backlog section 9 |
| about 20:50 | "then you can design that too ... and do things in parallel? ... let's think so we sequence this well"; "just keep track and don't forget and make sure it's in the updated plan" | Proof designed and built beside the pipes. | D29, backlog section 8 |
| about 20:45 | "yes, for v0 we can add the secret and session auth later as long as we don't mess up the design to have proof"; "just put in the hooks and systems in place. When creating a session it should call central to get a token. But we can have a stub" | The first message need not enforce session proof. The places for it exist from the start. | D29 |
| about 19:40 | "the hub is a wall of text I cannot read"; "you'll make a consolidated work log that's easy to understand" | Short pages, pictures, one work log. | `../../worklog-2026-11-23.html` |
| about 19:35 | "what is the path to getting some feature done and tested with full central and machine, in staging, with sign-in and messages?" | The first message between two Macs on staging is the first target. | hub, section "path" |
| about 18:10 | "I would advise using the word external bots. We will have Switchboard bots too (built on the pi harness on Durable Objects, later)"; "for example an external bot is some integration with a webhook, probably like a Grok bot" | "External bot" for gateway agents; Switchboard bots later; the first external bot is a webhook integration. | `../../workspace-design.html` |
| about 18:00 | "workspaces can be allowed to collaborate with each other. External bots can be allowed to collaborate with workspaces, yes?" | Both are his October rules (U8, U7). | `../../workspace-design.html` |
| about 17:40 | on the engine page: at most four batches in a row; a request is answered before any due batch | Engine decisions. | D24, D25 |
| about 17:15 | "both you leads should do decisions and show me your work and make sure I know what's going on, good design"; "make sure that progress is known to me" | Leads decide and show their work. | D23 |
| morning | no second factor to answer an approval; nobody answers for a workspace they do not belong to; approvals end nothing; a second notice is fine; a person reaches the engine screens through sign-in; a session belongs to exactly one workspace; remove the 30-second spacing | Recorded as D16 to D22. Note: "reaches the engine screens through sign-in" (D20) is now changed by D30. | D16 to D22 |

D30 replaces two choices recorded as his from 6 and 8 November in sign-in's design pages (the proof carries the intent of each request; the sign-in server signs each admin request). He was told. The rule "the browser holds no token or key" (8 November) is kept.

## 3. What he found wrong, in his words, and the fact behind each

| His words | The fact |
| --- | --- |
| "why is it heavy?" | Each change went through build, review, correction, second correction, observation on two hosts and hosted checks: four to five hours. Tonight's four central changes were 61 to 145 files each. |
| "why is deleting 113 files?" | Erasing approvals at 60 days touched 113 files because the Lead's rule was "hidden at exactly 60 days even if cleanup has not run", which reached every place that reads an approval. |
| "how many messages actually cross? I don't understand why there are so many going to sign-in" | Thirteen typed calls from sign-in to central; three are needed for the first message. |
| "what other stupid things are you doing?" | See section 5. |
| "it's not even the whole thing?" | The first message is one piece. Central is mostly built; the Mac is not connected to it. |
| "you have made so little progress" | Central built depth (approvals, erasure, engine, workspaces) before anything was connected; the Mac hardened parts before joining them. |
| "I have no idea what you are talking about" (several times) | The Leads wrote for each other, not for him: jargon, long pages, tables of internal names. |

## 4. The system he wants, as far as he said it today

1. Sign-in only logs people in and hands out tokens.
2. A browser, the command line and a Mac all reach central the same way: a websocket.
3. Central defines its operations in Rust, checked by the compiler. No TypeScript generated for every request.
4. Approvals live in central because an approval can be answered from any client (his decision of 19 November).
5. Boundaries are crates.
6. Stored times are written one resilient way.
7. One thin real path first (to the Mac Lead): the Router starts the link once when enrolled, then enroll, send, keep, notice. Hardening comes behind it.
8. Deliverables are things that work and can be watched, not small pieces split by who builds them (to the Mac Lead).

## 5. What the Leads over-built, as told to him

1. Two ways into central: machines by websocket, people by relayed web requests.
2. Two kinds of call on the Mac's link: "requests" for messages, "typed calls" for sessions and approvals. The Mac can make only the first.
3. Depth before connection.
4. Strict rules that multiply code (to-the-millisecond erasure; replay returning identical bytes; a typed case for every refusal).
5. 145 files to remove a 30-second wait.
6. Bookkeeping on connections (per-socket lists; a frame announcing what a Mac can take).
7. Heavy process on every change regardless of risk; contracts between Leads with many amendments.
8. Paperwork: typed records, pages kept in step by hand.
9. Times stored as text in two tables.
10. A slow scan for module cycles in place of crate boundaries.

Kept as his and worth their cost: two hosts (native and Cloudflare), a typed wire in Rust, compile-checked SQL, session secrets.

## 6. Decisions the central Lead made today that he can overrule

| Decision | Cost |
| --- | --- |
| The organization's owner counts as a member of every workspace for answering approvals (D28) | The owner is the one exception to workspace isolation |
| A pair of workspaces is one direction; a reply to an allowed message may always go back | Two grants for a two-way pair |
| On Cloudflare a heartbeat is answered by the platform without waking central | A lapsed link is closed at its next real frame |
| The 60-day number is declared at central and on the Mac separately, held equal by a test | Not one shared constant |
| A start names its project together with its workspace; the workspace's own store confirms it | One extra read at each session start |
| The command line uses the same websocket as the browser | None found |
| A person's connection is checked on each call, with no timer | An idle expired connection closes at its next call |
| Pieces on the path merge on the Lead's own read and green checks; review after | A defect a review would catch can merge |

## 7. Open with him

1. The way forward itself: is this folder, then design per deliverable, the way he wants it; how many deliverables are designed in full before building resumes.
2. Whether the five Mac pieces that are built and handed back are merged while the writing happens (the Mac Lead's suggestion) or held.
3. His first sign-in on staging (Google, then "Create organization").
4. What workspace a session has when the Router did not start it. Blocks only workspace pairs.
5. Which kinds of agent his October rule "a member of at most one workspace, when the admin picks" covers. His last words: "yes external bots, or Switchboard bots, or our Router sessions."
6. Whether the contract file between sign-in and central is deleted outright or shrunk to the three calls that stay sign-in's (the Sign-in Lead proposed shrinking).
7. Three Claude sessions running since 19 November in the worktree of pull request 301 that no Lead claims.

## 8. What the central Lead got wrong today

1. Told him main's 30-second batching differed from his rules and had a unit remove part of it; it was his own design.
2. Asked him workspace questions his October and November designs already answer.
3. Showed as open a decision he closed on 26 October, then "decided" it.
4. Decided an outside session is a collaborator; his design says a session is always a member.
5. Merged a pull request after giving the merge slot to the Mac Lead.
6. Did not require whole test suites for a change without a migration; its first push failed six checks.
7. Let the hub become a wall of text.
8. Said session start through central was not on the path, describing a stand-in his rules forbid.
9. Accepted every review finding, including ones that need a hand-damaged database, through two correction rounds.
10. Gave "292 million years" for a clock limit that is 11 April 2262.
11. Told him a research task "was not started" when the command he stopped had already sent it.
12. Built the person side as thirteen typed relayed operations with the other Leads, where he asked for sign-in to authenticate.
