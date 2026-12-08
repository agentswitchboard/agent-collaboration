# Lead check: record Sol round 4 (can saved-first be made free by sending early?)

Written 2026-12-05 00:53 EST by the Lead. The Sol's report is [FINDINGS.md](FINDINGS.md); drivers and raw output stay in `tmp/2026-12-04-experiments/record/` (`d28-prefetch/`, `out/d28-prefetch/`).

## What I reran myself (load about 42 to 46)

- `node d28-prefetch/test-staged-crash.ts <my folder>`: exit 0; all 32 kill receipts identical to the Sol's, and the non-crash controls and the live-rollback control equal too.
- `node d28-prefetch/measure-paired.ts <my folder>`: exit 0; 600 real SQLite saves each offered to nine delayed receivers. Added wait over shown-first, in ms, from my run:

| Link delay each way | Save, then send: typical / slow 1 in 100 | Send early, hold, release on notice: typical / slow 1 in 100 |
| --- | --- | --- |
| 0 | 0.07 / 172.2 | 0.07 / 172.2 |
| 25 ms | 0.00 / 171.3 | 0.00 / 171.3 |
| 150 ms | 0.00 / 172.1 | 0.00 / 172.1 |

  By kind of save, at 150 ms: ordinary 0.00 for both; small housekeeping backlog 2.55 and 2.56; large backlog 22.0 and 22.0; the injected 170 ms stall 172.1 and 172.1.

  The slow 1 in 100 here is the 170 ms stall the test injects on purpose in 2 of every 100 saves. It is not a measurement of how often saves are slow.

## Not rerun

The capped-link serializer model (a 185 KB finish arriving at 857 / 1,027 / 858 ms for shown-first / save-then-send / early hold), the 2 s stall timelines, the notice counts and buffer sizes.

## What it means

- Sending early does not make saved-first free. The "saved" notice can only leave after the save, and then has to make the trip, so the person waits the trip plus the save either way.
- It only helps when an item is so large that sending its bytes takes longer than the save.
- It adds a hazard: bytes held unseen must be thrown away when the connection changes or a number is reused, or a later valid notice releases the wrong bytes (the Sol's control released an unsaved permission that way).
- So the cost of saved-first is the save itself, added to whatever the link takes. Nothing clever on the wire removes it. A preview shown as pending is the only arrangement that puts something on screen sooner.
