# Lead check and write-up: seven kinds of hard address change, quinn beside patched quiche

Written 2026-12-05 01:47 by the M3/M4 Lead. **This write-up is mine.** The transport Sol built the test and ran the rows (SOL-PARTIAL-FINDINGS.md, rows.jsonl) but never wrote a verdict: each of its turns on this assignment was ended by its model provider refusing the response (a hardware-key re-authentication message), as were the two earlier quiche sessions (one with "flagged for possible cybersecurity risk"). That is a deliberate guard on the provider's side. I did not reword the assignment to get past it and sent no more of this work to Sols. What follows is my own reading of the rows the Sol had already produced, with my own reruns. The raw run logs are in the working folder `tmp/2026-12-04-experiments/sol-transport/round8/tables/raw/`.

## What I did myself

1. **Recomputed the whole table from the raw run logs** with my own script (the last "result" line of each of the logs): equal to the Sol's table in every row.
2. **Reran eight cells** with the saved binary (`bin/address-stress`), injected clock, load 6: the same outcome in 8 of 8; six result lines identical, two differ in small fields (one quiche run 3,268 against 3,262 ms).
3. **Read RFC 9000 section 9** in the copy a Sol downloaded (public text).
4. **Read the failing runs' own log lines** for what the libraries reported.

## The table (simulated links, a 137,000-byte page in flight, three seeds by two controllers a cell)

| Kind of change | quinn, as shipped | quiche with the small local patch |
|---|---|---|
| Plain change of port (control) | 6 of 6 capped, 0.30-0.32 s; 6 of 6 phone, 1.7-3.2 s | 6 of 6, 0.30-0.36 s; 6 of 6, 2.1-4.6 s |
| Address and port both change | 6 of 6; 6 of 6 (1.5-5.4 s) | 6 of 6; 6 of 6 (2.1-4.6 s) |
| Change onto a network a tenth as fast | 6 of 6 (1.4-2.5 s); 6 of 6 (6.0-8.0 s) | 6 of 6 (1.5-1.8 s); **5 of 6** (6.1-8.8 s) |
| Change, then back to the first address | 6 of 6; 6 of 6 | 6 of 6; 6 of 6 |
| Change during a burst of loss | 6 of 6 (1.0-1.1 s); 6 of 6 (1.7-7.6 s) | 6 of 6 (1.4-1.7 s); 6 of 6 (3.3-5.7 s) |
| Change while the device is also sending | 6 of 6; 6 of 6 | 6 of 6; 6 of 6 |
| Three changes, five seconds apart | 6 of 6; 6 of 6. After the last change: 0.19 s capped, 1.0-3.9 s phone | **0 of 6; 0 of 6** |
| Change after only the first packet was sent | 6 of 6; 6 of 6 | **0 of 6; 0 of 6** |
| Change before the handshake is confirmed | **0 of 6; 0 of 6** | **0 of 6; 0 of 6** |
| The machine's own address changes | **0 of 6; 0 of 6** | **0 of 6; 0 of 6** |

Three early rows the Sol labelled "-copy" had runs with no result line (fixture errors) and were superseded by the rows above.

## My reading of the failures

- **Before the handshake is confirmed, both fail, and the specification says they may.** RFC 9000 section 9: "The design of QUIC relies on endpoints retaining a stable address for the duration of the handshake. An endpoint MUST NOT initiate connection migration before the handshake is confirmed." So this is not a defect in either. What our code must do: if the network changes while a connection is still being set up, dial again.
- **The machine's own address changing, both fail, and the specification does not provide for it.** Same section: "This document limits migration of connections to new client addresses, except as described in Section 9.6. Clients are responsible for initiating all migrations." What our code must do: treat it as a new dial, through Central's introduction.
- **quiche's two extra failures both report running out of connection ids.** In all twelve "three changes" runs and the "first packet" runs the device's log says `move_error ... OutOfIdentifiers`, with `spare_dcids=0` in the state line; in "three changes" it is the third move that is refused (at 11.7 s). Whether the test should have supplied more ids, or the library should have had them, is **not settled**: I did not read quiche's source for this, and no run with more ids exists. The "first packet" case is also before the handshake, so the specification does not require it either; quinn happened to recover from it.
- **"quinn takes 10 to 14 s after two changes" would be a misreading.** The test makes its last change at 10 s. After that last change quinn finished in 0.19 s on the capped link and 1.0 to 3.9 s on the phone link.

## What this supports, and what it does not

- Supports: on every kind of hard change that the specification asks a library to survive and that was tested, quinn as shipped finished the page in 84 of 84 runs (six kinds, and three changes in a row); patched quiche in 71 of 72 on the six kinds, and 0 of 12 on three changes in a row, where it had run out of connection ids by the third move.
- Does not support: any claim about why quiche ran out of ids, or that it would with different settings. Any claim about a real phone.

## Limits

- Simulated link and clock; the address change is a change of port, or of address and port, on one machine.
- The Sol's diagnosis from library source was never written. Mine goes no further than the log lines and the RFC.
- The patched quiche binary is the one built earlier in the night from two files of the project's open pull request.
