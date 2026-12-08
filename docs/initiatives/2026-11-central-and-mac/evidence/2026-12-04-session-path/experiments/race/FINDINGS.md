# Race a fresh connection against the stalled one

**OBSERVED. The bet holds for the severe same-path stall and fails as a universal policy.** After the 10 s outage, Quinn BBR needed 10,967 ms to restore a useful view and cover the wake cut. A cold race took 100/100 ms, and a resumed race took 50/58 ms. Raw quiche BBRv2 already recovered in 462/462 ms, but the same races took 100/159 and 51/142 ms. Both beat stock recovery with Reno, Cubic and the tested BBR implementation in each stack on that schedule. After a 100 ms outage, the old path was useful in 25–30 ms. With an existing 4 s queue, both contenders waited. The extra handshake delayed catch-up in the short-outage queue case. [Full matrix](tables/MATRIX.md)

**OBSERVED.** The attachment model passed the forced late-reply, lost-action and overlapping-text tests on both actual QUIC packet paths. Deleting each guard failed the same assertion on both libraries. Closing the losing phone connection did not guarantee remote closure. After a hard address change, both BBR-family servers still had their old connection open two seconds after catch-up. [Guarded tests](test-guarded-final.log) · [Quinn receipts](tables/final/quinn-bbr.csv) · [quiche receipts](tables/final/quiche-bbr2.csv)

## What changes in the design

- **INFERRED.** Reopen a small, independent view and replay from the last applied cursor. Use one bounded fresh candidate when the reachable route changes or the old attachment fails to advance. Keep the old path eligible while it is making correct progress. A pure race must be priced against the shared link and device budget. The fixture's first useful window and its completed catch-up are separate milestones, and an old preview winning by a few milliseconds can leave slower catch-up. [Round 7, rows 2, 5, 8 and 9](../../../practices-research/2026-12-04-breadth/challenger/ROUND-7.md)
- **INFERRED.** Commit exactly one attachment generation at the consumer. Send cancellation as a best-effort cleanup, and let the Router fence old work when the winning generation is admitted or its old lease expires. The Router owns a scoped action outcome keyed by authenticated device, session, intended turn and original action ID. Reconcile by that ID after an uncertain reply. The text cursor proves which bytes can be skipped when a replacement overlaps. In the fixture these are three independent guards. [Attachment reducer](src/attachment.rs) · [Packet-path safety tests](src/wire_safety_test.rs)
- **INFERRED.** A successful migration can carry a fresh scoped read on the old TLS association. Try that as an old-path candidate when the OS makes a new address available. A new stream can deliver useful state while an older reliable stream still has a missing prefix. The resumed race remains the fastest complete catch-up in the main cells here, and the fresh stream on the migrated association ties or beats the cold race to the first useful window in some cells. [Old-connection diagnostics](tables/MATRIX.md#old-connection-diagnostics)
- **INFERRED.** Limit optional 0-RTT data to replayable, authorized reads. The test reused a valid ticket and the same certificate trust. It sent the interest and offset in early data, with no action execute on that path. Keep irreversible actions behind a confirmed association and recover known outcomes by their original ID. A declined early-data handshake needs a tested read retry policy before use in the product. [Quinn TLS configuration](src/quinn_engine.rs) · [Raw quiche TLS configuration](src/quiche_engine.rs)

## How the comparisons were made

**OBSERVED.** 420 primary cells across Quinn 0.11.12/proto 0.11.19 and raw quiche 0.30.1, three congestion controllers per library, ten schedules and seven arms. An additional 112 rows repeat four deciding schedules twice on each BBR-family pair, and 18 rows test the old association. Quinn uses protocol Instants. The published quiche crate at `b364fdfee3799d8c469d5cd8f5693fafb420a466` is copied with injected monotonic clock calls and no recovery-algorithm changes. Its pacing deadlines drive the same packet pump. A separately signed actual UDP loopback test exercised `quinn::Endpoint::rebind` and the server observed the new peer port while the original stream continued. [Build hashes](input-hashes.txt) · [Trace](TRACE.md) · [Public socket test](src/socket_rebind_test.rs)

**SOURCE.** Both contenders have 25 ms one-way propagation, the same offered source, the same server certificate trust, and the same rate schedule. There are 5 bytes of ordered output per 3 ms and a rolling 1,160-byte datagram per 20 ms after blackout starts. The fresh candidate resends the generation and last applied position. The Router puts the 256-byte current window first and the ordered replay to its captured cut immediately after it. “Useful” requires a validated window at or beyond the wake cut. “Current” requires gap-free content through the fixed authoritative wake cut. The clock starts at simulated route return, with the app immediately awake. Byte counts are UDP payloads submitted by the engines in both directions, including lost and closing packets and excluding IP/UDP headers. Counters continue until two seconds after catch-up or the 30 s censor boundary. Selected path addresses and the per-device attachment policy are fixture inputs. [Packet and consumer path](src/experiment.rs)

**OBSERVED.** The Quinn main stock arm reproduces the previous first large datagram at 9,847 ms and smoothed RTT of 50 ms → 1.296 s. That first datagram carried an older cut, so the useful/current metric is 10,967 ms. Raw quiche BBRv2 returned its first large datagram at 158 ms in this fixture, ahead of 462 ms for useful/current. The challenger reported 220 ms for its separately built quiche probe. The two figures use different fixtures and neither measures a phone UI. Across the main three repetitions, the Quinn BBR and quiche BBRv2 useful/current values in the main table were stable. [Repetitions](tables/MATRIX.md#repetitions)

## Main outage and the cases where the race loses

**OBSERVED.** Times are useful/current in milliseconds after return. “Reverse cut” disables the returning application confirmations that carried the late ACK on the main schedule and drops the first 1.1 s of reverse traffic for both candidates. It suppresses the original late ACK opportunity and also forces the fresh connection to retry its initial flight. Quinn BBR stock retained its pre-outage 50 ms peak smoothed RTT through its useful result in that cell. “Hard address” removes the old local IP. “Migration” actively moves the old connection. “One attachment” lets TLS complete and rejects the application attachment. Dashes indicate censoring at 30 s. [Every arm and seed](tables/MATRIX.md)

| Case | Stack | Stock | Phone probe | Rebind or migrate | Cold race | Resumed race |
| --- | --- | --- | --- | --- | --- | --- |
| Main 10 s | Quinn BBR | 10,967 / 10,967 | 10,967 / 10,967 | 438 / 438 | 100 / 100 new | 50 / 58 new |
| Main 10 s | quiche BBRv2 | 462 / 462 | 462 / 462 | 468 / — | 100 / 159 new | 51 / 142 new |
| Short 100 ms | Quinn BBR | 25 / 79 | 25 / 79 | 25 / 100 | 25 / 79 old | 25 / 79 old |
| Short 100 ms | quiche BBRv2 | 30 / 82 | 30 / 82 | 30 / 81 | 30 / 82 old | 30 / 82 old |
| Short 2 s | Quinn BBR | 25 / 81 | 25 / 81 | 25 / 100 | 25 / 81 old | 25 / 81 old |
| Short 2 s | quiche BBRv2 | 131 / 131 | 131 / 131 | 303 / — | 100 / 100 new | 51 / 51 new |
| Long 12 s | Quinn BBR | 13,795 / 13,795 | 13,795 / 13,795 | 411 / 411 | 100 / 100 new | 50 / 61 new |
| Long 12 s | quiche BBRv2 | 2,696 / 2,696 | 2,691 / 2,691 | 497 / — | 100 / 167 new | 51 / 151 new |
| Reverse cut | Quinn BBR | 5,881 / 5,881 | **1,400 / 1,400** | 1,445 / 1,445 | 3,097 / 3,097 new | 3,147 / 3,147 new |
| Reverse cut | quiche BBRv2 | 6,265 / 6,265 | 6,256 / 6,256 | 10,535 / 15,138 | 3,102 / 3,163 new | 3,149 / 3,209 new |
| Hard address | Quinn BBR | — / — | — / — | 3,715 / 3,715 | 100 / 100 new | 50 / 100 new |
| Hard address | quiche BBRv2 | — / — | — / — | 468 / — | 100 / 159 new | 51 / 142 new |
| Full queue, short outage | Quinn BBR | 4,030 / 5,309 | 4,030 / 5,309 | 4,030 / 5,110 | 4,030 / 5,330 old | 4,030 / 5,326 old |
| Full queue, short outage | quiche BBRv2 | 4,030 / 4,183 | 4,030 / 4,182 | 4,030 / 4,201 | 4,030 / 4,204 old | 4,030 / 4,209 old |
| One attachment | Quinn BBR | 10,967 / 10,967 | 10,967 / 10,967 | 438 / 438 | 10,967 / 10,967 old | 10,967 / 10,967 old |
| One attachment | quiche BBRv2 | 462 / 462 | 462 / 462 | 468 / — | 462 / 462 old | 462 / 462 old |

- **OBSERVED.** With a 100 ms outage, opening fresh and closing old at wake gave 100 ms to useful on both stacks, versus 25 and 30 ms on stock. Racing kept the old result and spent 1,200 B (Quinn) or 4,800 B (quiche) on the cold candidate by that time. With the 4 s queue and the 100 ms outage, those candidate costs were 11,372 and 11,581 B. Catch-up took about 21 ms longer than stock on both stacks in the primary rows and also lagged stock in both repetitions.
- **OBSERVED.** Adding the same queue to the main 10 s outage put the cold race at 4,085/4,151 ms on Quinn and 4,090/4,404 ms on quiche. A fresh controller skips the stuck flight, and the four seconds of pre-existing serialization debt still apply. A terminal boot with the old route gone therefore depends on which network path the fresh association can reach.
- **OBSERVED.** With one allowed attachment, cold failed to replace old and cost the candidate 6,999 B on Quinn or 6,627 B on quiche. Eagerly closing old at wake left no useful result for 30 s. In the reverse-cut cells for all six controllers, the client attempted early interest, the TLS session resumed, and the Router processed the interest only after establishment. Resumption was about 50 ms slower than cold in those cells. The test has no requirement that a resumed TLS handshake always uses successfully delivered early application data. [Decision cases](tables/MATRIX.md) · [Scope and bytes](tables/final)

## Bytes and the losing connection

**OBSERVED.** The main result below gives total UDP payload submitted before the selected view first became useful, separately for the old and candidate associations. It then gives traffic submitted and received from the losing association after selection, aggregating both directions. The next section distinguishes intentionally held application events from on-wire late delivery. [Quinn rows](tables/final/quinn-bbr.csv) · [quiche rows](tables/final/quiche-bbr2.csv)

| Main schedule | First useful/current ms | Old B + candidate B through first useful | Loser submitted / delivered B after selection |
| --- | --- | --- | --- |
| Quinn stock | 10,967 / 10,967 | 133,284 + 0 | — |
| Quinn cold race | 100 / 100 | 259 + 24,362 | 39 / 89 |
| Quinn resumed race | 50 / 58 | 159 + 19,340 | 39 / 89 |
| quiche stock | 462 / 462 | 111,533 + 0 | — |
| quiche cold race | 100 / 159 | 0 + 20,013 | 39 / 39 |
| quiche resumed race | 51 / 142 | 0 + 11,084 | 39 / 39 |

**OBSERVED.** Both main cold losers closed at the phone and Router. When the old address was unusable, the phone closed its loser locally and the Router side remained open at the observation boundary. It emitted 2,430 additional UDP payload bytes in the Quinn cold case, and 1,286 in the quiche cold case, all undelivered. On a surviving NAT port change, Quinn's cold loser submitted 12,227 B after selection and 23,892 B reached one of its endpoints, including work already in flight. A held old transport reply still reached the generation fence in every new-win primary cell and was rejected. [Quinn losing-route counters](tables/final/quinn-bbr.csv) · [quiche losing-route counters](tables/final/quiche-bbr2.csv)

## Safety checks and positive controls

**OBSERVED.** Both real-protocol fixtures sent the original action on the old connection, executed it once in the simulated Router and held its reply at the phone's consumer boundary. The second association retry had the same device, session, turn and action IDs, and the original outcome was its first observed reply. The late old response carried a greater, otherwise valid cut (352 after 320), so a freshness check alone would let it replace the active view. The overlap replay restarted at 170 with 200 B already applied. The final byte sequence was exactly source offsets 0–330. The overlap injection is at the consumer of the received preview, while the transport and two submissions are real. [Test driver](src/wire_safety_test.rs)

| Guard removed | Expected wrong behavior observed | Receipt |
| --- | --- | --- |
| Generation | Both stacks accepted the losing reply and advanced visible cut from 320 to 352 | [2 failed, exit 101](test-remove-generation.log) |
| Scoped action ID | Both stacks executed twice and returned 9002 in place of 9001 | [2 failed, exit 101](test-remove-action.log) |
| Applied-position overlap | Both stacks appended duplicate text after the switch | [2 failed, exit 101](test-remove-coverage.log) |
| All guards present | Both stacks and three focused checks passed, plus the signed UDP rebind check | [6 passed, exit 0](test-guarded-final.log) |

**UNRESOLVED.** The action ledger is in memory and sits inside the experiment Router. It does not establish durable exactly-once effects across Router crash, database commit failure, retention expiry or an action that delegates changes to another process. The old and new protocol peers are virtual. This does not establish mobile OS path notification latency, server auth handover, effective lease duration, battery cost, or TUI paint. [Ledger and key](src/attachment.rs) · [Scope of simulator](src/experiment.rs)

## Can the old connection recover more cheaply?

- **SOURCE.** Quinn exposes `Endpoint::rebind` at `quinn-0.11.12/src/endpoint.rs:243–270`. The driver swaps sockets and calls proto `local_address_changed` at `src/connection.rs:1099–1103`. The virtual arm executes that protocol path with a changed source address. The same-IP IPv4 server migration clones the prior controller and RTT, but starts new path in-flight accounting. Another IP creates new path state. This explains how port rebind can help without resetting smoothed RTT. `Connection::rtt()` exposes an observation and `TransportConfig::initial_rtt` is a configuration input. The source has no public live RTT reset. The proto `ping()` schedules normal ack-eliciting traffic, and the high-level Quinn handle exposes no direct PING call. The negotiated immediate-ACK frame in the proto loss probe is internally scheduled. A phone PING primarily samples the phone's send path. The Router needs a new downlink packet acknowledged to improve its own RTT sample. [Quinn adapter](src/quinn_engine.rs) · [Public socket check](src/socket_rebind_test.rs)
- **SOURCE.** Raw quiche exposes `send_ack_eliciting`, `probe_path` and `migrate_source`. These schedule a ping or select a path and need valid route/CID state. It has `Config::set_initial_rtt` and `set_max_ack_delay`, with no public live RTT reset or explicit Immediate ACK API in the pinned source. A normal ping still goes through packet building and congestion. tokio-quiche has a fixed local address in `quic/io/worker.rs:752–762`, and `quic/mod.rs:144–146` restricts the client to one connection per socket. The latter permits a fresh candidate on a separate socket. The raw tests verify neither migration nor the race through the wrapper's I/O. [Raw quiche API](vendor/upstream/quiche/src/lib.rs#L6890) · [Wrapper migration limit](../../sol-priorities/code/upstream/quiche-499e8a28828880b43b9c1b4d4a8f9a85c5a98e39/tokio-quiche/src/quic/io/worker.rs#L752) · [Wrapper socket limit](../../sol-priorities/code/upstream/quiche-499e8a28828880b43b9c1b4d4a8f9a85c5a98e39/tokio-quiche/src/quic/mod.rs#L144)
- **OBSERVED.** On the main schedule, neither phone PING nor an externally triggered Router-side PING advanced the first useful result on either stack. Quinn's aggressive peer ACK request (threshold 0, 1 ms delay) took 11,639 ms rather than 10,967. Reducing raw quiche's advertised max ACK delay to 1 ms took 623 ms rather than 462. Across neighbouring schedules those settings sometimes helped. In the Quinn reverse-cut case the phone probe and address rebind were faster than the fresh race. This cell establishes a schedule dependency, with packet-by-packet cause of the phone-probe improvement still open. [Main and neighbouring controls](tables/MATRIX.md)
- **OBSERVED.** In raw quiche, active migration on the main schedule gave a useful preview at 468 ms, while the original reliable stream was still missing its wake prefix at 30 s. A new scoped read on that same migrated connection yielded **50/301 ms** on both its main and hard-address schedules. The original stream's contiguous prefix stayed near its pre-outage offset through the trial. That demonstrates a usable new lane and a stalled old stream in this fixture. The exact recovery-frame cause remains unresolved. On Quinn, migration plus a scoped read gave **100/544 ms** in the main case. Ordinary scoped read on the unchanged Quinn association gave 9,897/11,075 ms in the main case and 1,458/1,458 ms with the reverse cut. [Old-connection diagnostic rows](tables/MATRIX.md#old-connection-diagnostics)

## Reproduce

**OBSERVED.** All six matrix commands exited 0 with 70 cells each and empty error files. The render script checks identity, receipt counts and early-read expectations. 18 diagnostic and 112 repeat cells also completed. The initial rebind test exposed a fixture lifetime error during FIN; the final functional check holds both connection handles until its two assertions complete. [Trace](TRACE.md) · [Matrix renderer](render.mts) · [Pinned local build wrapper](cargo-local.sh)

```sh
race=tmp/2026-12-04-experiments/sol-transport/round2
bash "$race/cargo-local.sh" test -- --nocapture
bash "$race/cargo-local.sh" run -- quinn bbr late-10s
bash "$race/cargo-local.sh" run -- quiche bbr2 late-10s migrate-read
REMOVE_RACE_GUARD=generation bash "$race/cargo-local.sh" test wire_safety_test -- --nocapture
node "$race/render.mts" "$race/tables"
```
