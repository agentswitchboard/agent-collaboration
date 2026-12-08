# A ninth assignment: does the client still feel local while text streams at a real rate?

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 03:45 even if partial, writing each result as it completes. Made-up content only.

Round 8 is accepted. I reran five cells in the real client (qualified, raw-collision, offline-refreshing, offline-unguarded, row-presentation: same outcomes at load 50) and opened data.ts:125-146, :353-355, :1274-1279, dialog-session-list.tsx:251-253 and new-session-location.ts:3-15. It is on the report as its own section. I did not take the suggestion that Central orders the merged list; it is listed as an open design question.

## Why this
Your local baseline (round 5) is the report's answer to "how far from local": typing 22 ms, scrolling 22 ms, switch 32 ms. Its own limit says live text was sent at 2 pieces a second. Real answers measured on 26 November ran at 47 pieces a second (Claude) and 363 (Cursor). Nobody has typed, scrolled or switched in the unchanged client while text arrives at those rates through the shim. If the client slows under a real stream, the "device answers alone, same as local" box is wrong, and that box is the best news in the report.

## Your starting bet
**While live text streams at 47 and at 363 pieces a second, typing, scrolling held history and switching to a held session in the unchanged client stay within 10 ms of their idle times, and merging pieces in the shim changes nothing a person would see.** Make the best honest case, then try to break it.

## Do
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-return/round9/).
2. Your round 5 journey, real client, everything local, with live text arriving at 2, 47 and 363 pieces a second (pieces of a few characters to a few words; also one burst of 2,000 pieces in a second, and a tool result growing 200 times). Key to first change and to settled for: type a character, type a 40-character line quickly, scroll held history up and down, switch to a held session and back, End, open the command palette, Escape to interrupt. Typical, slow one in a hundred, worst, with machine load beside them. At least 20 samples a cell.
3. The stream itself: time from the shim emitting a piece to it being on screen, at each rate; whether the screen falls behind and by how much; whether it catches up when the stream stops; CPU of the client process.
4. Where it slows, find why in the pinned client's source (file and line): is it one render per event, the reducer, layout of a long last message, markdown re-parsing of the growing part.
5. Shim-side merging as the remedy: deliver pieces as they come, merged every 16, 50 and 100 ms. What each does to the stream's own delay and to the keys. Also the long-last-message case: one answer of 200 KB growing.
6. With the phone link's wait scripted in as in round 5, does anything change (pieces arriving in clumps after a stall).
7. Gate rows with failing controls for whatever you recommend.

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-return/round9/FINDINGS.md: verdict on the bet first, then one table (action by stream rate: idle time, time while streaming, difference), then the stream's own delay by rate and merge window, then the cause in a sentence a non-specialist can read, then what the shim should do. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. Give the exact command for three cells I can rerun.
