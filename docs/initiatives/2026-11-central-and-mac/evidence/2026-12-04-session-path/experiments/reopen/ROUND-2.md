# A second assignment: reopening after a kill, from the device's store, before any network

First, the rule that cut off five Sol turns tonight: **call no MCP tool** (no deepwiki, no mcp__ anything); a tool call that asks for approval ends your turn. Use the shell, the cargo registry and the vendored source. The owner is asleep and asked for work to run through the night: decide reversible things yourself, record them, and do not end your turn at a milestone.

## What changed since your findings
You showed that a small SQLite file on the device is decisive for the data after the app is killed, and that the unchanged client's own loaded rows and scroll place die with the app; whether it can restore a view from our cache was unproven. Tonight three things moved:
- The client Sol proved a fence around page reads that needs no client change, and then that the fence must only answer from the device's store: with the wait on the machine inside it, live text froze for the whole wait (3 s for a 3 s page); fetching into the store first held 11 ms. The report now says the device's store answers every read the client makes. Read /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-client/FOLLOWUP-FINDINGS.md and /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-client/round3/FINDINGS.md, and reuse its harness (slow-page-shim.ts, prepare-native.ts, run-native.sh; copy, do not edit).
- The challenger's round 7 (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/practices-research/2026-12-04-breadth/challenger/ROUND-7.md, row 1) ranks first, above the choice of QUIC library: show the view the device still holds at once, then fetch the smallest piece that makes it useful.
- The transport Sol showed that after a long outage one fresh connection is useful in 100 ms where quinn's old one stalls for 11 s, with three guards (attachment generation, action id, applied position).

## Your starting bet
**After the app is killed and reopened with no network at all, the unchanged client can paint a useful, truthful view of the session that was in view from the device's store alone, in well under a second, and can be brought to the same place the person left. When the network returns, the view becomes current without a flash, a jump or doubled text.** Make the best honest case, then try to break it.

## Do
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-return/round2/).
2. Native, real TUI, made-up content: populate a device store for a session (your SQLite file or the client Sol's store fixture; say which), kill the app, relaunch with the far side unreachable. What does the client request on launch, in order (list every request)? Can the shim answer all of them from the store? Time from launch to first useful paint. What is on screen: the newest window, the right session, the status of anything the person must act on?
3. The place: the client keeps no scroll position across a kill. Can the shim or our plugin put the person back (which session, how far up)? Try what the plugin interface allows (route, tabs) and say exactly what is and is not possible, with file and line.
4. Truthfulness: the held view may be behind. What must be marked or disabled so the person cannot act on stale state (answer a permission already settled, interrupt a turn that ended)? Use the client's own behaviours where they exist; say where our plugin has to speak.
5. The network returns: feed the missed changes through the fence. Exact-screen oracle before, during and after. No doubled text, no vanished row, no jump of the viewport if the person had scrolled. Then the harder case: the session was reverted or compacted while the app was dead, so the store's rows are not a prefix of the truth.
6. Three starting states kept apart: store warm and recent; store hours old; no store at all (first open on this device). What does the person see in each, and how long until useful?
7. Lateral: is there anything the device should write to its store at the moment the app goes to the background that would make the reopen better (the viewport's anchor row, the draft in the composer, the session in view)? What can our plugin see to write it?

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-return/round2/FINDINGS.md: verdict on the bet first, then what it changes in the design, then tables. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. A short message to the Lead when written.
