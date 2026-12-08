# Review brief · the session stream · the four remaining findings · the last round

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 26 November 2026, 17:02 EST.

Your fifth review (`../evidence/2026-11-26-design-review-5.md`) was accepted in full. Each of its four findings is answered by one rule, not by a case. This is the last round the Lead will commission on this deliverable's design: whatever is left after it, the Lead rules on and carries into the builder's brief. Read-only. Design tree at the commit named in the message that brings you this brief; product code at main `104d1813974cbf8cd8913aa1a0607e0d4183dbd7`.

## The four rules

| Your finding | The rule, and where |
| --- | --- |
| 1 · a missing line and a damaged end | The reader accepts a line only when it is numbered **exactly one more** than the last record it gave. A jump is damage, like a bad line. During damage only a whole record that is not added text ends it. Damage that reaches the end of the file is one report with no later place (`"before": null` from the command). `program-design.html#reading`, table "What the reader does with what it finds"; V6 has line 11 removed and a damaged end |
| 2 · one time and one boundary for a loss | Every hand-over carries the time it was made (`HandOver.made_at`, one reading of the inbox task's clock per applied batch, never going back). A stretch is events shown one after another that are not in the file; it ends at the next appended record. One "not saved" record per stretch: `since` is the first missing event's hand-over time, `why` is why that first one went missing. A full queue, a failed write and an event too large are the same thing to this rule. The writer meets missing events in the order shown, so the first it meets is also the earliest; the debt never changes after it starts. Table "What is missing, and the one record that says so"; R6; V4 has your reversed-time schedule, two too-large events in a row, and a too-large last event |
| 3 · the first write | Three outcomes, tried in order after reading the first whole line and the last whole line without changing the file: **leave alone** (either line readable and another session's or a newer version), **continue** (both readable, a known version, this session), **set aside** (anything else, including a file with no whole line: renamed with `.damaged-<run id>`, bytes unchanged, new log at 1). Only "continue" cuts. R10 now says a torn end is cut "by the next run that continues the log", and has the case of a kill during the very first write. V6 has the owned-first, foreign-last file with a torn end, byte for byte |
| 4 · the kill | R10: whole records that reached the file stay, those of the hand-over being written included; its unwritten rest is missing. V3's kill case asserts the lines that end in a newline separately from what follows the last newline. V6 has the prepared owned file whose last whole record is the first of a batch of two, followed by part of a line |

## What you return

One file, `tmp/2026-11-26-session-stream-design-review/review-6.md`: for each of the four, closed or not, with the line that decides it; then anything inside these four areas where two of the design's own statements still disagree, or a builder would have to invent a rule. Everything in one pass. Then one message to the Lead: `DEL-01 READY` or `DEL-01 NOT READY`, the path and the count.
