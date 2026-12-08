# Does demand-driven paging replace history hold-back?

**OBSERVED — The bet holds for paced reading on some links and fails as a general rule.** Three pages ahead served every 500 ms reading gesture on the capped path with zero edge wait, using idle-only background catch-up. Three concurrent 200-message requests delayed live text during a cold Home even with background turned off. Across three phone loss seeds, count alone gave BBR live p99s of **1.75–3.16 s in Quinn and 4.40–5.52 s in quiche**. A shared 64 KiB applied-position window brought them to **0.76–0.99 s and 0.76–0.90 s**, while taking longer to make the full history readable. [Home cells](TABLES.md#cold-home-with-and-without-a-return-to-the-tail)

- **INFERRED —** Serve OpenCode's 20- and 200-message reads from complete device-store coverage. Start ordinary reading with three pages of lookahead.
- **INFERRED —** Use a shared **64 KiB** admission limit for non-urgent bytes on the connection, including focused history during a cold Home. Let small pages pass while they fit.
- **INFERRED —** Reuse cumulative progress at a validated staged-byte boundary before page publication. Whole-page acknowledgements can stall a heavy page forever.
- **INFERRED —** Give live and control high-priority streams. Defer background fill behind demand. Fence old publication and reset obsolete responses on a known End or focus change.
- **INFERRED —** Try capped **16 KiB wire-range pulls** if avoiding progress reports is worth more request turns. Start with three shared active chunks and keep page count as a lookahead setting.

## Reading, held PageUp, and fling

**OBSERVED —** Cells show **pages advanced / gestures · edge median / worst ms · live median / p99 ms**. K = 3, independent responses with reset on End, idle background, no applied budget, seed 29. The edge timer starts with the first gesture waiting for the next page. It ends when the complete page is locally usable. Further keys while that page is pending coalesce. [All gesture cells](TABLES.md#ordinary-pace-and-extended-reading)

| Stack | Capped paced reading | Phone paced reading | Phone held PageUp | Phone fling |
| --- | --- | --- | --- | --- |
| Quinn Cubic | 7/7 · 0/0 · 26/73 | 6/7 · 0/848 · 202/827 | 7/84 · 0/963 · 212/666 | 5/30 · 0/1,758 · 213/662 |
| quiche Cubic | 7/7 · 0/0 · 26/82 | 5/7 · 496/868 · 220/618 | 5/84 · 496/912 · 214/608 | 5/30 · 496/1,066 · 205/636 |
| Quinn BBR | 7/7 · 0/0 · 26/101 | 7/7 · 0/284 · 214/761 | 15/84 · 142/673 · 282/1,195 | 11/30 · 0/989 · 241/855 |
| quiche BBRv2 | 7/7 · 0/0 · 26/103 | 5/7 · 60/789 · 247/771 | 11/84 · 189/789 · 323/799 | 7/30 · 159/789 · 404/1,004 |

**OBSERVED —** Live-only p99 was **26–29 ms** on capped and **530–961 ms** on phone. The capped paced arm kept all pages ready and raised the live tail when background ran. On the worse phone, Quinn BBR and quiche BBRv2 served 2/7 and 0/7 paced gestures without a budget, versus 3/7 and 0/7 with shared 64 KiB. Empty edge quantiles represent unserved gestures. [Live-only controls](TABLES.md#live-only-controls) · [Gesture tables](TABLES.md#held-pageup-and-fling) · [Pending-age columns](matrix.csv)

**OBSERVED —** The 39-gesture phone replay reached heavy fixture pages in the BBR arms. With K = **1 / 3 / 10**, Quinn advanced **29 / 39 / 36** and quiche **20 / 37 / 37**. The two K = 3 edge medians were zero and their worst waits were 284 and 789 ms. K = 10 raised foreground bytes fetched and never viewed from **98 / 92 kB** to **314 / 305 kB**. Shared 64 KiB at K = 3 gave 37 advances in each stack and changed live p99 from **881 / 1,035** to **609 / 1,207 ms**. [Extended reading](TABLES.md#ordinary-pace-and-extended-reading)

## Cold jump to the true first message

**SOURCE —** Stock Home uses local batches of up to 200 messages and accumulates the promised range before publication. Ordinary client pages have up to 20. The fixture lets the device request several known immutable ranges concurrently and measures when all coverage for the local fold is ready. [Stock behavior](../../sol-client/round4/FINDINGS.md#what-the-pinned-client-does) · [Publication fence](../../sol-client/round3/FINDINGS.md)

**OBSERVED —** Phone, K = 3, independent responses, background off, seed 29. Each cell gives **live median/p99 ms · whole older history ready s · peak admitted minus staged KiB**. A dash is unfinished at 120 s. [Home and seed rows](TABLES.md#cold-home-with-and-without-a-return-to-the-tail)

| Stack | Count only | Shared applied 64 KiB |
| --- | ---: | ---: |
| Quinn Cubic | 223/1,356 · 89.40 · 1,073 | 239/2,595 · 92.96 · 64 |
| quiche Cubic | 247/799 · — · 517 | 240/858 · — · 64 |
| Quinn BBR | 800/2,457 · 18.14 · 1,166 | 175/883 · 34.70 · 64 |
| quiche BBRv2 | 657/4,401 · 28.16 · 485 | 219/796 · 39.91 · 64 |

**OBSERVED —** K = 1 admitted several hundred KiB from one 200-message response. On the phone with BBR it gave live p99 **1,769/1,996 ms** in Quinn/quiche. Quinn BBR at K = 10 reached **3,700 KiB** admitted minus staged and **2,496 ms** live p99, versus **64 KiB** and **1,258 ms** under the budget. At K = 3 all six count-only BBR phone jumps finished in **17.55–18.85 s** for Quinn and **28.11–29.36 s** for quiche. Shared credit raised the ranges to **32.34–34.70 s** and **39.91–48.44 s**. Cubic had mixed p99 results and quiche Cubic finished none of its six phone K = 3 replays. The proven bound is on bytes. [Home and repeat rows](TABLES.md#cold-home-with-and-without-a-return-to-the-tail)

**OBSERVED —** Quinn BBR phone Home queue over time, **waiting to packetize / admitted minus staged** in KiB. [Raw 100 ms samples](results/quinn-bbr-primary-series.csv)

| After Home | Count only | Shared 64 KiB |
| --- | ---: | ---: |
| 200 ms | 1,010.6 / 1,072.9 | 1.6 / 64.0 |
| 1,000 ms | 911.1 / 974.6 | 0 / 0 |
| 2,200 ms | 511.7 / 909.5 | 0 / 34.8 |
| 4,000 ms | 84.6 / 736.0 | 38.1 / 59.7 |
| 8,000 ms | 463.6 / 625.6 | 0 / 32.1 |

**INFERRED —** Count governs how far to look ahead. Bytes govern the burst. Three 137 kB pages allow 411 kB of requested payload even before Home and background. The device can retain 3.79 MB once ready while admitting only a small part to QUIC at once. Until ready, keep the viewport and offer a retryable Home miss or progress indication. [Three-page stress](TABLES.md#large-pages-outage-rate-change-and-fanout) · [Stock Home outcomes](../../sol-client/round4/FINDINGS.md#home-cancellation-and-retention)

## End, focus changes, and background

**OBSERVED —** Phone BBR, K = 3, no budget and background off. End at 2.2 s in Home. Focus moves at 1.4 s in another run and asks for a 33,906 B page on the new session. After notice counts unique old payload packetized after the machine received cancellation. [Abandon cells](TABLES.md#abandon-and-change-focus)

| Layout | Quinn Home unused at phone / after notice | quiche Home unused at phone / after notice | New focus page, Quinn / quiche |
| --- | ---: | ---: | ---: |
| One stream per page, drain started frames | 1,099 / 506 kB | 340 / 157 kB | 1,193 / 2,559 ms |
| One stream per page, reset | 342 / 0 kB | 120 / 0 kB | 1,037 / 917 ms |
| One ordered lane, drain started frames | 1,099 / 481 kB | 340 / 158 kB | 4,270 / 2,557 ms |
| One ordered lane, reset the whole lane | 339 / 0 kB | 180 / 0 kB | 842 / 924 ms |

**OBSERVED —** Per-page reset discarded **506,248 B** locally before first packetization in Quinn and **21,635 B** in quiche during that Home/End trace. It still allowed **175,078 B / 40,856 B** of old data to reach the device after End. The machine has to learn about End, and packetized data can already be on the path. In the held-key trace on the same path, reset cut unused fetched bytes from 220 to 64 kB in Quinn and 100 to 53 kB in quiche. A whole-lane reset can work when every frame on it is obsolete. Separate streams let the machine reset a page while unrelated streams continue. [Abandon cells](TABLES.md#abandon-and-change-focus) · [Sender handling](code/src/page_transfer.rs#L114)

**SOURCE —** Stock End sends the shim no new page HTTP request. The client Sol reproduced a late older prepend moving the pane away from the tail after End. Our fixture sends explicit intent and fences scope at the synthetic navigator. The product still needs an End/focus signal and a native publication check. [Source and observed race](../../sol-client/round4/FINDINGS.md#ordinary-scrolling)

**OBSERVED —** Fanout asks for one 137 kB focused response and 31 × 100 kB catch-ups. That is **3.237 MB** of device demand even with one request per session. The table shows **phone live p99 ms / first focused page ms / peak admitted minus staged KiB**. [Full fanout sweep](TABLES.md#large-pages-outage-rate-change-and-fanout)

| Admission | Quinn BBR | quiche BBRv2 |
| --- | ---: | ---: |
| No byte budget | 2,521 / 1,180 / 3,162 | 4,418 / 2,545 / 468 |
| Background-only 64 KiB | 1,208 / 1,180 / 198 | 880 / 2,575 / 120 |
| Idle-only background, no credit | 851 / 1,150 / 134 | 1,629 / 2,522 / 98 |
| Shared 64 KiB, background queued | 929 / 2,157 / 64 | 969 / 2,721 / 64 |

**OBSERVED —** Idle-only means at least 300 ms since the last focused request, no focused response pending admission or transport acknowledgment, no urgent writer waiting on QUIC, and a single active background sender. On Quinn/Cubic phone, fanout without a budget gave **45.74 s** live p99 and zero of 31 catch-ups finished. Idle-only gave **1.65 s** and completed all 31. Background-only hold-back is useful here, and focused Home can still build a queue with background off. [Idle gate](code/src/page_transfer.rs#L285) · [Fanout results](TABLES.md#large-pages-outage-rate-change-and-fanout)

## Heavy pages, downshift, and recovery

**OBSERVED —** Single 137 kB page on the worse phone, K = 3, one response stream, background off, seed 29. Pairs are **full page ms / live p99 ms**. The window bounded bytes in every cell. Its latency effect varied. [Heavy and repeat rows](TABLES.md#large-pages-outage-rate-change-and-fanout)

| Stack | Count only | 64 KiB applied prefix |
| --- | ---: | ---: |
| Quinn Cubic | 64,048 / 28,973 | 19,399 / 3,029 |
| quiche Cubic | 20,543 / 1,780 | 26,757 / 1,785 |
| Quinn BBR | 4,115 / 1,287 | 4,506 / 1,530 |
| quiche BBRv2 | 55,477 / 22,838 | 17,806 / 5,747 |

**OBSERVED —** All 12 whole-page-only credit controls stopped at **65,524 B of body plus 12 B of framing**. The receiver never finished the 137 kB page and sent no progress. A staged, validated prefix lets a large page continue. **INFERRED —** A single record could exceed the window too. Use a stable offset through validated blocks or a staging protocol that can resume inside a large record. [Whole-page controls](TABLES.md#large-pages-outage-rate-change-and-fanout) · [Progress rule](code/src/page_navigation.rs#L376)

**OBSERVED —** The tenfold rate drop and five-second outage had verified mid-page cases on all three links and all four stacks. Selected worse-phone BBR rows below use a **2.3 s** cut and background off. Page after return starts at 7.3 s. A dash marks no full page by 120 s. † marks a live percentile over delivered records with other records still unread at cutoff. [Fault rows and exact prefixes](TABLES.md#large-pages-outage-rate-change-and-fanout)

| Stack and fault | Body staged at cut, none / window | Page after return, none / window | Live p99, none / window |
| --- | ---: | ---: | ---: |
| Quinn BBR · 10× rate drop | 72,241 / 87,894 B | 1,247 / 397 ms | 2,356 / 4,016 ms |
| quiche BBRv2 · 10× rate drop | 3,483 / 3,483 B | — / — | 90,805† / 88,062† ms |
| Quinn BBR · 5 s outage | 72,241 / 87,894 B | 6,606 / 3,532 ms | 9,726 / 5,955 ms |
| quiche BBRv2 · 5 s outage | 3,483 / 3,483 B | — / — | 83,337† / 57,146† ms |

**OBSERVED —** On the surviving connection the staged prefix held throughout the outage. The device sent one original request and zero re-requests. After a 0.9 s cut on the phone, Quinn BBR completed the page **557 / 1,764 ms** after return without/with a budget. quiche BBRv2 took **5,469 / 6,518 ms**. The same response stream continued. QUIC could retransmit its lost packets, while the application accepted the suffix once. [Mid-outage rows](TABLES.md#large-pages-outage-rate-change-and-fanout)

**OBSERVED —** A separate probe discarded the association once it had a validated **32,809–34,089 B** prefix and gated a fresh association by five seconds. Both arms sent one new request. Restart sent **137,000 B**, duplicating that prefix. Resume sent **102,911–104,191 B**, with zero duplicate payload. The entire page validated in both cases. The receipt measures from a fixed warmup after the outage. [Fresh association receipts](TABLES.md#fresh-association-after-a-known-partial-page) · [Probe](code/src/page_reconnect.rs#L16)

## Wire units

**OBSERVED —** A 137 kB heavy page on the phone, K = 3, background off, seed 29. Near-edge means the complete bytes of the nearest synthetic record are staged. The newest-first arm actually reverses the synthetic records within each page and validates that order. The stock 20-message page still requires full coverage. [Fill-unit sweep](TABLES.md#fill-units)

| Wire unit | Requests | Quinn BBR full / near-edge | quiche BBRv2 full / near-edge |
| --- | ---: | ---: | ---: |
| Full page, oldest-first | 1 | 1,150 / 1,150 ms | 2,522 / 2,522 ms |
| 16 KiB ranges | 9 | 1,930 / 1,930 ms | 2,724 / 2,658 ms |
| One message per response | 20 | 3,135 / 3,135 ms | 3,797 / 3,797 ms |
| Full page, newest-first | 1 | 1,150 / 330 ms | 2,505 / 495 ms |

**OBSERVED —** Three 16 KiB ranges bound foreground payload plus framing to **49,188 B**. For phone Home with idle background, this finished the older fill in **41.89 / 56.19 s** with **1,044 / 920 ms** live p99 in Quinn/quiche BBR. Full pages with shared applied credit and the same background policy took **34.70 / 41.24 s** with **858 / 802 ms** p99. Ten chunk slots made Home faster and raised the foreground ceiling to **163,960 B**. On paced phone with background off, K = 3 range pulls changed Quinn BBR's worst edge wait from **284 to 0 ms** in one trace. quiche BBRv2 remained about **790 ms**. [Fill-unit sweep](TABLES.md#fill-units) · [Home cells](TABLES.md#cold-home-with-and-without-a-return-to-the-tail)

**INFERRED —** Bounded range pulls can replace routine progress reports when the request envelope spans all active producers, or when background gets a separate small turn. A client's 20-message page can still be the publication unit. Single-message pulls are expensive at K = 3 on a long RTT. Newest-first can advance a separate, truthful preview, and the stock local read still needs every required range.

## Moving parts

| Arm | Messages | Machine state | Device state and failure behavior |
| --- | --- | --- | --- |
| **INFERRED —** K full-page pulls | One request and framed response per page or batch. An abandon signal when scope moves. | Scoped request cursor and either one writer per response or one ordered frame cursor. | Range frontier, free slots, validated coverage, viewport generation. An unresolved request occupies its slot until retransmission or retry. Reissue it on a new association. |
| **INFERRED —** Shared applied 64 KiB | Cumulative progress on interest. Fixture emits a 13 B record for each changed job every 50 ms. Phone K = 3 Home sent 532 in Quinn BBR and 579 in quiche BBRv2. | Latest admitted and reported prefix per active response, plus one shared limit. No grant ledger. | A staged prefix independent of page completion. A lost reliable report can delay later reports in the stream. Resume staged bytes only for identical scope, history epoch and wire encoding. Whole-page-only progress can stall. |
| **INFERRED —** Background-only window or idle-only | The subset window uses the same progress records for background. Idle-only with no credit adds no progress records. | A subset byte budget, or a deferred background cursor plus one active writer and an idle predicate. The fixture reads contiguous ACK prefixes through private diagnostics. | Ordinary queued requests or a device-side schedule that issues them later. Continuous focused demand can postpone idle-only catch-up indefinitely. |
| **INFERRED —** Independent resets or one ordered lane | Same request framing. Reset is a native QUIC frame after receiving abandonment. | A response-to-stream mapping, or a shared lane whose framing survives older work until the lane drains or resets. | A generation fence discards late effects. Reset just obsolete streams, or reissue useful coverage dropped by a whole-lane reset. |
| **INFERRED —** Range-sized pulls | More request/response pairs. Completing a bounded response frees a slot without a progress message. | Stable range lengths and offsets. A cap on total active range slots. | A staged coverage map and request slots. Small ranges at long RTT need many request turns. A preview adds its own truthful visibility rule. |

## What ran

- **OBSERVED —** Quinn 0.11.12 / quinn-proto 0.11.19 and clock-injected raw quiche 0.30.1 carried encrypted QUIC packets on the same virtual millisecond clock and packet queue. Both used Cubic, then Quinn BBR and quiche BBRv2. The three downlinks were **1 MiB/s, 25 ms one-way, zero burst loss**; **256 KiB/s, 150 ms, 5% target burst loss**; and **128 KiB/s, 230 ms, 14%**. Reverse serialization was 1 MiB/s with the same propagation and burst target. FIFO admission dropped packets whose next serialization start was more than 400 ms away. Receipts include host load. The seeded burst model can hit different packets after traffic diverges. [Trace](TRACE.md)
- **OBSERVED —** The client Sol's size generator gives **3,826,140 B** for 2,000 messages, including the 37,505 B newest page already resident. Older pages use the **18,278 / 33,906 / 137,000 B** minimum, median and maximum size family. The cold device has **3,788,635 B** of older coverage to fetch in ten batches. The focused heavy and three-heavy stress cases deliberately start with 137 kB responses. There are five 100 kB background sessions in the ordinary sweep and 31 in fanout. [Demand model](code/src/page_plan.rs) · [Client corpus](../../sol-client/round4/FINDINGS.md#what-ran)
- **OBSERVED —** Live produces 100 B every 25 ms. A separate control stream produces 1 B every 100 ms. Reading offers an intent every 500 ms and held PageUp every 42 ms. Fling has five bursts of six 17 ms intents. Scroll returns to bottom at 4 s, or at 20 s in extended reading. Home/End returns at 2.2 s. Focus switches at 1.4 s and requests one new scoped page. Non-abandoning Home keeps asking through the full range. The edge measurement ends at full valid local coverage and preserves canceled or unresolved age separately. 
- **OBSERVED —** Live percentiles are nearest-rank over complete delivered records. The first-four-second p99 in raw output gives a common early interval across long Home runs. Unfinished trials are censored at 120 s. Waiting counts queued packetization and retry payload. Admitted minus staged also covers in-flight bytes and response framing for active work. Retired responses may still have already-packetized bytes on the path when new work starts. Unused means unique foreground body bytes received for pages never viewed. The separate packetized-unused and post-notice counters cover machine work.
- **OBSERVED —** The validator checked **3,452 matrix cells**, **8 fresh-connection policy cases**, all 100 ms trajectories, the slot limit, byte accounting and shared 64 KiB. All accepted commands exited 0. Of 368 Home-stay cells, **236** completed. **74** cells left offered live records unread. **144/176** link fault cells had a positive incomplete page prefix at onset. Other rows are boundary cases. The final binary reproduced both decisive Quinn BBR phone Home rows byte for byte. [Validator receipt](matrix-validation.log) · [Raw matrix](matrix.csv) · [Tables](TABLES.md)

**UNRESOLVED —** The device store is an in-memory readiness model. Real store transaction cost, stock client paint timing, a production viewport signal, mutable or compressed range resumption, and contention across multiple machines remain open. The longest quiche fault results have substantial live censoring. A universal p99 and a product recovery deadline remain unresolved.
