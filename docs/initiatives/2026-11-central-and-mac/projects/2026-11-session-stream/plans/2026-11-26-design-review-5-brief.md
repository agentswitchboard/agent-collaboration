# Review brief · the session stream · the five closures in the first deliverable

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 26 November 2026, 16:55 EST.

Your fourth review (`../evidence/2026-11-26-design-review-4.md`) was accepted in full. This is a check of its five findings and nothing else. Read-only. Design tree commit `7a7499f9d`; product code at main `104d1813974cbf8cd8913aa1a0607e0d4183dbd7`.

## What changed, per finding

| Your finding | Where it is answered |
| --- | --- |
| 1 · reading past damage | `program-design.html#reading`, table "What the reader does with what it finds": a line is accepted on a higher number than the last accepted; damage drops every base; added text after damage is part of the damage; damage ends at the next whole record with a higher number. M8 in `design.ts`. V6 has your four-record schedule and the wrong build that gives "ac" |
| 2 · a failed append and the queue-loss note | `program-design.html`, the writer's guarantees, row "One debt per stretch of loss": earliest time, first cause, retired only when its "not saved" record has been appended. The queue note is timed on the inbox task's clock; a failed write on the writer's clock when it was tried. R6 and M6 reworded; V4 has E-fails-then-F and the case of the "not saved" record itself failing |
| 3 · the first write changing a log it must leave alone | `program-design.html`, table "The first write of a run: the writer looks first": first line and last whole line classified read-only before anything is cut, appended or renamed. `NotSaved.since` is `Option`, absent only for `LogDamaged`. V6 compares bytes for a newer version with a torn end, for another address, and for an unparseable first line |
| 4 · the command with the Router stopped | `program-design.html#command`: `codex-router session-log --to '<SessionRef JSON>' [--router-root <folder>]`, in `codex-router-cli`; the folder is chosen as `codex-router host` chooses it (`router_root_or_default`, `validate_router_root`); output for a good file, damage and a refusal |
| 5 · V3's overflow | `design.ts` V3 and the diagram `verification.html#barrier-pic`: two waiting places besides the hand-over being written; the test waits for the file to hold A, B, C before E is offered; the kill case is "every line whole, and a beginning of what the client received" |

## What you return

One file, `tmp/2026-11-26-session-stream-design-review/review-5.md`: for each of the five, closed or not, with the line that decides it; then, only inside these five areas, anything a builder of DEL-01 would still have to invent. In one pass, everything you find. Then one message to the Lead: `DEL-01 READY` or `DEL-01 NOT READY`, the path and the count.
