# A ninth assignment: close the two limits you found, and the three cases you left out

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 04:00 even if partial.

Round 8 is accepted. I reran the data gate on the pin (32 of 32) and three real-client cells (retry, draft-gap, unknown-not-done at 52 columns): same outcomes, delays within a few milliseconds of yours, and in my draft-gap run the first draft was lost from the box exactly as you reported. It is on the report with the two limits stated plainly.

## Why this
The owner's bar is that this feels like the tool on the local computer. Losing something a person typed is the kind of thing that breaks that, even once. And your own "unresolved" list names three cases a real shim will hit on day one.

## Your starting bet
**With the client unchanged, no path loses a draft: every way of submitting can either be held before the client empties the box, or the lost text can be put back without the person noticing; and the labels stay true across a shim restart, at startup, and when an action label and a link label are both due.** Make the best honest case, then try to break it.

## Do
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-client/round9/).
2. List every way a prompt can be submitted in the pinned client (keys, configured bindings, the command, the queue path, a paste that submits, anything a plugin or the palette can trigger), with file and line. For each: can a plugin hold it before the box is emptied, using only what the plugin interface offers?
3. For the paths that cannot be held: can the text be put back? The client appends the submit to its prompt history before the refusal. Try, in the real client: the plugin restoring the box from what it saw; the shim returning the text in its refusal and the plugin placing it; leaving the second draft and offering the first with one key. Show exactly what the person sees in each and whether anything is lost when they have typed again.
4. A shim restart while a label is up: the plugin's status comes from events; what does it show from the moment the shim dies to the moment it is back, and is it true throughout? Design the smallest replay or re-ask that makes it true, and run it.
5. Startup into a stale view: the client opens with a held view and no link (your reopen round did the label; now with the status plugin from round 8: is Enter held from the first frame, before any event has arrived?).
6. Two labels due at once: an action of unknown outcome while the link goes from slow to no response and back. What is shown, in what order, in a 52-column pane; does either hide the other; does clearing one clear the other by mistake.
7. Gate rows with failing controls for whatever works; run the gate on the pin and on the newest upstream.

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-client/round9/FINDINGS.md: verdict on the bet first, then one table (way of submitting, held before the box empties, text recoverable, public or internal), then the three cases, then what still cannot be done unchanged and the one upstream change that would fix it. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. Give the exact command for three cells I can rerun.
