# A sixth assignment: close the two gaps your table found, without changing the client

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 04:00 even if partial.

Round 5 is accepted. I reran the local journey twice and the phone one once on a much busier machine (load 41 to 51): same picture as your table, and the first PageUp into a page not held showed nothing in all three of my runs too. It is on the report as three kinds of step: answered by the device, needs the machine's word, waits for bytes. I stated plainly that your remote columns are injected delays, not a new measurement of a link.

## Why this
Two things in your results can be attacked tonight. First, a behaviour of the unchanged client: the first PageUp into history the device does not hold fetches the page and paints nothing until another key. On a phone that reads as "nothing happened". Second, the largest everyday gap: switching to a session the device does not hold cost 0.9 s on a good link and 2.5 s on the phone link, against 32 ms when held. Your own suggestion was to keep a recent window per session on the device and show it first.

## Your starting bet
**Both can be closed with the client unchanged: a plugin or the shim can make the fetched page paint without a second key; and a small held window per session, shown first and then brought up to date, makes switching feel local (under 100 ms to a truthful view) without ever showing something wrong as current.** Make the best honest case, then try to break it.

## Do
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-return/round6/).
2. The missing paint. Find the cause in the pinned vendor source (file and line): why the fetched older page does not appear until another movement. Then try, in the real client, the least invasive fixes: the shim's reply shape or timing; an event the shim can emit after the page lands; a plugin action. For each: does the row appear without a key, how long after the fetch, does the view jump, does it survive the End fault found earlier. Say which are public interface and which lean on internals.
3. Held window on switch. With the shim's store holding the newest 20 rows (and separately 50 KB) of session B from an earlier visit: switch to B on the local, good and phone treatments. Measure time to first truthful paint and to current. Cases: B unchanged since held; B has 5 new messages; B has a turn running (live text flowing); B was reverted or compacted since; B's held copy is from before a Router restart. In each, capture what the person sees at each moment and whether anything untrue was shown as current, even for a frame.
4. What marks the held view as not yet current, and when it clears (tie to the label work from your reopen round). Does an action taken during that window (Enter on a draft, Escape) do the right thing or the wrong one?
5. Cost: bytes on the device per held session at 20 rows and at 50 KB, and what an eviction rule would need to know. Do not guess real session sizes; give the arithmetic per held session.
6. Add gate rows for whatever works, with failing controls.

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-return/round6/FINDINGS.md: verdict on the bet first, then two small tables (the paint fix: approach, appears without a key, delay, public or internal; the held switch: case, first truthful paint, current, anything untrue shown), then what it costs. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. Give the exact command for three cells I can rerun.
