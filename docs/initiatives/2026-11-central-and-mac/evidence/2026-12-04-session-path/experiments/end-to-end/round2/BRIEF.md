# An eleventh assignment: close the three gaps the joined run found

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 04:00 even if partial, writing each result as it completes. Made-up content only.

Round 10 is accepted. I reran the whole journey twice with your binaries, once with no added delay and once on the phone link with seed 29 and the full watch. Mine against yours on the phone link: open 1,735 ms (1,691), live text 204 ms typical (201), interrupt confirmed 1,201 ms (1,059), "waiting" at 1,023 ms (1,057), "no response" at 5,015 ms (5,090), current again 2,923 ms after the link returned (3,058), held switches 58 and 37 ms. I read the labels and the kept draft off my own run's screens. It is on the report as its own section, with the three joins.

## Why this
Your run is the first time the owner can be told what a person would see through the real client and a real connection. Three steps were two to three times slower than the parts predicted: opening (1.7 s for 0.5), an interrupt confirmed (1.1 to 1.2 s for 0.4), and coming back after a cut (about 3 s for 1.1). Your reading is that a 38 KB page takes several flights at a new connection's starting send allowance and through loss, but that is inferred. The owner's bar is that this feels local on a phone. Opening a session and coming back from a dead spot are the two moments a person on a phone meets most.

## Your starting bet
**Each of the three gaps has one dominant cause that can be shown by changing one thing, and with those three changes the joined run's open, interrupt and return on the phone link come within 1.5 times the original predictions, in at least 8 of 10 loss seeds.** Make the best honest case, then try to break it.

## Do
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-client/round11/).
2. Ten loss seeds on the phone link for the baseline first, so the three gaps stop resting on one seed. Typical, slow one in ten, worst.
3. Open: split the wait into its parts from your own records (handshake, request up, each flight of the page, the client's read and paint). Then one change at a time: a first window small enough for one flight (the hold-back Sol's rounds used 256 bytes to 4 KB) with the rest following; a held view shown first, labelled, as in the return Sol's round 6; the library's starting send allowance raised; the page request sent with the connection's first flight if the library allows it.
4. Interrupt: the reply and the terminal fact travel on separate streams and the shim waits for both plus the client's observation. Which of those is the 0.6 s? Change one at a time: show "interrupt sent" at once and confirm later; send the terminal fact on the reply's stream; repeat the small reply (the transport Sol's urgent-repeat result).
5. Return after the cut: 1.3 s to the first proof and 1.7 s for the 39 KB reconciliation page. Change one at a time: ask only for what changed since the place the device holds instead of the whole tail; a probe the moment the device's network reports up; skip the reconciliation page when the proof shows nothing changed.
6. All chosen changes together, ten seeds, the same journey, beside the baseline. The guards stay on: exact tail at the end, draft kept, Enter held while stale, no label lying.
7. Anything that got worse because of a change.

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-client/round11/FINDINGS.md: verdict on the bet first, then one table (step: predicted, baseline over ten seeds, after, and the single change that did most), then each cause in a sentence a non-specialist can read, then what is left. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. Give the exact command for the shortest run I can repeat on the phone link.
