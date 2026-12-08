# Lead check: transport Sol round 5 (plain TCP when a network blocks UDP)

Written 2026-12-04 23:50 EST by the Lead. The Sol's report is [FINDINGS.md](FINDINGS.md), its full tables are [tables/MATRIX.md](tables/MATRIX.md); code, binaries and raw rows stay in `tmp/2026-12-04-experiments/sol-transport/round5/`.

## What I reran or recomputed myself

| Check | What I did | Result |
| --- | --- | --- |
| The 32 control cells (one chosen lost packet, with and without sending the interrupt twice) | `runbin/matrix controls 12` (binary hash matches the Sol's record) | every time field identical to the Sol's rows; only byte counts differ by 1 to 5 bytes |
| The 18 reachability race cells | `runbin/final-diagnostics race` | every winner and time identical: UDP silent, TCP answers at 195 / 945 / 1,850 ms (good / phone / worst link); UDP working, QUIC wins at 120 / 620 / 1,235 ms; both silent, no answer in 6 s |
| The four tests, rebuilt from source into my own folder | `cargo test --release` | 4 passed (real macOS TCP + TLS keeps the position and the original action result across a reconnect; one effect) |
| Two seeds of the full matrix (90 of 540 rows) | `runbin/matrix matrix 2` | 0 mismatches against the Sol's rows on live p50/p99, acted, known, history, first useful, effects |
| The steady-state table | recomputed all 15 rows from the Sol's 540 raw rows with its own median rule (lower middle of 12) | all 15 rows equal the Sol's table |

## What I did not rerun

- The other 10 seeds of the matrix, the matched-window and migration suites (I recomputed from raw rows instead).
- The removed-guard control (exit 101). I read the log only.

## What the summary table in the findings leaves out

The Sol's short table does not show the QUIC rows on the phone and worst links. From its own full table, same model, same 64 KiB budget:

| Link | Arm | Live text typical / worst 1% | Interrupt known | 3 MB of history |
| --- | --- | --- | --- | --- |
| Phone | QUIC, separate streams (quinn, Cubic) | 335 / 2,685 ms | 480 ms | 76 s |
| Phone | TCP, one connection, ranked 64 KiB window | 420 / 1,305 ms | 510 ms | 32 s |
| Phone | TCP, three connections | 215 / 1,315 ms | 355 ms | 52 s |
| Worst | QUIC, separate streams | 1,015 / 4,080 ms | 1,155 ms | not finished in 12 of 12 |
| Worst | TCP, one connection, ranked window | 1,310 / 3,140 ms | 1,350 ms | 95 s |
| Worst | TCP, three connections | 935 / 3,205 ms | 960 ms | 128 s (1 unfinished) |

So in this model a well-ordered TCP fallback is **not worse** than QUIC on a lossy link. Do not read it as "TCP is better": the Sol read the TCP model's source and it sends more freely than a real system's TCP does (no selective-repeat bookkeeping on the sender; its window check does not subtract what is already in flight), and the QUIC arm is quinn with Cubic, which the night's other tests already showed is the weak controller on this link.

## What it means

- The session's own numbering, the device's position, action identities and the "old connection" guard all survive a change of carrier. That part ran on real TCP and TLS.
- On one TCP connection the order of what you hand over is everything: unranked, an interrupt was known after 4.3 s on the good link; ranked inside a 64 KiB budget, 75 ms. One lost packet still delays everything behind it (75 → 295 ms), and sending the interrupt twice does not help on TCP (it is behind the same hole).
- Three TCP connections remove that one delay but finish history later and cost three connections' worth of setup and memory.
- Finding out that UDP is blocked costs under one extra round trip if TCP is tried at the same time; waiting 200 ms first only saves a needless TCP attempt on a fast link.
- Not shown: how many real networks block UDP; a real phone; the machine being reachable over TCP at all (same reachability question as for QUIC).

## Correction, 2026-12-05 00:23 EST (after the challenger's round 9)

- "Survive a change of carrier. That part ran on real TCP and TLS" overstates it. The native test (`src/kernel_test.rs:51`) drops one TCP+TLS connection and opens another to the same listener. It never starts on QUIC. What is shown is a reconnect on TCP keeping counters, the next history range and the original action result. A swap between QUIC and TCP under a live session was not run.
- "Not worse than QUIC" needs its spread. From the raw rows (my own aggregation): phone link, live text's worst 1 in 100 per run ranged 1,020 to 12,005 ms for QUIC, 1,115 to 3,255 for one ranked TCP connection, 900 to 2,450 for three. Worst link: history finished in 0 of 12 QUIC runs, 12 of 12 with one TCP connection, 11 of 12 with three.
- The race times are for an authenticated read-only echo, one schedule per cell, not for attaching a session.
- The model's TCP can bias either way (sends more freely; also resends data already received), so "usable" was too kind and "not equal" too directional. The fair word is plausible.
