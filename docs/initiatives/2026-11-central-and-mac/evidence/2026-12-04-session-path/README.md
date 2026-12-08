# The session path: research and experiments, 4 December 2026

Evidence for the design question "how does a session on another machine feel local in the OpenCode client". Every run used made-up content on one shared, busy machine, through a userland relay that adds delay, jitter, loss, a rate cap and outages. No run joined the client, the transport and a Router in one path. The phone-grade link is 300 ms round trip with ±30 ms jitter, about 5% loss in bursts of 3 to 8 packets, capped at 256 KiB a second.

Helpers ran everything here. The Lead opened the decisive source lines and the result tables named below, and re-ran four cells of the engine benchmark; nothing else was re-run by the Lead.

## Research (source readings, no measurements except where noted)

| Folder | Question | Report |
|---|---|---|
| `research/router/` | One chunk of text through the Router at `origin/main` `0a049403d`: queues, timers, disk writes, how a reader gets it, positions, what is kept | `REPORT.md` |
| `research/client/` | Where the OpenCode client (vendored at `521ceac`) waits on its server: typing, sending, interrupting, opening, switching, scrolling, event to paint, where data can enter | `REPORT.md` |
| `research/quic/` | What decides the delay of small live updates in QUIC and quinn 0.11.12 (quinn-proto 0.11.19): datagrams, loss recovery, congestion control, priority, windows, moving networks | `REPORT.md` |
| `research/mechanisms/` | How mosh, Rex, Zed remote, VS Code Remote, Eternal Terminal, Zero, Electric with TanStack DB, LiveStore, Linear and PowerSync make remote feel local | `REPORT.md`, `remote-editors.md`, `sync-engines-b.md` |
| `research/incremental/` | Engines that keep a query result current (TanStack DB, db-ivm, Zero, Electric, differential-dataflow, DBSP, SQLite) against four views, with a benchmark | `REPORT.md`, `bench/`, `*.jsonl` |

## Experiments (predictions were written before each run and are in each folder)

| Folder | Question | Where the numbers are |
|---|---|---|
| `experiments/link-hidden/` | Real OpenCode client: an outage shown to the client against hidden by the shim, 3, 30 and 120 s; prompts sent during an outage; a plugin line and a toast for link state | `results/summary.json`, `results/headless-r1.txt`, `results/summary-plugin.json`, `results/panes/` |
| `experiments/open/` | A page of history over the link after quiet against a read on the client (memory, SQLite), and the cost of keeping a disk replica current | `partA-tables.md`, `partB-tables.md`, `phone-tables.md`, `bbr-phone-tables.md` (pages of 20, 50 and 100 KB over the phone-grade link under Cubic and BBR), `predictions-before-run.txt` |
| `experiments/backfill/` | Copying history newest first in the background beside live text: unpaced, paced by the sender, pulled by the receiver, small window, BBR; then the phone-grade link and Cubic against BBR on it | `results/table-matched.md`, `results-phone/table-matched.md`, `results-cc/table.md`, `NOTES-predictions.md` |
| `experiments/carriage/` | Carrying live text: one ordered stream, faster acknowledgements, a datagram per piece with an overlapping tail, a stream per piece, gathering; then the phone-grade link; then datagrams on a 20 ms tick with a tail repeat under Cubic and BBR; then a tick that follows half the round trip | `tables/summary.md`, `tables/phone2-table.md`, `tables/dg-table.md`, `tables/ad-table.md`, `PREDICTIONS-and-plan.txt` |
| `experiments/priority/` | Six sessions on one connection after a 5-second outage and on a cold start: everything handed to QUIC at once, QUIC's stream priorities, one scheduler of ours, the scheduler with datagrams, status only for sessions not in view, and a view move with and without a reset; three links, BBR and Cubic | `REPORT.md`, `LEAD-CHECK.md`, `predictions.md`, `tables/table-main.md`, `tables/table-controls.md`, `tables/f-live-by-phase.txt` |

Raw per-run logs (about 1 GB) stayed in a scratch directory and are not kept here.

## What was not established

- The whole path in one run, a real network, real phone loss (the loss pattern here is synthetic), a network change in mid-session.
- A silent socket on the client's side (the outage was simulated inside the shim).
- BBR with a large transfer filling a capped link while datagrams carry live text.
- Tick lengths between 20 ms and half the round trip, and a datagram forced into a different packet from the stream bytes on the same tick.
- Permission requests and question forms through the client.
- `experiments/demand/`: fetching pages ahead under the scheduler (380 runs): `REPORT.md`, `LEAD-CHECK.md`, both prediction files, `tables/`, `code/`.
