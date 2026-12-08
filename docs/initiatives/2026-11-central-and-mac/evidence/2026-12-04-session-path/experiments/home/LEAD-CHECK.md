# Lead check: return Sol round 7 (Home on a long session)

Written 2026-12-05 01:01 EST by the Lead. The Sol's report is [FINDINGS.md](FINDINGS.md); driver and runs stay in `tmp/2026-12-04-experiments/sol-return/round7/`.

## What I reran myself (real unchanged client, load about 12, phone-link delay injected)

| Cell | My result | The Sol's |
| --- | --- | --- |
| Home on 2,000 short messages, with the progress label | the client's own "Loading session history…" on screen 24 ms after the key; the plugin's progress 28 ms; first message shown at 35.3 s; 10 reads, 205,204 bytes; live text visible in all 141 samples and exact at the end; the progress number disagreed with the true count in 2 of 141 samples | 9 / 14 ms; 35.5 s; 10 reads, 205,204 B; 142 of 142 |
| End two seconds into Home on the session with large items, the cancel passed on to the far side | End answered in 35 ms; the fetch stopped at 21,537 bytes and nothing more arrived; view stayed at the bottom; live text exact | 23 ms; 21,537 B |
| A separate read-only view of the start with an explicit gap (plugin) | key answered in 23 ms; the first 20 messages shown at 0.94 s, marked with a gap of 1,960; the next 20 at 0.93 s more | same shape |

Source I opened: `vendors/opencode/packages/tui/src/routes/session/index.tsx:979-990` (Home sets a marker and returns at once if one is already set, so a second Home is ignored; it carries an abort handle) and `:1580-1583` (the client shows "Loading session history…" while that marker is set).

## Not rerun

The good-link arms, PageDown, switch, type-and-send in both scroll settings, Home pressed twice, the "far side ignores the cancel" control (30.9 s and 413,641 bytes wasted), the confirmation command, memory figures.

## What it means

- The unchanged client is already honest about Home: it says it is loading at once, keeps the old view, and live text keeps arriving.
- What we add: a real progress count; and the cancel must reach the machine, or an abandoned Home keeps using the link.
- Typing does not cancel Home, and a second Home is ignored. Both are the client's own behaviour.
- The 35 s is the injected phone-link delay for fetching the whole session, not a new measurement.
