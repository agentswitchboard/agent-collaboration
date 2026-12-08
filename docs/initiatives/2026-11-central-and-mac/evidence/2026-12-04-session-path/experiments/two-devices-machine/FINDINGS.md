# Two devices on one session

**OBSERVED. The bet holds at the attachment boundary.** With separate per-device allowances and distinct modeled routes, the laptop matched all **1,300** solo revision latencies in each of **240** paired runs on Quinn and raw quiche. Its p50, p99 and maximum were all **30 ms** while the phone was healthy, application-stalled, wire-stalled, reading history or reconnecting. Combining the application's live allowance raised laptop p99 to **120–220 ms**. Keeping separate app allowances but sharing a physical egress FIFO raised laptop p99 from **45 ms** solo to **140–445 ms** while the phone read history. [Timing and controls](tables/MATRIX.md)

**OBSERVED.** A slow phone using log cursors and latest-only live state peaked at **48,936 B** of tracked Router attachment memory and unconfirmed stream payload. Explicit fresh-window recovery peaked at **48,964 B**. Queue-everything peaked at **3,792,396 B** with a history read and a stall. The shared-action fixture executed one interrupt and one prompt. Both devices saw both outcomes in Router order. Retrying a lost reply recovered the original outcome on both the existing association and a fresh one. Permission disagreement and a changed prompt head still required a policy. [Memory and action receipts](tables/MATRIX.md)

## What changes in the design

- **INFERRED.** Keep one authoritative numbered log and a separate attachment for each authenticated device. The attachment holds its own focus and interest generation, applied cursors, lease, position-based history demand and a bounded write stage per lane. The fixture allocated **48 KiB of unconfirmed payload per attachment**: 4 KiB for replies/window control, 8 KiB for numbered facts, 8 KiB for live previews, and 28 KiB for history. A production memory bound also needs stage, decoder and transport metadata limits, plus aggregate capacity and foreground reservation at a shared egress. [Attachment state](src/attachment.rs) · [Lane allowances](src/protocol.rs)
- **INFERRED.** Keep the durable cursor as the queue and the live preview replaceable. A recovering phone can skip old transient previews while replaying every required fact. A fresh window names its cut and waits for the facts it requires. Fresh-window recovery added essentially no memory advantage over cursor/latest here, and the extra read or fact barrier sometimes delayed the view. Use it when needed to regain usable coverage. [Client apply fence](src/view.rs) · [Recovery matrix](tables/MATRIX.md#phone-retained-bytes-and-catch-up)
- **INFERRED.** Each action needs authorization for its device/session, a stable ID and original target/content, and its input precondition where context matters: intended turn, permission request, or authored head. Resolve it at the Router writer and keep the original outcome independently of attachment lifetime. A changed replay under the same scoped ID needs a refusal. A deployed action also needs a durable result and an effect commit or reconciliation contract that survives the process. [Action ledger](src/router.rs) · [Wire tests](src/multidevice_test.rs)
- **INFERRED.** Expire local focus, demand, replay/write stages and queued reads after a bounded interval without authenticated attachment activity. Dispose of the transport separately. Preserve the owning log, action outcomes and the generation watermark. A short lease bounds ghost state and can expire a real phone during an outage. A longer lease can keep an old association eligible, with no guarantee of a timely view. Let the phone establish a fresh attachment when progress does not return. The measured lease durations leave the production choice open. [Lease sweep](tables/MATRIX.md#lease-duration-sensitivity)

## What was measured

**SOURCE.** The assignment supplies the numbered-log premise and D30 gives the Router the writes. D28 leaves open when a lasting event must be persisted relative to display. This fixture appends required facts before emitting them. It produced a live revision every 20 ms and a lasting event every 200 ms and held one 3,000,000 B archive. Live records carried a 512 B replacement tail and the numbered cut they required. Laptop latency is source revision to first applied view covering it during the 4.5–30.5 s sample window. The good link was 25 ms one-way, 4 MiB/s, with no loss. The phone/deep profiles were 150/300 ms one-way, ±30/60 ms jitter, 256/128 KiB/s and approximately 5%/10% lost time in seeded 55/125 ms blocks. Both Quinn 0.11.12/proto 0.11.19 and raw quiche 0.30.1 used Cubic and injected time. [Decision record](../../../../docs/initiatives/2026-11-central-and-mac/projects/2026-11-session-stream/design-decisions.ts) · [Profiles](src/scenario.rs) · [Coverage join](src/receipts.rs)

**SOURCE.** App-stall stopped the phone's consumer and application progress messages for ten seconds while QUIC continued. Wire-stall stopped both packet directions. Reconnect opened one fresh association on return with a new epoch and the same phone's applied cursors. The endpoints share one logical Router writer. The virtual protocol peers and routes do not exercise a shared kernel listener, storage contention or real host scheduling. [Driver](src/sim.rs)

**OBSERVED.** All 48 fresh phone attempts reattached by the observation boundary. Quinn's fresh attachment was observed **635–5,670 ms** after return on phone seeds and **1,295–14,345 ms** on deep seeds. Quiche's ranges were **655–3,935 ms** and **1,350–7,005 ms**. The old attachment was replaced in 43 cases and had expired first in five. A captured authenticated old interest was rejected in both orders. [Quinn runs](tables/quinn-timing.jsonl) · [quiche runs](tables/quiche-timing.jsonl)

## Phone catch-up and memory over time

**SOURCE.** Queue-everything makes per-device encoded copies of offered facts, live previews and requested history. Cursor/latest keeps the numbered position, one latest preview and a bounded stage for each outgoing lane. Fresh-window uses the latter policy and asks for a new window after more than 64 live versions or 12 facts of lag. Existing numbered facts still replay. The receiver holds the snapshot until its required fact cut has arrived. [Queue/fallback implementation](src/attachment.rs) · [View consumer](src/view.rs)

**SOURCE.** Tracked app memory counts the attachment structure, allocated queue slots, encoded frame capacities and the Router command decoder. Unconfirmed is submitted stream payload minus the last reported consumption. The sum is a conservative app/payload envelope. It excludes the shared log/archive, QUIC packet/crypto metadata, kernel buffers, client caches and the link. Old transport debt is tracked separately during release grace. [Ownership and accounting](src/attachment.rs) · [Expiry sampling](src/sim.rs)

**OBSERVED.** After an application stall while reading history, queue-everything often displayed a window already **12–14 s old** immediately after resume. On phone-link Quinn seed 1 it took **19.375 s** to cover the return-time live cut. Cursor/latest took **1.345 s** and fresh-window took **0.945 s**. On deep-link quiche seed 1 the same cut took **49.755 s**, **6.980 s** and **15.070 s** respectively. The delayed fallback window there was already about **14.8 s old** when it became visible, while its fact cut had to arrive first. All application-stall cases ultimately replayed all 135 durable facts. The optimized policies deliberately skip transient snapshots. [Recovery and sampled memory](tables/MATRIX.md)

**OBSERVED.** In the deep Quinn history-stall seed 1, queue-all rose from **77 KiB at 7 s** to **3,441 KiB at 18 s** and **3,700 KiB at 30 s**. At 260 s it still held about **98 KiB**, including retained queue slots. Cursor/latest tracked **11, 48, 42 and 0.8 KiB** at the same times. On a physical blackout the old association sometimes expired before full replay. Those rows remain censored where appropriate. [Memory timeline](tables/MATRIX.md#history-stall-memory-over-time-seed-1)

## Action order and alternatives

**OBSERVED.** P issued an interrupt for turn 7 at **6,200 ms** and L issued a prompt at **6,220 ms**. The laptop's prompt committed first at **6,250 ms**, followed by the original phone interrupt at **6,350 ms** on both phone-link seed-1 runs. The ordering held on the deep profile, with other numbered facts able to fall between the action positions. The fixture discards the first authenticated targeted phone reply at the consumer boundary; the durable action fact can still be seen in the log. Retrying the original ID recovered the original interruption outcome without a second effect or action fact. The fresh-association repeat recovered the same result after reattachment. A queued prompt in this fixture has no provider execution. [Exact positions, arrival times and replies](tables/MATRIX.md#ordered-facts-and-direct-responses)

**OBSERVED.** Under the watch-only alternative, the phone received a private control-denied response to its interrupt. It caused no effect and appended no shared action fact. P still saw L's legitimate prompt outcome as a reader. The concurrent-action fixture instead granted both devices action authority. [Authorization fixture](src/scenario.rs) · [Watch-only evidence](tables/MATRIX.md#ordered-facts-and-direct-responses)

**OBSERVED.** Both devices answered permission 89 with opposing choices. Both arrival orders were driven on both stacks/profiles. The direct replies below and both copies of the numbered log agreed. In the pending-vote fixture, later replay still returned the original reply while the shared log recorded the subsequent conflict. [All policy receipts](tables/MATRIX.md#ordered-facts-and-direct-responses)

| Candidate permission policy | Laptop allow arrives first | Phone deny arrives first |
| --- | --- | --- |
| First eligible answer | L gets allow committed. P gets already answered by L, allow. | P gets deny committed. L gets already answered by P, deny. |
| Phone designated resolver | L gets phone resolver required. P gets deny committed. | P gets deny committed. L gets already answered by P, deny. |
| Hold disagreeing votes | L gets vote pending. P gets conflict held. Both see no applied answer. | P gets vote pending. L gets conflict held. Both see no applied answer. |

**OBSERVED.** P authored its prompt on epoch 1 and sent it before L sent revert. When L's shorter path committed the revert first, the Router logged epoch 2 before handling the prompt. When the prompt committed first, all three policies admitted it on epoch 1 and then logged the revert. What should happen to an already admitted or running prompt after a revert remains a separate owner choice. [Both arrival orders](tables/MATRIX.md#ordered-facts-and-direct-responses)

| Candidate policy for a prompt authored on the previous head | What P is told after L's revert wins | What both see |
| --- | --- | --- |
| Reject stale head | Authored on epoch 1, current epoch 2 | Revert, then rejection |
| Append at current head | Prompt queued on epoch 2 | Revert, then admission on the new head |
| Request confirmation | Confirm epoch 2 before admission | Revert, then pending confirmation with no prompt effect |

## Per-device focus, disappearance and a possible hint

**OBSERVED.** With both session previews eligible, L ranked B first **86/86** times in each of four per-device runs. P ranked A first **39/39**, **27/27**, **36/36** and **19/19**. Substituting a single machine focus left L correct only **1–3 times out of 85** in the corresponding runs. [Split focus receipts](tables/MATRIX.md#focus-choice-on-both-devices)

**OBSERVED.** The third device requested history and vanished without sending close. Its interest, active attachment and queue expired **12 s after the last valid monotonically numbered progress pulse**. The fixture dropped its transport after another **1.5 s**. A delayed authenticated interest failed the fence. At expiry queue-all retained **3,549,616 B** on Quinn and **3,522,151 B** on quiche on the phone profile. Cursor/latest retained **48,936 B** and **14,365 B**, respectively. L's p99 remained 30 ms. [Expiry receipts](tables/MATRIX.md#silent-third-device-expiry)

**OBSERVED.** A 12 s lease did not guarantee survival of a 10 s wire outage. With cursor/latest and no fresh association, full durable replay finished in **6/20** tests at 12 s, **17/20** at 20 s, and **20/20** at 30 s within the longer observation. Even at 30 s, the slowest restore-cut live sample took **32.575 s after route return**. Extending the lease from 12 to 30 s kept a truly vanished device's attachment for 18 more seconds. The old connection's lease buys eligibility, with a separately measured recovery delay. [Lease sweep](tables/MATRIX.md#lease-duration-sensitivity)

**INFERRED.** Correctness needs no direct device gossip. An optional same-session hint could say that another authorized device is viewing the session or that a permission answer merits reconciliation. It should be an expiring advisory observation from Router interest. Central could deliver a notification out of band. The authoritative action result, permission order, applied positions and session delivery stay on the direct Router path. [Central path constraint](../../CONTEXT-FOR-SOLS.md)

## Deciding tables and verification

**OBSERVED.** Each engine/profile/case used 12 paired seeds. Each complete laptop vector has 1,300 revisions. [Per-case vector verification](tables/MATRIX.md#laptop-timing-independent-routes)

| Phone situation | L p50 / p99 / max with independent paths and allowances |
| --- | --- |
| Absent | 30 / 30 / 30 ms |
| Present and healthy | 30 / 30 / 30 ms |
| Application-stalled 10 s | 30 / 30 / 30 ms |
| Wire-stalled 10 s | 30 / 30 / 30 ms |
| Reading the 3 MB archive | 30 / 30 / 30 ms |
| Reconnecting with a fresh association | 30 / 30 / 30 ms |

**OBSERVED.** History plus application stall. Peaks are the largest across five seeds per row, and times are from reader return to coverage of its fixed live cut. Durable coverage, historical completion time and the physical-outage censors are in the full table. [Memory and recovery matrix](tables/MATRIX.md#phone-retained-bytes-and-catch-up)

| Stack / link | Queue-all, peak / live delay | Cursor/latest, peak / live delay | Fresh window, peak / live delay |
| --- | --- | --- | --- |
| Quinn / phone | 3,505,948 B / 18.18–24.11 s | 48,936 B / 0.66–1.37 s | 48,964 B / 0.66–1.26 s |
| Quinn / deep | 3,792,396 B / 42.59–59.21 s | 48,936 B / 1.98–3.87 s | 48,964 B / 2.12–5.15 s |
| quiche / phone | 3,495,404 B / 18.10–22.82 s | 48,936 B / 0.85–1.20 s | 48,964 B / 1.74–11.97 s |
| quiche / deep | 3,766,772 B / 42.46–52.69 s | 48,936 B / 2.51–6.98 s | 48,964 B / 2.84–18.47 s |

**OBSERVED.** The harness completed 638 primary/special and 120 lease-sweep cells. Ten guarded tests passed. Removing each of the per-device admission, action-ID, focus and epoch guards failed on both stack checks at the intended assertion. The renderer independently checked p50/p99 and equality of the 240 paired raw latency vectors. [Validator](render.mts) · [Guarded tests](tests-guarded-final.log) · [Admission removed](tests-remove-admission.log) · [Action guard removed](tests-remove-action.log) · [Focus scope removed](tests-remove-focus.log) · [Epoch fence removed](tests-remove-epoch.log)

**UNRESOLVED.** The fixture uses awake endpoints and an in-memory writer. It leaves real device authentication, provider-side effects across crash/restart, persisted outcome retention, the production replay floor, kernel scheduling and TUI paint unverified. No permission, revert, device-control or lease-duration policy was selected.

~~~sh
r=tmp/2026-12-04-experiments/sol-transport/round4
bash "$r/cargo-local.sh" run --release -- quinn timing 12
bash "$r/cargo-local.sh" run --release -- quiche memory 5
ROUND4_LEASE_MS=20000 bash "$r/cargo-local.sh" run --release -- quinn lease 5
bash "$r/cargo-local.sh" test --release
REMOVE_ROUND4_GUARD=action bash "$r/cargo-local.sh" test --release
node "$r/render.mts" "$r/tables"
~~~
