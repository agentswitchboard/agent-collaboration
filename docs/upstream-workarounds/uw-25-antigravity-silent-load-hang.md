# UW-25 · Antigravity can stall silently while loading a saved session

The 1.6.6 ACP worker can stop at `session_handlers.go:829` with no
`session/update` and no JSON-RPC result or error. The Router's 30-second
restore budget then expires. A second load can recover the same history.

## Evidence from 2026-12-30

On the affected Mac the first load stalled after startup. A different
session stalled after a successful load had already warmed the worker.
In isolated runs, reversing the order of two disposable copies changed
which history stalled first. Both trials saw zero replay frames before
their 45 and 20 second cutoffs. Later loads took 218–999 ms with 952
and 1,788 notifications respectively. The direct retry of the second
history took 477 ms after an intervening load.

The other Mac did not reproduce the stall in ten reported trials. In
`OVERLAP_TWO_LOADS`, two requests for one session on one worker produced
a first error in 2 ms (`-32603`, “Session … was closed while loading”)
and a successful second load in 23 ms with 115/115 notifications. This
establishes overlap behavior. An immediate retry during the actual stall
still needs the affected Mac. Two separate workers also both loaded the
same session successfully, so check terminal ownership before loading.

## Follow-up probe on 2026-12-31

One 36 MiB chat stalled twice on the same long-running `agy 1.6.6`
worker, two minutes apart. A disposable copy of just that chat passed
SQLite `PRAGMA integrity_check` (`ok`). In fresh `agy 1.6.7` trials, cold,
concurrent and warm loads took 1.6–2.1 seconds. An immediate repeat on
the warm worker took 0.46 seconds. Both the process and version changed,
so these trials cannot distinguish a stuck worker from a 1.6.6 defect.

## What the Router does

Only this adapter opts into one retry after ten seconds of complete
silence on a load, including on a warm worker. A replay frame, a reply,
an error or a disconnect rules it out. The original deadline still applies.
The first request stays correlated. During overlap a late first success
marks the end of its replay. Discard that prefix only if more replay
follows. After the retry succeeds, suppress idle late frames until the
first reply or the next prompt, whichever arrives first. Record the
number suppressed when the fence closes.

If retry frames interleave with the first load before its late success,
clearing the buffer on the next replay frame can also discard those retry
frames. The risk appears low because in `OVERLAP_TWO_LOADS`, `agy` ended
the first request with an error and delivered the second replay intact.

If both loads stay silent until the original deadline,
`AntigravityAcpBehavior` supplies this guidance.

> Antigravity didn't answer for this chat. Other chats keep working. The chat isn't damaged; it opens again when Antigravity is started fresh on this Mac.

Automatic handoff to a fresh process is follow-up work. It needs a
single writer for the chat even if the old worker eventually answers.

## Reproduction and removal check

Use a fresh disposable clone of `forensics-backup-2026-12-30/` on the
affected Mac for each trial. Never launch against the backup itself.
Point an isolated ACP worker at the copy, initialize it and load the two
saved histories in both orders with empty MCP server lists. Also start a
fresh worker, load a known good history first and repeat each target.
Capture response IDs, elapsed time and ordered replay counts. On a
silent stall send the same load with a fresh ID at ten seconds, with no
intervening operation. Check the final history for duplicated messages.

On an upgraded CLI repeat that matrix without the retry. Remove the
adapter override when every first request answers within the original
budget and each history matches its complete single-load baseline exactly
once on both cold and warmed workers. Retain the correlation regression
in the Host's `superseded_restore` suite.
