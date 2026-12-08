# A seventh assignment: swap QUIC for TCP under a live session, and back

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 04:00 even if partial.

Round 6 is accepted. I ran your three sample cells (detector output identical) and recomputed the headline rows from the 6,048 raw cut rows (equal), and opened quinn's defaults. It is on the report: "waiting" and "no response yet" are sayable, "down" is not, and the direct question is what separates a busy agent from a dead link. The hourly rates are marked as yours.

One correction to round 5 that the challenger found and I confirmed: the native test there is a reconnect from TCP to TCP (kernel_test.rs:51). The report had said the session survives a change of carrier. It now says that was not run. This assignment is to run it.

## Why this
The owner's open decision is which networks must work. A TCP fallback is only an answer if a session that is live on QUIC can move to TCP when UDP stops, and back when it returns, without losing its place, duplicating an action or showing something wrong. Every piece has been shown separately. The swap itself has not.

## Your starting bet
**A live session moves from QUIC to TCP and back with the positions, the 64 KiB window, action ids and the attachment guard from earlier rounds unchanged, and the person sees one pause of about the reachability race plus one fresh view.** Make the best honest case, then try to break it.

## Do
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-transport/round7/).
2. Use real kernel TCP with TLS for the TCP side if you can run both carriers against one Router fixture on loopback through your relay (say what the relay can and cannot impose on TCP); otherwise the virtual stack from round 5, stating again what it is not.
3. One session, live text flowing, a history page part way through, on the capped and phone links. Cases: (a) UDP goes silent mid-page; (b) UDP goes silent with an interrupt sent and unanswered; (c) UDP goes silent with a late reply still in flight on the old connection; (d) UDP returns while on TCP: move back, or stay, and what decides; (e) UDP flaps every 3 s for 30 s; (f) UDP silent and TCP reachable but answering with the wrong identity; (g) both silent.
4. For each: time from the loss to fresh live text; whether the page resumes from the bytes already staged; the action's outcome and number of effects; what the two connections' budgets and the per-device window did during the overlap; anything shown that was untrue.
5. How the device decides: your round 6 says silence is not a diagnosis. So what starts the TCP attempt (the same "no response" evidence, a failed handshake, a known-blocked network remembered from last time), and what does a needless TCP attempt cost on a link that was only slow (tie this to the hold-back Sol's result that a one-second trigger fires on 71 of 100 slow-link cases: /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-holdback/round5/FINDINGS.md).
6. Controls: remove the attachment guard, the action-id lookup and the staged-prefix resume in turn; each should fail a named case.
7. What moving back to QUIC is worth: measure live text and an interrupt on TCP against QUIC after the return, so the owner can see whether "stay on TCP until the session ends" is good enough.

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-transport/round7/FINDINGS.md: verdict on the bet first, then one table (case, time to fresh text, page resumed, action effects, anything untrue shown), then the decision rule you would use and its cost. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. Give the exact command for three cells I can rerun in under a minute each.
