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
| Focus with admitted backlog | quiche selected the promoted lane in the first eligible packet, carrying 1,161 B while zero old or guard bytes preceded it. The retained shaped Quinn probe put 1,297 old bytes and, with a guard, another 6,000 intermediate-rank bytes ahead of the promoted lane. Quinn's raw arrivals were 28.13 and 36.71 ms with 25 ms one-way propagation. The raw quiche test answers selection, with no matching physical arrival time. |
| New urgent data, no write room | quiche refused the write at zero capacity. Following feedback, its write iteration put urgent ahead of bulk. The held-feedback probe delayed urgent by the induced 50 ms. Quinn's controlled first re-poll admitted urgent at 62.07 ms when urgent went first and 124.20 ms when bulk went first and refilled the window. |
| Native write allowance as backlog bound | After filling 12,000 B of allowance, an inbound packet reopened room while no forward stream data had left. After three such packets quiche retained 48,000 B, all pending, with 0 B in flight and a 12,000 B congestion window. |
| Datagrams and streams both queued | quiche emitted D/S/D/S/D/S from a raw pair with a continuously available urgent stream. Quinn's source gives fitting DATAGRAM frames first use of each eligible packet, with room left over available to STREAM. |
| Late ACK and outage | Quinn BBRv1 took 9,847 ms in the retained principal schedule. quiche Cubic took 3,812 ms with an inflated SRTT, and quiche BBRv2 took 220 ms with an early PTO in the same application schedule. Cubic without reverse app traffic took 9,462 ms. Other quiche BBRv2 variants did inflate SRTT. |

**OBSERVED.** The targeted quiche probe exited 0 twice. Queue order and the principal outage timings repeated. The repeated Cubic shallow-queue case ranged 3,792–3,812 ms. The Quinn probes are attributed to the original drivers and their retained receipts. [Mechanisms, controls and limits](tables/protocol-probes.md)

### Six-session matrix and datagrams

**OBSERVED.** Raw QUIC ran through tokio-quiche on both device and machine. A complete cell exercises a 5 s blackout, six missed ranges of 100,000 B each, six history ranges of 500,000 B each, four live producers, one on-wire change of focus at return +250 ms and receiver byte verification. A complete cell proves the harness applied its entire workload. [Workload and timing rules](tables/method.md)

**OBSERVED.** The local functional capped Cubic runs completed 5/5 cells. The local functional phone BBR runs completed 5/5 cells. Neither local group qualifies for comparing wall-time tails. The retained-byte peaks are sampled values, useful alongside the causal raw capacity experiment. [Local Cubic](tables/functional-cubic-cap.md) · [Local BBR](tables/functional-bbr-phone.md)

| Diagnostic link / controller | Q1 quiche retained peak | Q2 quiche | Q3 quiche | A Quinn | E Quinn |
|---|---:|---:|---:|---:|---:|
| Cap / Cubic | 741,878 B | 65,379 B | 64,544 B | 69,013 B | 92,798 B |
| Phone / respective BBR | 638,413 B | 97,136 B | 100,295 B | 91,292 B | 93,645 B |

**UNRESOLVED.** A winner for elapsed focus-to-fresh, p99 live text, ground-truth currentness, and history service depends on the host-qualified rows. The spare Mac measurement queue is listed in the receipts. Local functional rows have their timing columns printed for diagnosis, along with each rejected timer receipt. [Method](tables/method.md)

### Integration cost and lifecycle

**SOURCE.** The wrapper supplies UDP routing, a worker, transport timers and server acceptance. We supply raw stream IDs/lifecycle, framing, wake and admission, ping cadence if needed, and live stats sampling inside the worker. It has no device early-write hook in its ordinary connector and a fixed local send address. Quinn provides async stream handles, shared endpoint dialing, periodic keep-alive, explicit early data and socket rebind. Neither public stats surface gives instantaneous flight or exact retained stream bytes. [Side-by-side source table](tables/source.md)

**OBSERVED.** Both desktop fixture endpoints built and ran. iOS and Android builds were **not checked** because the installed Rust toolchains on both Macs lacked those targets. No installation was undertaken. CMake and BoringSSL cost real build work. Quinn's rustls configuration uses native `ring` crypto and avoids BoringSSL's CMake build. Crate indices, confirmed deployment examples and source checks for s2n-quic and noq are in the cost table. [Build, adoption and alternatives](tables/build-and-adoption.md)

**UNRESOLVED.** Same-connection migration on a device, actual phone power and background behavior, mobile packaging, network-path pacing, the rendering path of an unchanged client, and safe replay of any early app traffic are outside the synthetic run. The product decision remains open. The source-grade scheduling advantage and congestion-backed admission counterexample both survive without that evidence.
