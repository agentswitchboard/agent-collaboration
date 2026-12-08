# Isolated protocol probes

## Focus under saturation

**OBSERVED.** The raw quiche Cubic probe queued both live streams, then filled the remaining shared allowance with the old high lane. The promoted stream already held 3,000 B and showed zero capacity for a new write at the flip. Re-keying made the first eligible packet carry 1,161 new-lane bytes in both layouts. No old-lane or intermediate-lane bytes preceded it. This fixes packet choice once both streams are already admitted. It gives no wall-delivery bound for a full path. [Raw quiche receipt](raw-probes-v4.log)

| Probe | Old stream bytes before newly preferred | Intermediate stream bytes before newly preferred | Time to preferred observed |
|---|---:|---:|---:|
| quiche, 9,000 B old lane, no guard | 0 | 0 | First eligible packet |
| quiche, 6,000 B old lane, 3,000 B guard | 0 | 0 | First eligible packet |
| Quinn, shaped 25 ms one way and 2 ms packet spacing, no guard | 1,297 | 0 | 28.13 ms raw |
| Quinn, same path with 6,000 B guard | 1,297 | 6,000 | 36.71 ms raw |

**OBSERVED.** I opened the other Sol's guarded and unguarded Quinn probe, its controlled write/wake route, and the rerun receipt. The Quinn iteration opened and primed the streams, queued 6,000 B on each participating stream, and changed both priorities before allowing their queued data through the measuring relay. There is a timer limitation on the difference between the two raw elapsed times. The byte/selection result stands. The quiche packet pump and Quinn physical relay cannot resolve a wall-time head-to-head. [Quinn probe](../../sol-priorities/code/quinn-probes/src/main.rs#L118) · [Rerun and timer receipts](../../sol-priorities/tables/probes.md#rerun-after-the-passing-matrix-preflight--cubic)

## Refusal, wake order and retained data

| Probe | Outcome |
|---|---|
| quiche flow window | **OBSERVED.** Bulk wrote all 8,192 B. Urgent `stream_send` returned `Done`. Device application read all bulk while the sender still refused urgent. The MAX_DATA round trip exposed `writable() = [urgent, bulk]`; urgent admitted all 6 B. [Receipt](raw-probes-v4.log) |
| quiche transport window | **OBSERVED.** The other Sol's Cubic probe exhausted 12,000 B congestion-based admission. It had no ordinary writable stream and refused urgent. When feedback returned, `stream_writable_next()` yielded urgent. Local 47 µs raw. With a deliberate 50 ms hold of flow-credit feedback, admission measured 50.08 ms. [Rerun](../../sol-priorities/tables/probes.md#rerun-after-the-passing-matrix-preflight--cubic) |
| Quinn local send window | **OBSERVED.** Controlled waiting futures shared a full 8,192 B buffer. With the two induced registration orders, their wake order reversed. Under the shaped relay, urgent admitted in 62.07 ms when polled first. When bulk refilled all 8,192 B first, urgent admitted in 124.20 ms. This demonstrates the permitted extra feedback round. [Probe and receipts](../../sol-priorities/tables/probes.md#rerun-after-the-passing-matrix-preflight--cubic) |
| quiche refreshed admission | **OBSERVED.** With 12,000 B cwnd and 12,000 B already queued, urgent was refused. An inbound authenticated packet reopened 12,000 B of admission even though the forward sender had flushed nothing. Three such inbound packets permitted 48,000 B pending at 0 B in flight. **SOURCE.** `update_tx_cap()` refreshes from cwnd room and the remaining peer flow credit without subtracting `tx_buffered`. Each write debits that allowance only until a refresh. [Observed](raw-probes-v4.log) · [Pinned capacity source](https://github.com/cloudflare/quiche/blob/499e8a28828880b43b9c1b4d4a8f9a85c5a98e39/quiche/src/lib.rs#L9174-L9183) |
| quiche stream beside datagrams | **OBSERVED.** With 9,000 B on a rank-0 stream and six queued 900 B datagrams, the first six payload packets were D/S/D/S/D/S. **SOURCE.** Quinn instead tries fitting DATAGRAMs before STREAM in each data packet. [Raw quiche](raw-probes-v4.log) · [Quinn picker](https://github.com/quinn-rs/quinn/blob/quinn-proto-0.11.19/quinn-proto/src/connection/mod.rs#L3345-L3417) |

## Ten-second outage

**OBSERVED.** Values are the application first-datagram delay from virtual return. These use the same application schedule and 25 ms path. Packetization, pacing and CCA implementation differ between stacks. The Quinn values were checked against the original retained probe and trace. The quiche values use its raw packet pump with protocol time injection. A dash denotes no RTT sample above 100 ms before delivery. [quiche raw results](raw-probes-v4.log) · [Quinn results and trace](../../sol-transport/FINDINGS.md#the-cap-outage-stall)

| Application offer and cutoff | Quinn BBRv1 delay | quiche Cubic delay / first high SRTT | quiche BBRv2 delay / first high SRTT |
|---|---:|---:|---:|
| 1,160 B, reverse every 20 ms | 9,847 ms | 3,812 ms / 1,761 ms | 220 ms / — |
| 138 B, reverse every 20 ms | 25 ms | 141 ms / — | 618 ms / 1,362 ms |
| 1,160 B, shallow outgoing queue | 9,847 ms | 3,792–3,812 ms / 1,759–1,761 ms | 220 ms / — |
| 1,160 B, no reverse app traffic | 953 ms | 9,462 ms / 2,467 ms | 344 ms / 1,325 ms |
| 1,160 B, return one second earlier | 9,767 ms | 918 ms / — | 390 ms / 1,208 ms |
| 1,160 B, first 50 ms of reverse packets cut | 9,937 ms | 3,792 ms / 1,759 ms | 220 ms / — |

**OBSERVED.** In Quinn's principal case a newly advancing ACK at return +45 ms took SRTT to about 1,296 ms and reset the PTO count. The sender lacked room for ordinary data, with the next probe at +9,822 ms. In quiche BBRv2's principal case a PTO occurred at +135 ms and the datagram was delivered without a high SRTT sample. Quiche Cubic and other BBRv2 variants did inflate SRTT. In those cases that sample preceded ordinary packet emission by 25 ms or less in this trace, with data able to follow before the new PTO. Cubic/no reverse spent 9.4 s waiting before its high RTT sample, a long outage tail with a different timing sequence. **INFERRED.** A faster result on one schedule does not establish immunity to late-ACK recovery gaps. Resolve the version choice using actual resume traces in addition to whichever carrier wins under steady demand. [Raw traces](raw-probes-v4.log) · [Quinn causal trace](../../sol-transport/quinn-pto-trace.log)

**OBSERVED.** An independent rerun of the same binary returned exit 0. Focus, admission, and packet-type order repeated exactly. The application delivery times repeated except for the 20 ms Cubic shallow-case range above. A few packet byte counters varied. This checks the mechanism and the principal contrast across two TLS connections per case, with no claim of a bit-identical wire trace. [Rerun](raw-probes-repeat.log) · [Local load](raw-repeat-load.log)
