# Lead's check of "race a fresh connection against the stalled one", 4 Dec 2026 22:19 ET

Everything here runs both QUIC libraries in one process on an injected clock (quinn 0.11.12 with protocol instants; raw quiche 0.30.1 with clock calls injected, recovery code unchanged), so the machine's load does not enter. I ran the Sol's own commands through its build wrapper.

| What | My result | The Sol's |
|---|---|---|
| All guards present: cargo test | 6 passed, 0 failed, exit 0 | 6 passed |
| Generation guard removed | 2 failed, exit 101 | 2 failed, exit 101 |
| Action-id guard removed | 2 failed, exit 101 | 2 failed, exit 101 |
| Applied-position guard removed | 2 failed, exit 101 | 2 failed, exit 101 |
| quinn BBR, main 10 s outage, useful / current ms: stock, rebind, cold race, resumed race, faster acknowledgements | 10,967 / 10,967; 438 / 438; 100 / 100; 50 / 58; 11,639 / 11,639 | the same |
| quiche BBR v2, same: stock, cold race, resumed race, faster acknowledgements | 462 / 462; 100 / 159; 51 / 142; 623 / 623 | the same |
| quinn BBR, 100 ms outage: stock, race, fresh only | 25 / 79 (old wins the race, 1,200 B spent on the candidate); fresh only 100 / 100 | the same |

Logs: lead-rerun/ beside this file. Not rerun by me: the other 400-odd cells, the repeats, the old-connection diagnostics (migration plus a fresh read), the real-socket rebind check, and the byte counts after selection.

What I accept: on the schedule that stalls quinn about 11 s, one fresh connection is useful in 100 ms (50 ms resumed), and switching the socket under the old one in 438 ms; the race gains nothing after a short outage or behind a queue someone else filled; the three guards are each necessary in this fixture. What stays open: both ends are simulated peers; no phone, no real Router ledger, no durable exactly-once across a Router crash.
