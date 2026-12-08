# Lead's check of "reopening after a kill from the device's store", 4 Dec 2026 22:43 ET

Opened by me in the vendored client (521ceac): the client waits up to 1,000 ms to learn the terminal's theme unless the launcher hands it over (tui/src/app.tsx:316); a launch prompt is submitted automatically once the session is synced (tui/src/routes/session/index.tsx:628-635); scroll anchors live in an in-memory map (tui/src/context/session-tabs.tsx:92).

Rerun by me with the Sol's built binary and driver (bun drive.ts ...), this Mac at load about 31, one run each:

| Case | Mine | The Sol's |
|---|---|---|
| warm known suffix | first paint 550 ms, place restored exactly, view kept | 478 / 511 ms, restored, kept |
| older known suffix (re-read the newest page on return) | 499 ms, restored, view NOT kept | view not kept (22 rows to 20, jump) |
| older-stream known suffix (apply missed changes in order) | 2,082 ms first paint, restored, view kept | 492 ms, restored, view kept |

The outcomes agree. One timing does not: my third case painted at 2.1 s against the Sol's 0.49 s, on a machine three times busier. So first-paint times here are loose; the outcomes are what I accept.
Not rerun by me: the 18-case suite, the stale-permission and stale-running controls, the revert cases, the resize probe, the draft restore.

## Round 4 (history changes under a device holding a copy), checked 4 Dec 2026 23:13 ET

Opened by me (vendor 521ceac, client/src/solid/data.ts): compaction started inserts one compaction row (:1200-1210); delta appends to its summary (:1282-1288); ended marks it completed or appends a completed row (:1289-1318). None of the three removes or replaces an earlier row.

Rerun by me (bun drive.ts <cell> 0, two real client processes, load about 50 to 66):
- compact-events: 20 rows before, 21 after, nothing deleted.
- epoch-unguarded: a page asked for under the old history arrived after the new one was installed: 2 obsolete rows mixed with 3 current ones on screen.
- epoch-guard: the same page refused: 0 obsolete, 3 current, not mixed.
- compact-survivor: after the refresh the view jumped (HIST-11..17 became HIST-16..20); restoring by row id put HIST-11..17 back at their original lines.
All four equal the Sol's. Not rerun: the eight other cells (app dead during the change, a second device triggering it, the three "position expired" arrangements, the archive).
