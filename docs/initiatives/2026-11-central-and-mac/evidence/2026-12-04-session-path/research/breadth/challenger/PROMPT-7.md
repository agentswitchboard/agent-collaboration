# Round 7: what have we not explored?

The owner has gone to bed with this instruction: work through the night "until you've done all work with your partnership with Sol and you guys have really explored all options." Three Sols are measuring three bets tonight. Your job is the fourth corner: find what none of us has named.

First, one rule that has cut off five Sol turns tonight: **call no MCP tool** (no deepwiki, no mcp__ anything). In this managed session a tool call that asks for approval ends your turn. Use the shell, curl for public pages and tarballs, and the cargo registry.

## Where things stand (read, do not trust my summary)
- The report, now with the library question drawn: /Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-daemon-gateway-tui/transport-paths.html (sections #library, #fence, #order).
- The owner's two research notes and my readings: /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/owner-research/ (quinn-priorities.md, quiche-quinn-demand.md, LEAD-READING.md, LEAD-READING-2.md). His words: "I think quiche looks better, and I think BBR v2 is interesting, we need to test."
- Tonight's three bets, each with its own Sol: quinn's native priorities with bounded sending are enough (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-priorities/, source audit in tables/source-audit.md); quiche through tokio-quiche is the better carrier (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-quiche/BRIEF.md); the congestion controller decides the feel and BBR v2 is worth a library (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-congestion/BRIEF.md).
- Decided by the owner and not to be reopened: sessions go direct between device and machine, Central only introduces and carries other messages; not iroh; the handshake is out of scope (he named Central, STUN, MoQ or a Cloudflare container as ways to do it); SQLite; only the Router writes a session; the client is unchanged with a shim beside it.

## Your starting bet
**The frame "quinn or quiche, which congestion controller" is too narrow. Something we have not named would do more for "feels local on a terrible phone link" than either choice.** Make the best honest case, then try to break it. If the frame survives, say so plainly: that is a result.

## Do
1. List every option in the space the three Sols are not covering, each with one line on what it would buy and one on what it would cost. Start from these and add your own; drop any that the decisions above rule out, saying which decision:
   - other Rust QUIC libraries (check their source for stream priorities, a priority change on waiting data, congestion controllers, datagrams, connection migration, and whether the device side can connect with them; do not assume what any of them has);
   - Media over QUIC as the carrier for sessions and not only for the handshake: tracks, groups, subscriber-driven priority and delivery timeouts map onto "session in view, latest wins, drop what is stale". Is there a Rust implementation fit to use, and what would our event log look like as tracks?
   - WebTransport or HTTP/3 with extensible priorities instead of raw QUIC (the "any device" wish may one day include a browser);
   - multipath QUIC or racing wifi and cellular for the session in view;
   - forward error correction or duplicate sending for the small urgent things (interrupt, the first bytes after a return);
   - acknowledgement frequency and other transport settings that change what a phone link feels like more than the algorithm does;
   - a separate connection per lane or per session in view, against one connection with priorities;
   - what a phone's operating system does to a UDP socket when the app is in the background, and whether any of this survives it.
2. For each survivor, say what the smallest experiment is that would tell us whether it beats tonight's candidates, and how long it would take a Sol. Rank them by what the person would feel.
3. Run the cheapest one or two yourself if they fit in an hour and need no timing-grade machine; otherwise leave them specified.
4. Attack my inference on the report (#library, "A thought that may dissolve the choice"): that one admission loop per connection, pulling from per-session queues in lane order, fits both libraries and keeps the library a reversible choice. Is that true at source, or does it paper over a real difference?
5. Say what is still missing before the owner could choose a library on evidence.

## Return
Write /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/practices-research/2026-12-04-breadth/challenger/ROUND-7.md: verdict on the bet first, then the ranked list, then the attack on my inference. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. Public names only in any web fetch. A short message to the Lead when it is written. Do not end your turn at a milestone.
