# Stream experiments, 3 and 4 December 2026

Measurements only. All content in every run was made up; nothing here comes from a real session. Every run was on one shared, busy machine, so slow tails are noisy. No run joined the client, the transport and a Router in one path.

| Folder | What was run | Notes |
|---|---|---|
| `transport/` | QUIC (quinn 0.11.12) through a userland relay that adds delay, loss and a rate cap: live text alone, live text beside a large transfer, a slow reader, a 3 second outage, reconnect with and without 0-RTT | `transport/NOTES.md`, code in `transport/code/` |
| `real-client/` | The real OpenCode client (vendored at `521ceac`) fed by a scripted in-process shim: opening sessions of 20 to 10,000 messages, live text at 47, 363 and 2,400 pieces a second, skipping to the latest text, a late tool result, memory | `real-client/NOTES.md` |
| `shim-cost/` | Cost in the TUI process of building a page and applying an update, and memory by session size (synthetic items) | `shim-cost/NOTES.md`. One figure in it is a unit slip: a parse reported as 13.8 ms is about 13.8 millionths of a second |
| `page-versus-events/` | 4 December. The same made-up content delivered to the real OpenCode client as one page, as events only, and as a page cut at every point followed by events; the client's state compared field by field. Stock OpenCode against itself first (its real server-side page builder ran too), then the prototype shim's two forms | `page-versus-events/NOTES.md`. Permission requests and question forms were not run |

Also here:

- `how-opencode-client-and-server-work.md`: how stock OpenCode's client and server talk, read from its source at the pinned commit, with file and line for each statement.
- `earlier-measurements-inventory.md`: where the measurements of 1 and 2 December are (item sizes, session sizes, save and read times).

The run folders (94 runs of the real client, the transport build output) were in a scratch directory and are not kept here.
