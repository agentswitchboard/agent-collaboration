# A seventh assignment: Home on a long session, honestly

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 04:00 even if partial.

Round 6 is accepted. I reran nine of your cells in the real client (stock PageUp, prefetch, End stock and guarded, three held switches, Enter and Escape unguarded and guarded): same outcomes, and I opened index.tsx:465-478 and :932-938. It is on the report: the switch gap closes with a held window; the PageUp gap is the client's own half-screen movement, and I took your advice not to force a repaint.

## Why this
One gap in your round 5 table is left, and it is the largest: Home (jump to the first message) on a session the device does not hold took 5.9 s on a good link and 35 s on the phone link, against 37 ms locally. I told the owner I would build an honest "still loading" for it rather than promise an instant jump, because instant means holding whole sessions. Nobody has shown what the unchanged client actually does during those 35 seconds, or whether a plugin can make them honest and escapable.

## Your starting bet
**With the client unchanged, Home can be made honest and harmless on a slow link: the person sees at once that the start is being fetched and how far it has got, live text keeps arriving, any other key (End, PageDown, a switch, typing and sending) works immediately and cancels the fetch cleanly, and arriving at the first message does not jump or flash.** Make the best honest case, then try to break it.

## Do
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-return/round7/).
2. Source first: what the pinned client does on Home (file and line): how many reads it issues, whether it folds every page before painting, what it holds in memory, what cancels it, and what a plugin can observe of it.
3. In the real client, a made-up session of 2,000 short messages and one of 400 with a few large items, on the good and phone treatments: press Home. Record what is on screen every 250 ms until the first message shows; whether the view moves or freezes meanwhile; whether live text still arrives at the bottom of what is held and is kept in order; memory at the end.
4. During the wait, in separate runs: End; PageDown; switch session and back; type and send a prompt; press Home again. For each: does it act at once, is the fetch cancelled or does it keep consuming the link, does the late result move the view (the End fault from earlier rounds), is anything lost.
5. Honest progress: with a plugin and the shim only, show "fetching the start: N of M" (the shim knows M from the session's saved count), measured from the key to the label and its accuracy at each sample. Then two alternatives a person might prefer, each tried: jump at once to the first message alone (fetch only the oldest page, show it, fill the middle on demand) if the client can show a gap honestly; and "go to start" as a plugin command that asks first when the session is long.
6. What it costs the link: bytes fetched for a Home the person abandons after 2 s, with and without cancellation.
7. Gate rows with failing controls for whatever works.

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-return/round7/FINDINGS.md: verdict on the bet first, then one table (what the person does during the wait, what happens, anything lost or untrue), then the three ways of offering Home with what each costs, then what cannot be done unchanged. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. Give the exact command for three cells I can rerun.
