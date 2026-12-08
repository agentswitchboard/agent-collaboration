# Lead check: return Sol round 5 (what local feels like, in numbers)

Written 2026-12-05 00:14 EST by the Lead. The Sol's report is [FINDINGS.md](FINDINGS.md); its driver and runs stay in `tmp/2026-12-04-experiments/sol-return/round5/`.

## What this test is, and is not

The LOCAL column is a real measurement: the unchanged pinned client, a 400-message made-up session, everything on one computer, keys sent and the pane watched. The two REMOTE columns are the same client and journey with a delay added at the feed for each step, equal to what the night's simulations gave for that step. So the remote columns restate earlier numbers inside the real client; they are not a new measurement of a link. What they add is which steps the delay reaches at all.

## What I reran myself

`bun .../round5/journey.ts local` twice and `... phone` once (load 41 to 51, far busier than the Sol's 10 to 22). Settled time in ms:

| Step | The Sol, local (median of 3) | Mine, local (two runs) | The Sol, phone | Mine, phone |
| --- | --- | --- | --- | --- |
| Type a character | 22 | 24, 34 | 24 | 23 |
| Send a prompt, confirmed | 73 | 78, 129 | 378 | 379 |
| Interrupt, confirmed | 65 | 71, 79 | 473 | 472 |
| Scroll one screen of held history | 20 to 22 | 9 to 33 | 21 to 22 | 22 to 23 |
| Home | 37 | 30, 36 | 34,701 | 34,756 |
| End | 68 | 69, 73 | 69 | 91 |
| Switch to a session not held | 32 | 56, 48 | 2,531 | 2,554 |
| Switch back to a held one | 32 | 43, 47 | 33 | 73 |
| Answer a permission | 33 | 45, 52 | 349 | 382 |
| Start and open | 617 | 764, 742 | 1,376 | 1,436 |
| Reopen after a kill | 529 | 591, 683 | 601 | 651 |

Same picture; mine a little slower on the busier machine. In all three of my runs, as in all nine of the Sol's, the first PageUp into a page the device did not hold fetched the page and showed no new row (`first: null`).

## Not rerun

The good-link arm, the graceful quit controls, the scroll probe (second PageUp shows the fetched row in 8 to 9 ms), and the theme-wait comparison (536 ms against 1,499 ms).

## What it means

- Steps the device can answer alone cost the same on any link: typing, scrolling what is held, switching back, End, reopening.
- Steps that need the machine's word cost one trip more: live text, a prompt confirmed, an interrupt confirmed, a permission settled. The person's own keystroke still shows in about 30 ms.
- Steps that wait for bytes are the big gaps: opening cold, switching to a session not held, a page not held, and Home.
- Not shown: Claude Code itself as the local reference (this is OpenCode's client run locally); a real link; a phone.
