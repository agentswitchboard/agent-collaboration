# Direct TCP fallback for a UDP-blocked path

**OBSERVED. The application survives the carrier change. The latency bet only partly holds.** Real macOS TCP plus TLS preserved the applied cursor, next history range, original action outcome and stale-attachment guard across reconnect. In the injected packet model, a bounded window improved the one-stream capped run, but a missing TCP range still blocked a later urgent result. Separate TCP lanes removed that delay in the chosen-loss control and improved typical live latency on lossy links. They did **not** consistently improve lossy live p99 and made the 3 MB archive finish later in this workload. The absolute loss and throughput figures describe the named fixture. [Measurement tables](tables/MATRIX.md) · [Native TCP/TLS test](src/kernel_test.rs)

1. **INFERRED. Build cost.** A fallback adds a direct TCP/TLS listener and dial path, bounded framing and admission, carrier selection, and reconnect/cursor tests. Both carriers can use the same session codec and action ledger.
2. **OBSERVED. Person cost on one connection.** A ranked, bounded stream worked much better than queueing the archive first. With one selected loss, the interrupt acted at 35 ms in the model and the phone learned the result at 295 ms.
3. **OBSERVED. Price of three connections.** Separate lanes confirmed that interrupt at 70 ms. Under sustained deep loss, live p99 stayed near 3.2 s on both windowed TCP layouts, and median history time rose from 95.4 to 127.7 s on three sockets, with one incomplete run.
4. **INFERRED. Selection.** A read-only direct TCP/TLS probe beside QUIC bounds the wait when UDP is silent. Select after a scoped application response, keep one eligible attachment, and reconcile uncertainty using the original action ID.
5. **INFERRED. Unsupported boundary.** Without a fallback, networks that block UDP while permitting an otherwise reachable direct TCP path lose live sessions. A fallback still needs a reachable machine endpoint and existing authority. The affected share of networks remains unmeasured.

## How TCP was modeled

**SOURCE.** I inspected smoltcp 0.12.0 and checked the corresponding 0.13.0 paths. The unmodified measured 0.12.0 archive implements real IPv4/TCP packets, receive reassembly, duplicate-ACK fast retransmit, RTT estimation and an RTO, with selectable Cubic and Reno. It can witness ordered loss. Its receiver emits SACK ranges, but the send/recovery path has no sender SACK scoreboard and rewinds to the cumulative ACK on retransmission. Its Cubic window participates in the send-eligibility check, while actual payload selection limits by advertised window and MSS without subtracting outstanding flight from Cubic's window. These are material differences from using a modern production kernel's congestion and loss recovery. [ACK and recovery path](vendor/smoltcp-0.12.0/src/socket/tcp.rs#L1939) · [Send gate](vendor/smoltcp-0.12.0/src/socket/tcp.rs#L2134) · [Packet payload calculation](vendor/smoltcp-0.12.0/src/socket/tcp.rs#L2396) · [Archive pin](vendor/smoltcp-pin.txt)

**SOURCE.** Virtual TCP sockets carried real rustls TLS 1.3 records with certificate checking, resumption disabled, Nagle off and a 25 ms delayed-ACK setting. Quinn/proto 0.11.12/0.11.19 used Cubic with cold TLS too. The packet pump has **one serialization clock per direction across all lane sockets**. It charges actual TCP IP bytes and IP/UDP overhead to QUIC. Phone and deep use 150/300 ms one-way, ±30/60 ms jitter, 256/128 KiB/s, 64 KiB queues and seeded 55/125 ms loss blocks at 5%/10% lost time. The capped route uses 25 ms one-way, 1 MiB/s, a 256 KiB queue and zero random loss. The app pump ticks every 5 ms. [TCP/TLS adapter](src/tcp_engine.rs) · [Bottleneck and loss](src/bottleneck.rs) · [QUIC adapter](src/quinn_engine.rs)

**OBSERVED.** The real kernel loopback TCP/TLS check verified framing, a lost consumer reply, exactly one effect, the original result after a fresh association, cursor continuity and rejection of a late old-generation reply. I used it for functional proof. The packet-level loss observations come from the virtual stack. Ordered QUIC with the same application window is a second witness of the mechanism, with a different loss-recovery implementation. [Guarded tests](tests-final.log) · [TCP loss receipts](tables/controls.jsonl) · [Matched QUIC window](tables/matched-window.jsonl)

## Workload and arms

**SOURCE.** One synthetic session emitted a 512-byte live window every 20 ms and a lasting fact every 200 ms. The phone requested one 3 MB archive and issued a scoped interrupt. Live latency runs from source revision to the first applied window covering it, after its required facts. Known time is the first valid direct result or matching applied fact at the phone. Useful-after-return covers the fixed revision cut from return or address change. History time starts at the request. Steady runs have 1,250 revisions each. The table gives the median of the 12 per-run p50/p99 values, including censoring. [Driver](src/trial.rs) · [Re-aggregation](render.mts)

| Arm | Application policy | Transport layout |
| --- | --- | --- |
| QUIC lanes | Latest unsent preview, urgent/facts before unstaged history, 64 KiB aggregate | Independent control/live/history streams |
| TCP FIFO | Release order, with an already-offered archive ahead of subsequent frames | One TLS stream, no 64 KiB app allowance |
| TCP window | Same frame types, urgent/facts/live before newly staged bulk, 64 KiB unconfirmed application bytes | One TLS stream |
| TCP lanes | Same planner, split 16/16/32 KiB under a 64 KiB aggregate | Three TLS connections, for control and required facts, live, and history |
| QUIC ordered | Same FIFO app policy as TCP FIFO | One ordered QUIC stream |

**OBSERVED.** FIFO plus a 64 KiB allowance still took **5,675 ms** to know the interrupt in the clean capped control. Prioritizing unsent work within that allowance took **75 ms**. A window caps handed work and cannot move already-ordered bytes. In the three-lane control, putting required facts back on bulk raised capped live p99 from **40 to 70 ms** while urgent known stayed at **70 ms**. Semantic dependencies can reintroduce blocking across transport lanes. [Planner](src/planner.rs) · [Controlled variants](tables/MATRIX.md#isolated-chosen-loss-and-same-byte-stream-repeat)

## The chosen missing segment

**OBSERVED.** In the windowed TCP chosen-loss cell, a 1,240-byte segment was emitted at virtual **6,900 ms**. A total of **54 later segments on the same TCP flow** arrived before repair at **7,187 ms**. The interrupt acted at **35 ms** and became known at **295 ms**, versus **35/75 ms** with no selected loss. With separated sockets, the lost bulk range remained unrepaired until **7,027 ms**, while the phone got the urgent result at virtual **6,970 ms**. Matched ordered QUIC moved from **60 to 125 ms** to known under its selected loss. The chosen packet is the first qualifying large emission, which can contain different application frames across arms. The TCP sequence witness identifies the actual hole and later arrivals. [Native sequence receipts](tables/controls.jsonl) · [Matched QUIC controls](tables/matched-window.jsonl) · [Executable causal check](src/causal_test.rs)

**OBSERVED and INFERRED.** Sending the same interrupt again after 100 ms on windowed TCP left acted/known at **35/295 ms**. Both runs had exactly one effect. The duplicate is later ordered bytes and cannot make an earlier missing range readable. A whole duplicate can still consume admission and wire budget. If exactly 64 KiB sits ahead of a result, that much data takes **62.5 ms capped, 250 ms phone, 500 ms deep** to serialize at the configured cap alone. Those are conditional serialization times. Loss, reassembly and an existing FIFO can add delay, so a byte allowance is not a latency bound. [Same-stream repeat check](src/causal_test.rs)

**OBSERVED.** Three TCP sockets improved typical live latency and action confirmation on the lossy profiles, but did not consistently improve live p99. They also finished history later. Multiple sockets retain the common access FIFO and add independent connection and TLS state. This fixture allocates 128 KiB of TCP send buffer and 128 KiB receive buffer per socket per endpoint, so three sockets configure 768 KiB per endpoint versus 256 KiB for one, before TLS and app state. That is fixture allocation, with no kernel RSS claim. [Steady table](tables/MATRIX.md#steady-workload-median-of-12-runs-per-row) · [Socket buffers](src/tcp_engine.rs)

## Return, address change and capability selection

**SOURCE.** The paired recovery comparison starts one cold association for every arm at the same return or address-change signal and carries the prior applied cursor. The ten-second outage drops newly submitted packets; an already-propagating packet can still arrive. The interrupt is issued 50 ms before the cut, so it can be committed and still unknown when the device moves. A still-unknown result is recovered with its original ID. The separate Quinn migration arm keeps its existing streams and moves the address while discarding downlink packets to the departed address. It exercises migration with existing queued work, without a separate fresh scoped read on that association. [Return and migration driver](src/trial.rs)

**OBSERVED.** After address change, first useful was **125/200/195 ms** on capped and **625/985/1,000 ms** on phone for cold QUIC lanes / TCP window / TCP lanes. After a ten-second phone outage the same medians were **1,410/1,055/1,445 ms**. Attachment and useful view are distinct milestones. Existing-stream Quinn migration took **125/980/2,655 ms** on capped/phone/deep, versus **125/625/1,385 ms** for the corresponding cold QUIC arm. This fixture provides no general guarantee that cold reconnect beats migration. [Full recovery rows](tables/MATRIX.md#return-and-address-change-median-of-12-runs-per-row)

**OBSERVED.** With UDP silent and direct TCP reachable, the simultaneous race got an authenticated read-only TCP echo at **195 ms capped, 945 ms phone, 1,850 ms deep**. A 200 ms grace added exactly 200 ms in those cells. When UDP worked, QUIC won at **120/620/1,235 ms**. The grace suppressed a needless TCP start in the capped case, but not on the two longer paths. With both routes silenced there was no verified echo by the 6 s experiment limit. The test models path reachability and fixed propagation, with no captive portal, discovery or production authorization claim. [Race receipts](tables/MATRIX.md#read-only-reachability-race-shared-bottleneck)

**INFERRED.** Treat “authorized TCP replies and QUIC cannot complete within the route budget” as the actionable result. Silence does not distinguish a firewall from transient loss, a captive portal, a wrong address or an authentication problem. Race read-only reachability, then select one authorized attachment before running actions. Carry the same applied cursor and original action ID across transport changes. Keep production handshake and introduction choices with the owner. [Read-only race probe](src/race.rs)

## Carrier changes and middle options

- **INFERRED.** Keep numbered positions, applied cursors, stable action IDs, required cuts and generation guards above the transport. TCP needs explicit framed records, bounded partial-write admission, and reconnect handling for the socket tuple. Prioritize before handing bytes to the ordered stream. Each additional TCP lane needs binding to the same authorized attachment, independent closing, and shared per-device allowance. Transport delivery and application apply are separate. [Native TCP/TLS guard check](src/kernel_test.rs)
- **SOURCE and INFERRED.** **QUIC on UDP/443** needs a reachable machine listener there and endpoint information that names it. It can work where the path allows UDP/443 and filters other UDP ports. It cannot pass a blanket UDP block. The fixture establishes no prevalence. [RFC 9114, Section 3.1](https://www.rfc-editor.org/rfc/rfc9114.html#section-3.1)
- **SOURCE and INFERRED.** **HTTP/3 with HTTP/2 fallback** requires serving equivalent authorized session operations on the direct machine origin over h3 and TCP/TLS h2. HTTP/3 directs HTTP clients toward TCP-based HTTP when QUIC connectivity fails. A raw-QUIC app does not acquire this mapping automatically. HTTP/2 stream multiplexing still shares TCP ordering on one connection. The machine would need HTTP endpoints, stream/flow settings and the same session retry semantics. [RFC 9114, Section 3.1](https://www.rfc-editor.org/rfc/rfc9114.html#section-3.1) · [RFC 9113, Section 1](https://www.rfc-editor.org/rfc/rfc9113.html#section-1)
- **SOURCE and INFERRED.** **Secure WebSocket** needs a directly reachable machine WebSocket endpoint and a binary-record mapping. HTTP/1.1 uses Upgrade. HTTP/2 WebSockets need extended CONNECT support. WebSocket framing keeps one TCP stream's loss ordering. Multiple WebSockets on one HTTP/2 TCP connection retain the same blocking boundary. None of these choices requires Central to transport session data. [RFC 6455, Section 1.7](https://www.rfc-editor.org/rfc/rfc6455.html#section-1.7) · [RFC 8441, Section 3](https://www.rfc-editor.org/rfc/rfc8441.html#section-3)

## Deciding tables

**OBSERVED.** Steady-run medians. Live p50/p99 is per-revision application apply. Acted/known is one interrupt in each seed, with the median across 12 runs. The full table keeps all five arms, both recovery phases, matched ordered QUIC and censored values. [Complete tables and raw receipts](tables/MATRIX.md)

| Link | Arm | Live p50/p99 ms | Action acted / known ms | Archive time |
| --- | --- | --- | --- | --- |
| Capped | QUIC lanes | 30 / 45 | 30 / 60 | 9.38 s |
| Capped | TCP FIFO | 35 / 5,885 | 35 / 4,330 | 6.30 s |
| Capped | TCP window | 35 / 155 | 35 / 75 | 7.99 s |
| Capped | TCP lanes | 35 / 40 | 35 / 70 | 12.77 s |
| Capped | QUIC ordered FIFO | 30 / 2,765 | 30 / 1,155 | 3.19 s |
| Phone | TCP window | 420 / 1,305 | 170 / 510 | 31.84 s |
| Phone | TCP lanes | 215 / 1,315 | 165 / 355 | 51.91 s |
| Deep | TCP window | 1,310 / 3,140 | 325 / 1,350 | 95.35 s |
| Deep | TCP lanes | 935 / 3,205 | 360 / 960 | 127.68 s (1 incomplete) |

**OBSERVED.** 540 paired matrix rows, 32 loss/repeat controls, 38 matched-window QUIC rows, 36 migration rows, 18 standalone probes and 18 race probes completed. The renderer re-aggregated all recorded revision delays. It retained history and urgent-confirmation censoring, including deep TCP FIFO and deep native QUIC history. All four executable tests passed. Removing the action replay lookup produced the wrong outcome after native TCP reconnect, with the intended failure at exit 101. [Renderer](render.mts) · [Test receipts](tests-final.log) · [Replay guard removed](tests-remove-action.log) · [Trace](TRACE.md)

**UNRESOLVED.** The injected results are not a calibrated kernel-loss, handset latency, battery or throughput result. Real direct endpoint reachability, production authentication and introductions, and paint remain unobserved. The fallback versus unsupported choice remains open.

~~~sh
r=tmp/2026-12-04-experiments/sol-transport/round5
bash "$r/cargo-local.sh" run --release -- matrix 12
bash "$r/cargo-local.sh" run --release -- controls
bash "$r/cargo-local.sh" run --release -- matched-window 12
bash "$r/cargo-local.sh" run --release -- migration 12
bash "$r/cargo-local.sh" run --release -- race
bash "$r/cargo-local.sh" test --release
node "$r/render.mts" "$r/tables"
~~~
