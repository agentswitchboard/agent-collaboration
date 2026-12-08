# A tenth assignment: the first end-to-end slice. The real client on one end, real QUIC over a bad link in the middle

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 04:00 even if partial, writing each result as it completes.

Round 9 is accepted. I reran the data gate on the pin (34 of 34) and three real-client cells (restore-offer, restart at 52 columns, overlap at 52 columns): same outcomes. It is on the report: one path can still empty the box, the text can be offered back, and it must not be put straight back.

## Why this
Every result tonight has the real client with a scripted far side, or real QUIC with a simulated device. Nothing has had both at once. The challenger keeps saying so and it is right: nobody has seen the real recovery and the real label together, and every "remote" number in the real client so far is an injected wait. The owner's bar is how it feels. One honest end-to-end run, however narrow, is worth more to him than another isolated piece.

## Your starting bet
**Joined end to end, the pieces behave as their separate tests predicted: what the person sees in the real client over a real QUIC connection on the phone-link emulation is within about 20% of the sum of the parts, and nothing new breaks at the joins.** Make the best honest case, then try to break it.

## Do
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-client/round10/): for each step below, the number you expect from the earlier separate results.
2. Build the narrowest real chain you can on this Mac, in your own folder: the unchanged pinned client and your plugin; your shim and store; a real QUIC connection (quinn is the reference; the transport Sols' adapters are in /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-transport/round7/src/ and /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-holdback/round6/code/src/, and a real-clock relay that imposes delay, rate and loss between two real endpoints is in /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-congestion/code/src/relay.rs and /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-priorities/round2/code/); and a small fixture machine on the far end that holds a made-up session and emits live text. A separate process per end if you can. Say exactly which parts are real and which are stand-ins. If a Rust-to-TypeScript bridge is the obstacle, a local socket between your shim and a small Rust sidecar that owns the QUIC connection is fine; say what that adds.
3. Run, on no added delay, the capped link and the phone link, real clock: open the session; watch 20 s of live text; send a prompt; interrupt; scroll up three screens; End; a ten-second cut of the link in the middle of live text, then its return; switch to a held second session and back.
4. For each step, measure in the real client what the person sees (key to first change, to settled), with the link's own figures beside it (bytes, round trips, what QUIC reported). Set each beside your prediction.
5. During the ten-second cut: which label shows and when, using the "something is owed, ask the machine directly" rule from /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-transport/round6/FINDINGS.md; whether Enter is held; what happens on return (does the view recover by itself, how long, anything untrue shown, draft kept).
6. Name every join that needed something no separate test had: a missing message, an ordering, a place where two pieces disagreed about who owns a number.
7. Machine load beside every timing. This Mac is busy; if timings are too noisy to compare, say so and report outcomes and orderings instead of milliseconds.

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-client/round10/FINDINGS.md: verdict on the bet first, then one table (step by link: predicted, seen, difference), then the joins that needed something new, then what is real and what is a stand-in. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. Give the exact command for the shortest end-to-end run I can repeat.
