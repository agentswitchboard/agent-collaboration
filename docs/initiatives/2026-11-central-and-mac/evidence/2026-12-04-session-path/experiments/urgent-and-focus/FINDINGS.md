# Focus churn and urgent repeats

**OBSERVED. Part A's bet fails as a general focus policy.** A stream born at its final rank improved Quinn's isolated packet order when the old stream was reset. It removed 1,423 old bytes and nearly all 3,000 guard bytes ahead of the first useful foreground tick, taking 28 ms instead of 35 ms. Quiche's ordinary re-rank already took 27 ms with zero preceding bytes. Under A→B→A→C churn, fresh-reset reached the final cut sooner in 2 of 20 comparisons, tied in 2, and finished later or missed the cutoff in 16. At full 32- and 64-stream grants, Quinn repeatedly had no replacement credit within the 1.3 s final focus window, even after the phone observed the resets. [Focus and stream-credit tables](tables/FOCUS.md)

**OBSERVED. Part B holds for the 100 ms repeat on the bursty phone profile and fails as a universal claim about controllers.** With no competing history, a 100 ms repeat reduced action-confirmation p99 from **1,055 to 735 ms** on Quinn BBR and **1,290 to 750 ms** on quiche BBRv2. Medians were unchanged. With history already flowing on Quinn, the same repeat moved BBR confirmation p99 only **1,575 → 1,540 ms**, while stock Cubic gave **1,195 ms**. The Router acted sooner even in that loaded BBR case, **905 → 280 ms at p99**. The confirmation and first window still needed downlink service. [Urgent trials](tables/URGENT.md) · [Backlogged sensitivity](tables/BUSY.md)

## What changes in the design

- **INFERRED.** Keep a usable, already-open focused lane where possible. Use a freshly ranked lane to clear known stale sender work only when there is stream credit and a valid applied cursor. Charge already handed work separately from the extra datagrams or streams created during a transition. At a full Quinn grant, relying on a single reset to buy a replacement can strand the view. Give the transition real stream headroom or an already-authorized reusable lane. [Native packet order](tables/native-order.csv) · [Credit control](tables/credit.csv)
- **INFERRED.** Give a repeated interrupt exactly the same device/session/turn/action scope and return the original outcome before attempting another effect. Budget the outcome path too. A better uplink p99 matters even if the phone confirmation is still late, and these are separate measurements. One additional copy has value when the spacing outlasts likely fades. A copy inside the same fade or behind the same access queue spends bytes with little or no gain. [Action and view fixture](src/urgent.rs) · [Loss and queue controls](tables/URGENT.md)
- **INFERRED.** A receipt-gated repeat is a candidate for longer or uncertain fades. It saves work on a clear path and may hedge a lost first copy before reliable fallback. It can also deliver the action earlier while making the tail of the known outcome worse. Keep the deadline tied to the original scoped input and use the current route's timing. The tested deadline was a fixed fixture value of two propagation delays plus 40 ms. [Conditional release](src/urgent.rs)
- **OBSERVED.** A separate lateral control put the matching focus generation and cursor in the already-needed interrupt envelope. It saved 32 application bytes, lowered median attempted wire use by 34 B on Quinn BBR and 35 B on quiche BBRv2 on the phone profile, and left those p99s unchanged. This fits only when both intents share the authorized session and generation. The experiment also kept standalone focus available. [Bundle encoding](src/urgent_wire.rs) · [Measured bundle rows](tables/URGENT.md)

## Part A · What the focus program measured

**SOURCE.** Both engines used Cubic. The packet pump used 25 ms one-way delay and a 64 KiB queue per direction. I ran 256 KiB/s and 10 MiB/s versions of the same app trace. The machine's old foreground was continuously offered work and had handed over 12 KiB before the first intent in every retained cell. A middle-ranked guard stream stayed active. One emitted downlink packet of at least 500 B after the first expected focus admission was dropped. Its logical QUIC frames could differ across policies. The more crowded 256 KiB/s cells also had logged FIFO drops. The faster cells isolate the same policy comparison with fewer or zero FIFO drops. [Focus driver](src/focus.rs) · [Link rules](src/link.rs)

**SOURCE.** The phone changed focus A→B→A→C at 100 ms intervals. Its interest datagrams carried the actual applied position. Re-rank promoted the existing stream. The fresh policies demoted abandoned lanes, opened the new stream at its final rank before writing, and replayed from a receiver-confirmed position. One reset obsolete streams. The other finished them and let admitted bytes drain. “First” is the first valid advancement of that session after local intent, including already useful packets in flight. “Current” is a 4,096-byte contiguous advance past that intent's applied position. B and the return to A are observed until the next focus. C has a 1,301 ms window. The additional assigned-lane and submitted-frontier columns separate inherited progress from progress attributable to the new assignment. The current cutoff is a fixture milestone, with no UI paint or moving-head claim. [Raw phase receipts](tables/focus-final.csv)

**OBSERVED.** The two focus passes each ran 60 cells and captured 180 phase rows. At four sessions on the shared link, reset reduced the amount of retired-stream payload still received from **75,264 to 47,616 B** on Quinn and **76,800 to 49,152 B** on quiche versus draining. Duplicate semantic payload on the new-stream paths was **6,144 → 4,096 B** and **8,192 → 7,168 B** respectively. Re-rank introduced no overlapping replay in those cells. Retirement is a sending boundary. Some late bytes still advanced a cached session and could be useful after another switch. The actual duplicate byte counter isolates bytes already covered at the receiver. [Raw payload accounting](tables/focus-final.csv)

**SOURCE.** Quinn's `set_priority` changes the stream's priority value. The existing queue entry can keep its earlier ranking until selected. A fresh stream enters with its new rank. Raw quiche rekeys waiting streams in `stream_priority`, so an existing promoted stream can be selected ahead of a formerly higher stream without replacing it. The independent native control admitted exactly 3,000 B on each of old, guard and target before the change. The first foreground tick includes any bytes delivered in that same millisecond. [Native control](src/credit.rs) · [Quinn cached priority finding from the paired audit](../../sol-quiche/tables/protocol-probes.md) · [Raw quiche stream priority](../round2/vendor/upstream/quiche/src/lib.rs#L6317)

**SOURCE and OBSERVED.** Quinn 0.11.12/proto 0.11.19 counts open unidirectional streams at the receiving endpoint. A receiver can consume a reset and free local state before the sender learns about reusable credit. Its `queue_max_stream_id` at `quinn-proto/src/connection/streams/state.rs:879–886` sends `MAX_STREAMS` after the available credit increment is **greater than one eighth of the concurrency target**. At full limits of 32 and 64, this means **5 and 9** observed retirements, respectively. Below those points, both FIN and reset failed to permit one replacement during the 600 ms isolated observation. Exactly 5 or 9 returned credit in **52 ms**. Raw quiche sends credit after any retirement when it is already at full use, and permitted one replacement in **52 ms** at both limits. The focus receipts carry Quinn's peak and ending receiver count, quiche's minimum and ending sender headroom, and both receivers' observed retirement count. [Credit source for quiche](../round2/vendor/upstream/quiche/src/stream/mod.rs#L814) · [Isolated retirement receipts](tables/credit.csv)

## Part B · What the urgent program measured

**SOURCE.** Each seed starts a fresh protocol connection and warms it for 3.5 virtual seconds before impairment. There are 240 seeds for every policy/controller on each primary profile. The simulated phone is 150 ms ±30 ms one way, 256 KiB/s and 5% lost time in seeded 55 ms blocks. The deep profile is 300 ms ±60 ms, 128 KiB/s and 10% in seeded 125 ms blocks. Adjacent dropped blocks merge. Both have a 64 KiB per-direction queue. The loss mask is keyed by time, direction and seed, so inserting copies does not move the fades. Jitter samples are keyed by packet ordinal. The pump has 5 ms resolution. Current results use the same pinned Quinn and raw quiche clock injection as Round 2. [Reproducible profiles](src/urgent.rs) · [Loss and timing implementation](src/link.rs)

**SOURCE.** The phone sends the scoped interrupt and focus intent. The Router applies the interrupt once, emits its original outcome reliably, and answers focus with the first useful window. The window is itself eligible for a copy under the selected policy. All policies share a reliable fallback for unresolved work at four propagation delays plus 120 ms, and the same **768 B urgent datagram payload allowance per exchange**. Spare budget stays spare except in the explicit price-matched control. One+pad30 sends equal-sized, non-useful padding in the slots where two30 would repeat; both spent 576 B at the median. Differences in loss and reliable recovery produce different actual wire bills. Wire figures count engine-submitted IP/UDP bytes in both directions and include tail-drop attempts. They do not count the external flow used to fill the queue. [Budget and fallback](src/urgent.rs) · [Link accounting](src/link.rs)

**OBSERVED.** With a 170 ms imposed fade or a sustained full FIFO for the first 210 ms, every ordinary early repeat was lost and the reliable fallback carried the action. Over these 20-seed diagnostics, Quinn BBR's median confirmation stayed 1,020 ms while its median attempted wire cost rose from 920 to 1,367 B for 100 ms repeat. With 240 ms of already serialized debt and a viable queue, both stacks confirmed at 550 ms with or without the repeat. The later receipt-gated copy fires after those imposed holes and therefore helped there. [Forced fade, overflow and queued-debt rows](tables/URGENT.md)

**OBSERVED.** The 2+1 scheme sent two data shards and an XOR parity shard at 0/10/30 ms. The checksum check rejected corrupt reconstruction, and either data half reconstructed with one data shard plus parity. This delivered no better phone medians or p99s than the best whole-message repeat. On the deepest unloaded quiche BBRv2 case it beat single-copy confirmation p99 (3,875 versus 4,345 ms), with a slower median (655 versus 635 ms). The small urgent objects normally make one whole packet cheaper than a reconstruction dependency. [Shard checks](src/urgent_wire_test.rs) · [Parity rows](tables/URGENT.md)

**OBSERVED.** Receipt gating often spent only the single-copy budget at the median on the phone profile. On the deep profile it reduced known-action p99 to 2,415 ms on Quinn BBR and 2,495 ms on quiche BBRv2. On the unloaded phone, Quinn BBR's acted p99 improved 895 → 525 ms while known p99 regressed 1,055 → 1,305 ms. A backlogged return path can cause the hedge to fire even when the first action reached the machine, because the receipt has yet to return. The 200-seed busy tests put up to 512 KiB of history on the same connection's low-ranked stream, established that every run had background data admitted before wake and consumed afterward, and recorded the full aggregate attempted wire volume. That volume includes history and varying observation times. [Idle comparison](tables/URGENT.md) · [Busy comparison](tables/BUSY.md)

## Executable safety and proof boundary

- **OBSERVED.** All ten guarded tests passed. Guarded focus tests held an out-of-order hole without displaying it, filled it from repair, and removed already covered replay bytes. The corresponding guard removal failed separately at both assertions. It also failed the real QUIC focus matrix's final content equality on both stacks. Both guarded wire stacks processed two identical interrupt copies, performed exactly one synthetic effect, and returned the original outcome. Removing the action-ID guard failed on both at the duplicate-effect/original-outcome assertion. An otherwise valid checksum did not authorize a different intended turn. [Guarded suite](test-guarded.log) · [Position guard removed](test-focus-removed.log) · [Action guard removed](test-action-removed.log) · [Wire focus guard removed](tables/focus-mutated.log)
- **UNRESOLVED.** The fixtures use awake, synthetic endpoints and an in-memory action ledger. They measure application- and gateway-visible receipt boundaries, with no durable Router transaction, actual interrupt against a provider, mobile OS notification, or TUI paint. The active-queue workload is one synthetic history stream, not a handset uplink measurement. A lost result after Router crash still needs the durable-outcome contract from Round 2.
- **OBSERVED.** The primary report aggregates 25,920 urgent rows and 9,600 backlogged rows, each with exactly one observed action execution. It also includes 180 focus phase rows plus 180 repeats, 24 credit controls, and six native priority controls. The focus receipt and urgent renders retain censored outcomes and exact sample counts. The 20-seed forced controls show reported maxima rather than a population p99. [Rendering source](render.mts) · [Trace](TRACE.md)

## Deciding tables

### A · Focus C and peer credit

**OBSERVED.** Times are first/current in ms on the 256 KiB/s link. The two short focus windows keep their separate rows in the full matrix. Dash means the measured phase ended before the required state. [Full focus matrix](tables/FOCUS.md)

| Engine and live sessions / peer grant | Re-rank | Fresh and reset | Fresh and drain |
| --- | --- | --- | --- |
| Quinn 4/32 | 37 / 164 | 43 / 168 | 43 / 174 |
| quiche 4/32 | 52 / 180 | 58 / 190 | 58 / 190 |
| Quinn 32/32 | 21 / 290 | 21 / — | 21 / — |
| quiche 32/32 | 8 / 309 | 8 / 538 | 8 / 368 |
| Quinn 32/64 | 21 / 290 | 21 / 311 | 21 / 311 |
| quiche 32/64 | 8 / 309 | 8 / 317 | 8 / 317 |
| Quinn 64/64 | 349 / 591 | — / — | 370 / — |
| quiche 64/64 | 24 / 537 | 24 / 508 | 24 / 508 |

| Full peer grant | One retirement observed | At one-eighth | Above one-eighth |
| --- | --- | --- | --- |
| Quinn 32 | No replacement by 600 ms | 4, no replacement | 5, 52 ms |
| Quinn 64 | No replacement by 600 ms | 8, no replacement | 9, 52 ms |
| quiche 32 or 64 | 52 ms | 52 ms | 52 ms |

### B · Median and p99 at the application boundary

**OBSERVED.** These are the 240-seed BBR-family rows with no co-scheduled history. “Window” includes the focus request leg. Focus-at-Router timings are in the full tables. Median attempted wire bytes include both directions. [All three controllers and budget controls](tables/URGENT.md)

| Stack and link | Policy | Acted p50/p99 ms | Phone knows p50/p99 ms | Window p50/p99 ms | Median attempted wire B |
| --- | --- | --- | --- | --- | --- |
| Quinn phone | One | 155/895 | 310/1055 | 310/1055 | 592 |
| Quinn phone | Two 10 ms | 155/890 | 310/1050 | 310/1040 | 1039 |
| Quinn phone | Two 30 ms | 155/890 | 310/1040 | 310/1035 | 1082 |
| Quinn phone | Two 100 ms | 155/280 | 310/735 | 310/435 | 1099 |
| Quinn phone | 2+1 parity | 170/895 | 330/1045 | 340/1060 | 1127 |
| Quinn phone | Receipt hedge | 155/525 | 310/1305 | 310/985 | 592 |
| quiche phone | One | 155/900 | 320/1290 | 310/1290 | 699 |
| quiche phone | Two 10 ms | 155/900 | 320/1240 | 310/1240 | 1147 |
| quiche phone | Two 30 ms | 155/885 | 320/1275 | 310/1275 | 1147 |
| quiche phone | Two 100 ms | 155/275 | 320/750 | 310/440 | 1152 |
| quiche phone | 2+1 parity | 170/905 | 335/1265 | 345/1265 | 1232 |
| quiche phone | Receipt hedge | 155/515 | 320/1035 | 310/690 | 699 |
| Quinn deep | One | 310/1675 | 610/3395 | 610/3395 | 582 |
| Quinn deep | Two 100 ms | 310/1630 | 610/2560 | 610/1960 | 1089 |
| Quinn deep | Receipt hedge | 310/985 | 610/2415 | 610/1325 | 727 |
| quiche deep | One | 305/1685 | 635/4345 | 615/4345 | 699 |
| quiche deep | Two 100 ms | 305/1665 | 635/3880 | 615/2530 | 1206 |
| quiche deep | Receipt hedge | 305/985 | 635/2495 | 615/1320 | 818 |

**SOURCE.** Reproduce from the repository root. The shell wrapper uses the pinned Round 2 quiche clock adapter and static BoringSSL build, and the repository's signed Cargo runner. The tables contain the full per-seed receipt.

```sh
round=tmp/2026-12-04-experiments/sol-transport/round3
bash "$round/cargo-local.sh" run --release -- focus
bash "$round/cargo-local.sh" run --release -- credit
bash "$round/cargo-local.sh" run --release -- native-order
bash "$round/cargo-local.sh" run --release -- urgent quinn bbr 240 all
bash "$round/cargo-local.sh" run --release -- urgent-busy quiche bbr2 200 deep
bash "$round/cargo-local.sh" test --release -- --nocapture
REMOVE_FOCUS_GUARD=coverage bash "$round/cargo-local.sh" test --release focus::tests
REMOVE_URGENT_GUARD=action bash "$round/cargo-local.sh" test --release urgent::tests
node "$round/render.mts" "$round/tables"
```
