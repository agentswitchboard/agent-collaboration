# Lead check: transport Sol round 6 (when the device can say slow, or down)

Written 2026-12-05 00:26 EST by the Lead. The Sol's report is [FINDINGS.md](FINDINGS.md), full tables [tables/RECOMPUTED.md](tables/RECOMPUTED.md); code, binaries and raw rows stay in `tmp/2026-12-04-experiments/sol-transport/round6/`.

## What I did myself

1. Ran the three sample cells (`runbin/final cell ...`): the detector output of each is identical to the Sol's receipt (ten-second cut on quinn, phone link: "waiting" at +0.5 s, "no response" at +4.95 s; provider pause on quiche, worse link: "waiting" at +0.5 s, 17 answered echoes, no "down"; silent route with a second path: reached on the other route at +2.065 s).
2. Recomputed the headline rows from the 6,048 raw cut rows with my own script (busy, 48 trials per cell, lower median):

| Rule | Ten-second cut: "waiting" / "no response" | Recoverable 6.2 s fade | Agent paused 10 s, link fine |
| --- | --- | --- | --- |
| Library defaults | nothing / nothing (30.5 s on a 60 s cut, quinn only; quiche never) | nothing | nothing |
| Keep-alive at 0.5, 2 or 5 s with a 30 s limit | nothing / nothing (30.5 s on a 60 s cut) | nothing | nothing |
| 1 s keep-alive, 5 s limit | none / 5.45 s, 48 of 48 | "down" in 48 of 48 | no alarm |
| No progress while something is owed | 1.0 s / 5.0 s, 48 of 48 | "down" in 48 of 48 | **"down" in 48 of 48** |
| The same, plus a small direct question to the Router | 0.95 s / 5.08 s, 48 of 48 | "down" in 48 of 48 | **0 of 48** |

   All equal the Sol's table.
3. Opened quinn's defaults: `quinn-proto-0.11.19/src/config/transport.rs:376` (30 s idle limit) and `:392` (no keep-alive).

## Not recomputed by me

False alarms per hour, packets per hour and the radio wake-up proxy (576 one-hour cells); the Central-and-machine truth table (384 cells); the threshold sweep. Those are the Sol's.

## What it means

- A five-second timer can truthfully say "no response for five seconds". It cannot say "down": a fade that recovers at 6.2 s and a cut of 60 s gave the device the same observations up to that point, in every trial.
- The libraries' own timeouts are useless as a label (30 s, or never).
- Without a direct question to the Router, an agent that is simply thinking looks like a dead link.
- Asleep, dead and blocked machines looked identical from the phone in all 48 matched sets.
