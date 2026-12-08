# Lead check: the real client through real QUIC on a shaped link (client Sol, round 10)

Checked 2026-12-05 01:51 by the M3/M4 Lead. The Sol's findings are in FINDINGS.md; its links point at the working folder `tmp/2026-12-04-experiments/sol-client/round10/`. My two reruns' summaries and screens are in `lead-none-run/` and `lead-phone-run/`; the Sol's phone run is in `sol-phone-run/`.

## What I did myself

1. **Reran the whole journey twice** with the Sol's saved binaries: once with no added delay (short watch), once on the phone link with the loss-bearing seed 29 and the full 20 s watch. Both completed. Machine load 9 to 11.
2. **Read my own run's screens** for the labels and the draft.

| Step, phone link (300 ms round trip, 256 KiB/s, bursts of loss, seed 29) | The Sol's prediction | The Sol's run | My rerun |
|---|---|---|---|
| Open, request to readable transcript | 520 ms | 1,691 ms | 1,735 ms |
| Live text, typical delay over 20 s | 220 ms | 201 ms | 204 ms |
| Prompt on screen (the client's own optimistic paint) | 40 ms | 31 ms | 32 ms |
| Interrupt: first notice, then confirmed | 40 / 395 ms | 84 / 1,059 ms | 105 / 1,201 ms |
| Cut begins to "waiting" | 1,120 ms | 1,057 ms | 1,023 ms |
| Cut begins to "no response, stale view, read-only" | 5,350 ms | 5,090 ms | 5,015 ms |
| Link returns to a current view, no key pressed | 1,100 ms | 3,058 ms | 2,923 ms |
| Switch to a held second session / back | 95 / 95 ms | 76 / 42 ms | 58 / 37 ms |

No added delay, mine against the Sol's: open 70 ms (86), "waiting" at 1,004 ms (1,039), "no response" at 5,070 ms (5,051), current view 83 ms after the link returned (75).

Screens in my phone run, in order: "WAITING FOR SESSION | Input held"; "NO RESPONSE | STALE VIEW | Read-only"; the same with the draft typed and Enter pressed (draft still in the box); "RECOVERING VIEW | Read-only"; then no label and the draft still there; the draft still there after switching to the second session and back. The run's own check confirmed the transcript's tail matched the machine's exactly.

## What I accept

- The chain works joined up: the unchanged pinned client, our plugin and shim, a real QUIC connection between two processes, a third process shaping the link, and a test machine. Open, live text, a prompt, an interrupt, scrolling into history not held, End, a ten-second cut and its return, and two held switches all completed on all three links.
- During the cut the labels appeared when the separate tests said they would, Enter was held, and the view recovered by itself with the draft kept.
- The sum of the parts under-predicted three things on the phone link, by a factor of two to three: opening (1.7 s against 0.5), confirming an interrupt (1.1 to 1.2 s against 0.4) and returning to a current view after the cut (2.9 to 3.1 s against 1.1). The Sol's reading is that a 38 KB page takes several flights at the connection's starting send allowance and through loss; that is inferred, not isolated.
- Three joins needed something no separate test had (the Sol's, with source lines I did not open): the client needs a properly wrapped list of running sessions before it will show a turn as running or interruptible; a page that has arrived is not shown until the client's own read is invalidated and repeated; and the "waiting" clock must restart with each new turn.

## Limits

- One connection throughout: the cut is ten seconds of nothing on the same connection, not a new connection or a change of address.
- The machine is a test program with made-up text, one short token every 250 ms.
- Two local pipes join the pieces on each side, which add copies and scheduling a product would not have, or would have differently.
- One loss seed on the phone link in the headline row; a second seed (the Sol's) opened in 995 ms with no loss falling outside the cut.
- No Router, no Central, no phone, no real radio.
