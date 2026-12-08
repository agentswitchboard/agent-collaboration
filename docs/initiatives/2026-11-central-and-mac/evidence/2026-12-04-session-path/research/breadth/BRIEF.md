# Context brief: making a remote agent session feel local (4 December 2026)

Written by the Lead (claude-local session b6c5a046) for the challenger and for every research helper. Read all of it before doing anything.

## What the owner wants, in his words (typos fixed)

- "I want updates that feel like Rex, even remote Rex. We should feel like it is Claude Code with the local computer as much as possible. The latency should be fast; we are using QUIC for UDP and resilience and fast latency."
- "Can you actually move away and understand my needs and work on the problem from the client and Router side to find the best transport, cache, storage, even algorithms like differential dataflow if it helps? Do we need some query system? Are we converting in the shim? We control everything, from shim to gateway via QUIC to daemon to whatever session, Router, storage system we want (the Router is the boundary)."
- "Expect terrible connections like on phones."
- "When something connects or reconnects, how do we prioritize? We would want to prioritize either terminals or sessions that have the view as priority. I think I did a bad version of this in Agent Studio for demand lanes. I think Rex does that very well."
- "Can you not do optimistic loading with pages?" "This is with demand intent."
- "I also told you to look into dataflow and delta, which OpenCode already does with delta syncs, or Lamport clocks can be used for syncs if we want to keep order or know ordering, but may need investigation."
- "Look up how Rex does it, how OpenCode does it, and let's figure out a better system. I'm open to different alternatives."
- "I want to be able to use the tool in the complex IDE on any device and talk to machines that are many-to-many with central, and have the machines work with agents easily and quickly. You know, have a great user experience."
- "This transport is important and challenging so let's work hard."
- "You do not stop till you've done an exhaustive breadth-first search and prepared a full report for me." "Help me understand the paths we can take and tradeoffs." "Then the promising candidates need to be worked with. Create a board and work on it together. Keep a show-me-your-work log."

## The system, in the agreed words

- Client side: OpenCode's TUI client (unchanged, vendored), a shim next to it, and a gateway. The shim is not an OpenCode server; it speaks what OpenCode's client expects, locally.
- Machine side: a daemon and the Router. The Router is the only place a session is saved ("the router writes"; SQLite is settled). Agents (Claude, Codex, Cursor, Antigravity) run on machines behind the Router.
- Between them: one QUIC connection, any number of streams, and datagrams. "No, not iroh." The handshake is not to be designed here.
- Central: a service that many clients and many machines reach; clients and machines are many-to-many through it.
- Terminals reached over the same daemon and gateway come later, as a separate stream.
- Words: "saved" means on disk at the Router; in memory is "held"; say "deltas", "streams" and "resilient datagrams".

## What is fixed, and what is open

Fixed by the owner: QUIC; the shim sits next to OpenCode's client; the Router writes; SQLite; a dropped link must be designed for and shown through OpenCode plugins or extensions; one writer per session.
Open: everything else. In particular what a position is, what crosses the link, how history loads, how live text travels, what goes first, how many clients and machines meet through Central, and what the Router stores and serves.

## Where things are (read these, do not ask for them)

- The design page so far: `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-daemon-gateway-tui/session-path.html`
- The research ledger of 4 December (queries, quotes, anchors, null results): `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/practices-research/2026-12-04-demand-and-deltas/research-ledger.md`
- Saved evidence and experiments (reports, raw tables, code): `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/evidence/2026-12-04-session-path/` (start with `README.md`; `research/mechanisms/REPORT.md` covers mosh, Rex, Zero, Replicache, Electric; `research/priority/` covers Agent Studio's demand lanes, Rex and viewport-driven delivery; `experiments/priority/` holds the scheduler measurements).
- OpenCode's source: `/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/` (core/src/bus.ts, schema/src/session-event.ts, client/src/solid/data.ts, server/src/handlers/).
- Our shim today: `/Users/shravansunder/code/projects/agentswitchboard-tui/apps/agentswitchboard-tui/open-code-shim.ts` and `open-code-stream.ts`.
- Rex's complete documentation as one file (public, downloaded 4 December): `sources/rex-llms-full.txt` beside this brief.

## What has been measured (synthetic content, one busy machine, a relay that imitates a link)

- Phone-grade link: 300 ms round trip with jitter, about 5% loss in bursts, 256 KiB/s. Live text as a datagram every 20 ms under BBR: 176 ms typical, 208 ms at the worst 1 in 100. On one ordered stream alone: 341 and 825 ms.
- QUIC's default congestion control (Cubic) collapses on that link: catch-up 5.5 s after an outage against 0.87 s with BBR.
- One scheduler on the machine as the only writer, holding back what it hands to QUIC, kept the viewed session's live text at 199/418 ms with five other sessions catching up; handing everything to QUIC at once gave 2.1 s/6.5 s. QUIC's own stream priorities fixed catch-up but not live text.
- A page of 20 messages (20 to 100 KB) crosses the phone-grade link in 0.4 to 1.0 s under BBR.
- A hand-kept structure beat general incremental-view engines on our two views.

## How the Lead failed on 4 December (the challenger should use this)

1. The owner named concepts three times (differential deltas, demand, optimistic paging). Each time the Lead turned the concept into a narrower question it could measure (which library is faster; pick cache size A, B or C) and the owner had to explain the concept himself.
2. The research had already recorded the relevant facts (TanStack DB's on-demand and progressive modes, the owner's own lane names) and the Lead did not connect them.
3. The Lead benchmarked incremental engines as libraries when the owner had asked "would something like this help? Or the concepts?"
4. The Lead worked from helpers' summaries of Rex instead of reading Rex's documents, and only read OpenCode's event log source after the owner pointed at it.
5. The Lead stated things it had not checked: that stock OpenCode runs client and server on one computer (its source says a server may be on another machine), and that OpenCode's log could be leaned on for replay (a stock server keeps no past events).
6. The Lead misread an owner sentence and searched for a link between Rex and OpenCode that does not exist.
7. The Lead answered in fragments and ended most messages by handing a question back to the owner.
8. Until this evening the Lead had treated the problem as one client and one machine. The owner's need is any device, many clients and many machines through Central.
9. Before today's reset the Lead kept defending an earlier design of its own instead of starting from the owner's need.

## The Lead's current proposal (a hypothesis to attack, not a decision)

A stored log per session for the record, read from a position, ending in a "complete up to here" mark; state sync for the live edge (newest text as a difference from what the receiver confirmed, in datagrams); demand from the view (in view, nearby, speculative) served by one scheduler on the machine. Three changes taken from research: positions as writer epoch plus count; every answer names the last event it includes (Rex's rule); live text as a difference from the confirmed position. Not yet thought through: many clients on one session, many machines, and what Central carries.

## Rules for everyone working from this brief

- Evidence, not intuition. Label every claim: OBSERVED (you read the line or ran it), SOURCE (a document says so; quote it and give the URL), INFERRED (yours), UNRESOLVED. Record null results with the exact query.
- Web and documentation queries must contain only public product, library and concept names. No names, paths, session content or project names from this machine.
- No secrets anywhere. No session content in notes; numbers and synthetic text only.
- Write only under `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/practices-research/2026-12-04-breadth/`. Do not edit docs/, product code or configuration. Do not commit, push or delete.
- Plain English. No internal labels the owner would not know.
