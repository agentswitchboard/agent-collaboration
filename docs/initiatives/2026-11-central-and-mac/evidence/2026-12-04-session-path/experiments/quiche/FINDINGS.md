# Is quiche the better carrier for demand lanes?

**INFERRED. Verdict.** The strongest version of the bet fails. Keep both carrier options open and own admission in one loop per connection. quiche has a real advantage when focus changes on streams with data already queued. Its write allowance does not cap the total backlog and does not reserve an urgent turn. The pinned tokio-quiche client also has a fixed local socket address. That makes its current wrapper a poorer fit if the phone has to keep the same connection through a socket change. BBRv2 remains worth testing separately from the library decision. [Protocol probes](tables/protocol-probes.md) · [Source comparison](tables/source.md)

## What this changes in the design

**INFERRED.** Keep per-device demand and per-session application queues above one admission loop for the machine connection. A device focus change is a control message with a revision. The machine applies it before making new grants. Control and live text have separate streams from missed records and history. The loop checks pending control first, then offers a bounded quantum from eligible lanes. It advances the application cursor by the bytes the transport actually admits. Keep control room in the application budget and avoid letting all background queues spend it during one turn. Stop offering bulk when credit is exhausted, and resume on a transport or receiver-progress edge. A configured byte budget limits application submissions even when the current congestion window jumps. Congestion and the emulator's external FIFO can still delay every lane.

    Device focus and applied offsets
                  ↓
    Machine demand and bounded per-session queues
                  ↓
    One admission loop per device–machine connection
                  ↓
    QUIC stream order, packet assembly, loss recovery and pacing

**INFERRED.** For quiche, put the loop inside `ApplicationOverQuic`, with cancel-safe producer notification in `wait_for_data`. Use `writable()` for eligible ranks, re-apply focus promptly, and keep an explicit ledger for background. For Quinn, keep the same demand and budget logic over async stream handles. Its adapter owns lane selection among ready writes and can move from a blocked bulk attempt to new control work. If a queued promotion misses the latency target, a fresh pre-ranked live stream is a reversible experiment if the receiver consumes its continuation through a single cursor. That does introduce stream rollover and duplicate handling. Neither adapter needs to assemble packets.

**INFERRED.** Treat offscreen datagrams as discardable state. Keep at most the newest pending revision for a session, cap their offered rate and reduce or pause that rate during loss of progress. Keep the focused live stream on its own reliable lane. quiche's alternating emission gives already-admitted streams a packet turn when datagrams also have work. There is no separate datagram congestion window or priority budget.

**SOURCE.** The sender's local transport priorities, receiver-applied credits and phone-wide arbitration are different scopes. The experiment exercises one connection. It cannot make separate connections aware of the same phone bottleneck. The shim still owns loss-of-path detection, reconnect and cursor continuity. If same-connection address migration is required, Quinn exposes endpoint rebind while the pinned quiche wrapper would need a different socket integration. [Raw API and wrapper obligations](tables/source.md)

## Tables

### Protocol probes

| Check | Observed result |
|---|---|
| Focus with admitted backlog | quiche selected the promoted lane in the first eligible packet, carrying 1,161 B. In a virtual 25 ms one-way case with a full 12,000 B flight, about 11.6 kB already emitted arrived first and the promoted bytes arrived at +75 ms, the first packet that could leave after feedback. The shaped Quinn probe put 1,297 old bytes and, with a guard, another 6,000 intermediate bytes ahead. Quinn's raw timings were 28.13 and 36.71 ms with lower flight and physical 25 ms one-way propagation. |
| New urgent data, no write room | quiche refused the write at zero capacity. Following feedback, its write iteration put urgent ahead of bulk. The held-feedback probe delayed urgent by the induced 50 ms. Quinn's controlled first re-poll admitted urgent at 62.07 ms when urgent went first and 124.20 ms when bulk went first and refilled the window. |
| Native write allowance as backlog bound | After filling 12,000 B of allowance, an inbound packet reopened room while no forward stream data had left. After three such packets quiche retained 48,000 B, all pending, with 0 B in flight and a 12,000 B congestion window. |
| Datagrams and streams both queued | quiche emitted D/S/D/S/D/S from a raw pair with a continuously available urgent stream. Quinn's source gives fitting DATAGRAM frames first use of each eligible packet, with room left over available to STREAM. |
| Late ACK and outage | Quinn BBRv1 took 9,847 ms in the retained principal schedule. quiche Cubic took 3,792–3,812 ms with an inflated SRTT, and quiche BBRv2 took 220 ms with an early PTO in the same application schedule. Cubic without reverse app traffic took 9,462 ms. Other quiche BBRv2 variants did inflate SRTT. |

**OBSERVED.** The targeted quiche probes exited 0, including the same-build rerun and full-flight follow-up. Queue order and the principal BBRv2 outage timing repeated. The repeated Cubic large-datagram cases include a 3,792–3,812 ms range. The Quinn probes come from the original drivers and their retained receipts. [Mechanisms, controls and limits](tables/protocol-probes.md)

### Six-session matrix and datagrams

**OBSERVED.** Raw QUIC ran through tokio-quiche on both device and machine. A complete cell exercises a 5 s blackout, six missed ranges of 100,000 B each, six history ranges of 500,000 B each, four live producers, one on-wire change of focus at return +250 ms and receiver byte verification. A complete cell proves the harness applied its entire workload. [Workload and timing rules](tables/method.md)

**SOURCE.** The earlier five-run Quinn report's phone table gives native PRIO a median/p99 of 1,424/3,079 ms. SCHED on reliable live alone was 443/964 ms, and SCHED+DG was 199/418 ms. The roughly 1.4 s and 0.44 s numbers alone do not denote like-for-like p99 values. Today's A and E use the copied workload and the common focus message. [Historical report](../../../docs/initiatives/2026-11-central-and-mac/evidence/2026-12-04-session-path/experiments/priority/REPORT.md#l-phone-rtt-300-30-ms-5-bursty-loss-256-kibs-64-kb-queue)

**OBSERVED.** The local functional capped Cubic runs completed 5/5 cells. The local functional phone BBR runs completed 5/5 cells. Neither local group qualifies for comparing wall-time tails. The retained-byte peaks are sampled values, useful alongside the causal raw capacity experiment. [Local Cubic](tables/functional-cubic-cap.md) · [Local BBR](tables/functional-bbr-phone.md)

| Diagnostic link / controller | Q1 quiche retained peak | Q2 quiche | Q3 quiche | A Quinn | E Quinn |
|---|---:|---:|---:|---:|---:|
| Cap / Cubic | 741,878 B | 65,379 B | 64,544 B | 69,013 B | 92,798 B |
| Phone / respective BBR | 638,413 B | 97,136 B | 100,295 B | 91,292 B | 93,645 B |

**OBSERVED.** Across the local diagnostic matrix, Cubic completed 13/15 cells and the respective BBR implementations completed 15/15. The two Cubic exclusions were Q2 and Q3 on the phone profile. Q2 applied all 12 bulk records and validated live bytes before the 120 s watchdog stopped its close. Q3 completed seven bulk records by the watchdog. This is a completion/throughput concern for the 16 KiB class ceiling on a lossy path. The timer violations and single seed leave the magnitude and reproducibility unresolved. [Cubic good/phone diagnostics](tables/functional-cubic-good-phone.md) · [BBR good/cap diagnostics](tables/functional-bbr-good-cap.md)

**OBSERVED.** After correcting focus changes on FIN-submitted streams, the local Cubic repeat completed 12/15. On phone, Q2 again applied 12/12 and was stopped during close. Q3 had 6/12 at the watchdog. Quinn E reported 10/12 with exit 0. The completed cap cells again showed more queued data with Q1, which retained 392,713 B versus Q2 at 67,677 B and Q3 at 68,320 B. The spread across repeats is part of the evidence. [Corrected Cubic repeat](tables/rekey-cubic-local.md)

**OBSERVED.** The corrected BBR repeat completed 14/15. The remaining phone Q2 cell applied and validated 12/12 with receiver exit 0, then the watchdog stopped the sender. The wrapper invokes `on_conn_close` before flushing its final close packet. The fixture uses that callback to release the process, so a failure to deliver the close packet is a plausible fixture explanation. The data receipt remains intact and the cell remains excluded from the success count. [Corrected BBR repeat](tables/rekey-bbr-local.md) · [Close ordering](https://github.com/cloudflare/quiche/blob/499e8a28828880b43b9c1b4d4a8f9a85c5a98e39/tokio-quiche/src/quic/io/worker.rs#L1287-L1308)

**OBSERVED.** A serial phone Cubic series on the spare Mac produced three complete timer-qualified cells from one shared seed. quiche Q1/Q3 reduced switched live tails and first fresh time in those cells. Quinn A made the original session current sooner and finished history sooner. The focus message itself took 265 ms for Q1, 693 ms for Q3 and 793 ms for A. These differences include packet loss, reverse path and recovery, so the entire foreground gain cannot be assigned to the stream picker. [Timing table](tables/spin-cubic-phone.md) · [Method](tables/method.md)

| Phone Cubic, seed 2002 | Initial live p99 | Switched live p99 | Focus → fresh | Initial session current | All history | Peak retained transport bytes |
|---|---:|---:|---:|---:|---:|---:|
| quiche Q1 | 528 ms | 748 ms | 545 ms | 17.34 s | 60.12 s | 695,844 B |
| quiche Q2 | — | — | — | — | 6/12 bulk records at watchdog | — |
| quiche Q3 | 724 ms | 683 ms | 870 ms | 18.49 s | 108.03 s | 94,815 B |
| Quinn A | 526 ms | 975 ms | 1,026 ms | 4.12 s | 46.51 s | 88,249 B |
| Quinn E | — | — | — | — | 11/12 bulk records at drain limit | — |

**INFERRED.** The native gain was usable for freshly focused live delivery on this run. The tradeoff was several extra seconds waiting for the original view to catch up, or tens of seconds for history. Q2 and E remain incomplete with zero corrupt bytes among completed records. The current evidence rejects the bet's requirement for a clean speed and throughput win on every profile. [Incomplete cells](tables/spin-cubic-phone-incomplete.json)

**OBSERVED.** A serial local retry at one-minute loads 10.7–13.1 passed its initial timer check and all five cap byte checks. The worst endpoint or relay ticker windows reached 23.5–29.7 ms p99, so none of its five wall-time rows was admitted. The first spare Mac attempt failed its preflight at load 30.9 → 29.0, before it ran a cell. [Local serial](tables/local-cubic-cap-serial.md) · [Spare attempt](tables/spare-receipts/cubic-matrix.tick.stderr)

| Spare Mac preflight | One-minute load start → end | Worst tick p99 / max | Cells started |
|---|---:|---:|---:|
| Original fixture | 30.92 → 29.01 | 8.37 / 22.60 ms | 0 |
| Corrected fixture | 15.43 → 14.52 | 8.50 / 43.62 ms | 0 |
| Corrected fixture retry | 13.43 → 12.67 | 8.12 / 20.91 ms | 0 |
| Native spin, serial Cubic phone | 7.96 → 7.20 | 1.34 / 1.42 ms | 5 |

**OBSERVED.** Each preflight used the signed fixture, `taskpolicy -t 0 -l 0` and the copied native and async timing helpers. A preflight failure prevents the first cell from opening. The successful serial fallback held the lock from 23:06 to 23:15 and then released it. Full remote receipts are under `/private/tmp/claude-experiments-2026-12-04/sol-quiche/receipts/`. Raw cells are under its `runs/` directory. [Spare Mac receipts](tables/spare-receipts/)

**OBSERVED.** The priorities Sol's separate spare BBR runs for Quinn A and E passed payload validation at 2/2 each across good, cap and phone. On phone, its median all-history times were 23.28 s for A and 87.46 s for E. The local matched BBR diagnostics gave 23.72 s and 86.80 s, and bounded quiche took about 87 s. The runs suggest the shared 16 KiB history credit can dominate bulk throughput across carriers. The spare Quinn baseline's maximum ticker p99 was 5.88 ms on phone, and it is retained here as a separate corroboration with timer limits. [Independent Quinn good](../sol-priorities/tables/baseline-good.md) · [Cap](../sol-priorities/tables/baseline-cap.md) · [Phone](../sol-priorities/tables/baseline-phone.md)

**OBSERVED.** The same independent phone BBR baseline reported 3,526 KiB of peak retained payload for unbounded Quinn B. Local Q1 BBRv2 retained about 623 KiB. That supports the narrower expectation that quiche's gate can help under load. It does not imply a guaranteed backlog bound or an advantage over Quinn A/E, whose tested admission policies retained less. [Quinn phone baseline](../sol-priorities/tables/baseline-phone.md) · [Local quiche counters](tables/functional-bbr-phone.md)

| Offscreen datagrams beside focused reliable live, phone Cubic | Q3 quiche | E Quinn |
|---|---:|---:|
| Capped, newer status revisions accepted by the receiver | 1,383 | 1,133 |
| Capped, bulk records verified | 12/12 | 12/12 |
| Flood, status datagrams received | 663 | 802 |
| Flood, completed bulk records before stop | 8/12 | 6/12 |
| Corrected flood repeat, status datagrams received | 703 | 1,087 |
| Corrected flood repeat, bulk records before stop | 12/12 | 8/12 |

**OBSERVED.** These are single-seed, local functional rows with timer violations. The capped arm preserved the full reliable workload and updated offscreen state in each stack. The corrected-build repeat also completed both capped cells and applied 1,386 newer statuses in quiche and 820 in Quinn. Both flood attempts missed the full completion gate. Quinn reported incomplete bulk although its process exited 0. The watchdog stopped the quiche receiver both times, with validated bulk of 8/12 and 12/12 respectively. The data support capping offscreen offers. They do not settle which library feels better on a phone. [Capped receipt](tables/functional-bounded-status.md) · [Corrected capped receipt](tables/rekey-capped-local.md) · [Flood counts and exits](tables/functional-flood-receipts.json) · [Corrected flood counts and exits](tables/rekey-flooded-receipts.json)

### Integration cost and lifecycle

**SOURCE.** The wrapper supplies UDP routing, a worker, transport timers and server acceptance. We supply raw stream IDs/lifecycle, framing, wake and admission, ping cadence if needed, and live stats sampling inside the worker. It has no device early-write hook in its ordinary connector and a fixed local send address. Quinn provides async stream handles, shared endpoint dialing, periodic keep-alive, explicit early data and socket rebind. Neither public stats surface gives instantaneous flight or exact retained stream bytes. [Side-by-side source table](tables/source.md)

**OBSERVED.** Both desktop fixture endpoints built and ran. iOS and Android builds were **not checked** because the installed Rust toolchains on both Macs lacked those targets. No installation was undertaken. CMake and BoringSSL cost real build work. Quinn's rustls configuration uses native `ring` crypto and avoids BoringSSL's CMake build. Crate indices, confirmed deployment examples and source checks for s2n-quic and noq are in the cost table. [Build, adoption and alternatives](tables/build-and-adoption.md)

**UNRESOLVED.** Same-connection migration on a device, actual phone power and background behavior, mobile packaging, network-path pacing, the rendering path of an unchanged client, and safe replay of any early app traffic are outside the synthetic run. The product decision remains open. The source-grade scheduling advantage and congestion-backed admission counterexample both survive without that evidence.
