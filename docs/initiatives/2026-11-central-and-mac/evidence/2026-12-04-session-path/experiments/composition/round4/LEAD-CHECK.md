# Lead check: removing our own share of the wait (hold-back Sol, round 8)

Checked 2026-12-05 01:49 by the M3/M4 Lead. Findings in FINDINGS.md, every row in TABLES.md and ADDITIONAL-PHASES.md. Links into `results/` and `code/` point at the working folder `tmp/2026-12-04-experiments/sol-holdback/round8/`.

## What I did myself

1. **Reran the three named cells** (`bin/compose-eight`, injected clock). The two quinn cells came out byte-identical in their step, state and trace files. The quiche cell reproduced its outcome (three pages delivered, in 4.6 s in mine against 4.8 s recorded; raw quiche runs vary slightly).
2. **Recomputed the fixed-deadline scores for five arms from every journey's step file and receipt** with my own script (48 journeys a link: four library and controller pairs by twelve loss seeds). All equal to the Sol's.

| Arm | Link | Every target | Open | Three pages | Continue page | Switch | Run errors |
|---|---|---|---|---|---|---|---|
| as before | phone | 26 of 48 | 48 | 38 | 26 | 33 | 0 |
| as before | worse phone | 0 of 48 | 42 | 18 | 14 | 3 | 1 |
| all three changes | phone | 27 of 48 | 47 | 47 | 38 | 45 | 1 |
| all three changes | worse phone | 4 of 48 | 41 | 23 | 17 | 32 | 0 |
| all three, minus the switch change | phone / worse | 27 / 0 | 48 / 42 | 48 / 23 | 37 / 16 | 28 / 4 | 0 |
| all three, minus the three-pages change | phone / worse | 26 / 8 | 48 / 42 | 38 / 17 | 32 / 12 | 46 / 36 | 0 |
| all three, minus the continue change | phone / worse | 28 / 5 | 48 / 41 | 48 / 21 | 28 / 12 | 46 / 31 | 0 |

## What I accept

- Each of the three changes fixes its own step: the switch (33 to 45 of 48 on the phone link, 3 to 32 on the worse one), three pages ahead on the phone link (38 to 47), and continuing a part-fetched page on the phone link (26 to 38).
- The whole-journey score barely moves on the phone link (26 to 27) and stays low on the worse one (0 to 4), and removing one change sometimes scores higher than having all three. Fixing an early step changes what the later steps meet.
- The bet lost: the journey is not within 1.5 times the same bytes alone.

## Not checked by me

- The ratios to the isolated transfers (4 of 48 and 0 of 48 within 1.5 times) and the isolated medians: these need the Sol's matching of each step to its isolated run.
- The traced causes (762,120 and 702,960 bytes of the test's own probe traffic queued ahead of the wanted page; quinn writing queued datagrams before stream data, which the Sol cites from quinn's source and I did not open).
- The additional-phase comparisons (Home, wake, migrated page).

## Limits

- Simulated links, devices and machine on an injected clock; no real client.
- The large queue of probe traffic belongs to this test's own offered load; its size says nothing about a product.
- Three runs ended in a raw quiche error and are counted as failures.
