# Delivery sequence: central and Mac

Central Lead, 22 November 2026, about 22:40 EST. Owner: "sequence the work properly, there's a lot of things to fix and finish". This replaces section 1 of `2026-11-22-central-sequence-and-backlog.md`. Built from the inventory of the link branches against the owner's design (`collab-improvements` worktree, `tmp/2026-11-19-unravel/pr307-inventory.md`, 26 rows).

Who designs what, by the owner's split of 20 November ("you design the seams"): the Mac's interior is the Mac Lead's to design and build; central's is the Central Lead's; sign-in's is the Sign-in Lead's; the wire between a Mac and central is the Central Lead's, reviewed by the Mac Lead. Each phase is one project on the board "Central and Mac: delivery"; each piece of work in it gets a thread.

## What the inventory says, in five lines

1. The Mac's outbox, inbox and machine identity exist on pull request 307, built against a wire that main has since changed twice (delivery now carries the time left and is answered by receipts; authority has typed closes). Its stores and flush logic are reusable; its driver and its Deliver and Ack handling are not.
2. Today's Mac driver speaks the current wire but stops at Welcome: no outbox, no inbox, no receipts, no typed-call dispatch yet. Today's enrollment client works against a scripted sign-in and is not composed with the driver in an ordinary Host.
3. Built nowhere: the hand-over of waiting messages to an agent at most once a minute (R18); the Mac's one core database with prefixed tables and the old storage deleted first (R24, R25, U15); a same-Mac send through central on the new path (R14).
4. Central's half of messages is on main and current. Central's typed calls are in pull request 367.
5. An ordinary Host on any branch has no token source wired, so no real Mac has ever connected.

## The order

| Phase | What is done when it ends | Mac Lead | Central Lead | Sign-in Lead | Waits on |
|---|---|---|---|---|---|
| 0. Land what is in review (tonight) | Session types, typed calls, the start-a-session contract on main; session service and approvals store reviewed | Read the holder-crate diff on 366 | Merge 368, 366, 367; session service correction; store | Pull request 13 | nothing |
| 1. A real Mac connects | A Router on a Mac enrolls, holds its credential under its machine id in its database, dials, is welcomed and registers its run, against staging central | K1 machine identity (port the table from 307); K4 ONE driver: today's as base, composed with the enrollment client in the Host | Staging central up on a pair; the frame size constant; strict decoding of the older frame families | Pull request 13 merged and deployed to staging; the link address in discovery | Turnstile hostnames (owner) |
| 2. One message between two Macs | An agent on Mac A sends; it waits in the outbox, leaves on the minute mark, central holds it, Mac B keeps it and receipts it, and B's agent receives it once; the sender gets one outcome entry | K2 outbox, flush, status, fifteen-minute endings (port stores and flush from 307, adapt to the current batch frame); K3 inbox custody and the receipt producer on the current wire; the hand-over to an agent once a minute (new) | Check central's half rule by rule against R5 to R20 and fix what differs | nothing | phase 1 |
| 3. Sessions through central | The session service is on main and the Mac half is built; terminal sessions are adopted at central for messaging (no approval, no authority). The first operator-started session is phase 4, because starting one is what the owner approves | The Mac half: reserve, bind, end; adoption | Session service on main; the adoption call | nothing | phase 1 |
| 4. One approval | The owner approves "start a session on this Mac" from a signed-in client and it starts; then an agent's permission request is answered by the owner | The held start; the holder at the harness boundary; Claude and Cursor callbacks | Store, person entry (list, read, decide), link calls wired in both hosts | Its half of the person entry | phases 2 and 3 |
| 5. Parent answers a delegate | A delegate's request reaches its parent, who answers or passes it on | The doors a session presents its secret at | Session decide and pass-on; the notice to the parent | nothing | phase 4 |
| (was 6) The old Mac storage goes FIRST | The owner's order (U15: "its delete first"). Already deleted on main: Mac wakes and timers, boards, message stores (pull requests 312, 313, 314). Still to delete: the old identity files (with phase 1's machine identity) and the session registry (before phase 3). Runs beside the port, before the new core database is wired into the Host | The deletions | nothing | nothing | now |

Messages come before approvals because both ride the same connection, and the inbox is how a notice reaches a parent.

## Rules for the sequence

- A phase ends with its journey observed by a Verifier on real processes, not on a fixture playing the other side.
- A seam's contract exists as compiling types before either side builds on it (the list is in the seam file, section 2a).
- Before anyone says something does not exist, the open pull requests and unmerged branches are searched for it.
- Nothing later than the current phase is started except its contract types.
