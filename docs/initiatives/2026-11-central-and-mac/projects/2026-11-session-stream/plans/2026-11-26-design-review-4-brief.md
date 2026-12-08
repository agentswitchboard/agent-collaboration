# Review brief · the session stream, fourth version · the first deliverable only

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 26 November 2026, 16:42 EST.

Your third review (`../evidence/2026-11-26-design-review-3.md`) was accepted. This is a confirmation, not a new search of the whole set: the scope is **DEL-01 only**, and the question is whether your findings 4 to 9 and 11 are answered and whether a builder of DEL-01 would still have to invent an owner, an interface, a state or a failure rule. Read-only.

## What changed

| Your finding | In the fourth version |
| --- | --- |
| 1, 2, 3 · putting the past back into memory | **Removed.** Memory, attach, a load and a re-read are exactly as today. The past is read from the file by its own reader (DEL-01) and later by number through the interface (DEL-02, knowingly not build-ready). D11 says why. Filling attach from the log is a later deliverable |
| 4 · the hand-over defined by accepted output | The journal is taken at the point memory gives an event to clients (`retain_owner_event`). The apply returns what it emitted; the table "What memory does with each accepted fact" covers Commit and Rebase; the resync notice is not a session event and is not recorded; a re-read record claims no loss; the two older hub entry points are named and left out; V5 expects the load's own events |
| 5 · an ordered boundary for a full queue | The loss note rides in the queue on the first hand-over that fits (`HandOver.lost_since`). No later hand-over: no marker in that run. Two losses: two markers. A failed append is the writer's own debt. The writer is started and stopped with the inbox task. D10 and D12 reworded |
| 6 · loss bounds, lazy start record, oversize, damage | R10 and R6 reworded to what the queue allows and to "the first write of a run". Flush only after a saved boundary; a failed flush is counted. `TooLarge` added. The table "The first write of a run" covers a newer version (not written to, not renamed), another address, an unparseable end. A reader steps over damage in the middle |
| 7 · the turn and the prompt | The turn is removed from the envelope. R5 is narrowed to what is actually shown |
| 8 · the delta base | The table "Text as what was added: the whole rule": a base is the last saved record, replaced only after the write returned, dropped at a turn's start and at every marker; the reader rejects added text with no base |
| 9 · composition | Start-up passes the log's folder and the run's id (the existing service epoch) to the hub; D5 says so |
| 10 · place lost and above the end | One refusal, `NoSuchPlace`. A page starts at a turn's start or at a marker |
| 11 · counterfactuals | V1, V3, V4, V5, V6, V8 rewritten: the A, B, C, D, E order under a short queue; a controller's first re-read; a load's own events; prepared files for the reader; read-back after a failed append |

## What to read

`program-design.html`, `specification.html`, `verification.html`, `index.html` and `design.ts`, `design-decisions.ts` in the project folder at the design tree's current commit; product code at `0029bdf5b6d152e495905376056bffca510e6292`.

## What you return

One file, `tmp/2026-11-26-session-stream-design-review/review-4.md`: for each of findings 4 to 9 and 11, answered or not, with the line; then anything that still blocks a builder of DEL-01, most consequential first, and only that. Then one message to the Lead: `DEL-01 READY` or `DEL-01 NOT READY`, the path and the count.
