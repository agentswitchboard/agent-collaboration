# Lead check: which misses come from the link (hold-back Sol, round 7)

Checked 2026-12-05 01:15 by the M3/M4 Lead. The Sol's findings are in FINDINGS.md, every row in TABLES.md. Its links into `results/` and `code/` point at the working folder `tmp/2026-12-04-experiments/sol-holdback/round7/` (1,560 journey files and 1,308 isolated-run files, not copied here).

## What I did myself

1. **Reran the three named cells** with the Sol's binary (`bin/compose-seven`): quinn Cubic phone seed 29 (full journey), the isolated continuation at the saved loss position, and quinn Cubic worse phone seed 29 with loss off. The state and trace files and the isolated row came out byte-identical to the recorded ones. Machine load 5.7 at the time; the clock is injected, so load does not enter.
2. **Recomputed the whole score table with my own script** (`lead-score.py`, reading every journey's step file and receipt, 13 variants by 2 links by 12 journeys). All 26 rows agree with the Sol's table, including the first-miss breakdown. The ones the conclusions rest on:

| Variant | Link | Every target | Cold open | Three pages | Continue page | Switch |
|---|---|---|---|---|---|---|
| as round 6 | phone | 7 of 12 | 12 | 9 | 7 | 9 |
| as round 6 | worse phone | 0 of 12 | 7 | 2 | 2 | 3 |
| same rate and delay, random loss off | phone | 12 of 12 | 12 | 12 | 12 | 12 |
| same rate and delay, random loss off | worse phone | 12 of 12 | 12 | 12 | 12 | 12 |
| new view sent in order on the live stream | phone | 7 of 12 | 12 | 9 | 7 | 12 |
| new view sent in order on the live stream | worse phone | 1 of 12 | 7 | 2 | 2 | 8 |
| larger first flight | phone | 5 of 12 | 12 | 11 | 8 | 8 |
| no extra test traffic | phone | 8 of 12 | 12 | 12 | 9 | 9 |

3. **Checked every first miss against its isolated transfer**, opening each isolated run's file rather than the table cell (17 first misses: 5 phone, 12 worse phone).

| Link | First misses | The same bytes alone, on the same link and loss position, also missed | Alone they fit |
|---|---|---|---|
| phone | 5 | 0 | 5 (the composed journey had waited 5.7 to 8.0 times the isolated time) |
| worse phone | 12 | 4 (all four are the cold open at loss seed 29: 4.40 s alone against a 4 s deadline, for every library and controller) | 8 (waited 1.4 to 17 times the isolated time; 7 of the 8 over 1.5 times) |

## What I accept

- On the worse phone link, four of the twelve first failures are the link's: nothing we send differently opens that session inside 4 s at that loss seed. The other eight, and all five on the phone link, are ours: the same bytes alone would have arrived in time.
- With random loss off and the same rate and delay, every journey meets every target on both links (24 of 24). So no target is out of reach of the worse link's speed alone; what fails is how the pieces respond when packets are lost.
- Sending the new session's checked view in order on the stream already open, and starting live text from that point, fixes the switch on the phone link (9 to 12 of 12) and most of it on the worse one (3 to 8 of 12).
- No other single change tried moves the whole-journey score by more than one or two, and two make something else worse (a larger first flight: 7 to 5 of 12; giving the first window the whole allowance: switch 3 to 0 of 12 on the worse link).

## Limits I am keeping

- "The link's fault" rests on **one loss seed** (29) shared by four journeys. It shows the kind exists, not how often.
- The isolated reference is the **fastest of four controllers**, which is generous to the link.
- The isolated run restarts the loss pattern at the saved position; different packet schedules meet different losses. One case shows it: at seed 83 the isolated quinn open takes 4.745 s while the composed quinn journeys opened inside 4 s.
- Simulated links, devices and machine on an injected clock; no real client; three seeds a cell.
- The per-link targets in the Sol's findings are its **proposal** (INFERRED). They are not decided, and what counts as "works" on a bad link is the owner's (decision 6).
- Two quiche runs ended in adapter errors (kept as errors, not replaced).
