# The two remaining everyday gaps

**INFERRED — Verdict: hold-window succeeds; literal missing-page reveal is conditional.** A cached session window made switching feel local in this native fixture. Across 108 positive cases, first truthful paint was **31–90 ms, median 42 ms**, including 50 KiB bodies and phone-equivalent validation delay. There were no observed stale rows labelled current, and no unlabelled cached panes. The PageUp gap is subtler. The stock scroll continuation executes a single half-screen movement within the previously loaded range, after waiting for the prefetched page. A public plugin command retry reveals the new page without another physical key, but doubles that movement. A renderer-level boundary reveal moves less, still farther than the original key requested. I would make the existing movement local by prefetching into the device store and show immediate loading feedback when coverage is absent. Any automatic correction needs a navigation-generation guard for End and route changes.

## Missing page treatments

**OBSERVED.** One case per treatment in the final paint batch, with separate End controls. Times in ms. “New row” means a marker in the fetched older range, as distinct from a formerly loaded row moving. “Old motion” is elapsed from the triggering physical PageUp to a changed history marker coordinate in a captured terminal pane. Post-body is elapsed from supplying the final local JSON text to the first visible fetched marker. The simulated phone page wait is 460 ms.

| Approach | New row without another key | Delay and viewport effect | Public or internal |
|---|---|---|---|
| Stock PageUp, local / phone | No / no | Old motion 26 / 473 ms; next key reveals new row in 8 ms | Stock |
| Immediate pre-serialized response text | No | Old motion 27 ms, still requires key for fetched row | Shim timing |
| Valid terminal cursor rather than continuation | No | Old motion 485 ms | Stock page shape |
| Emit session.viewed after publication | No | Old motion 481 ms | Stock event, diagnostic only |
| Plugin loading cue | No | Loading notice 33 ms; old motion 494 ms | Public slot |
| Prefetch into SQLite before key | No | Cache hit; old motion 35 ms; second key 10 ms | Local device store |
| Plugin dispatch stock PageUp after publication | **Yes**, HIST-379 | 41 ms post-body, 507 total; extra 11 lines | Public command, pinned renderer-tree visibility check |
| Renderer scrollBy after publication | **Yes**, HIST-379 | 41 ms post-body, 508 total; extra 11 lines | Renderer method, transcript tree-dependent |
| Renderer nearest-new-row target | **Yes**, HIST-380 | 54 ms post-body, 523 total; extra six lines | Internal row identity and geometry |

**OBSERVED.** The prefetch final cell wrote a real 1,501 B synthetic older JSON page to a SQLite table before the reader asked. The 460 ms simulated far wait finished 265 ms before the older request. That request was a local cache hit before supplying a body. [Prefetch trace](native/runs/paint-prefetch-phone-20-JfEcdd/trace.jsonl) · [Paint log](paint-final2.log) · [All selected receipts](summary.json)

## Held switch, first truthful paint and convergence

**OBSERVED.** Six authority cases repeated three times across each profile and cache size (6 × 3 × 2 × 3 = 108). Both cache sizes retain twenty generated rows; the second has exactly 50 KiB of body text. Values are medians, first truthful paint → first captured current view, from the public plugin tab-focus command. Local/good/phone denote no added delay, 50 ms clean and 300 ms phone sensitivity. A cache-labelled pane counts as truthful. In the local case authority may validate before the first useful pane, so a correctly labelled current pane can count first.

| Case | 20 short rows, local / good / phone (first→current ms) | 50 KiB body, local / good / phone | Stale labelled current / unlabelled cached pane |
|---|---|---|---|
| unchanged | 49→61 / 48→79 / 48→317 | 42→58 / 34→75 / 34→311 | none / none |
| new5 | 49→75 / 51→199 / 34→971 | 47→59 / 32→196 / 33→953 | none / none |
| running | 52→77 / 36→205 / 34→971 | 34→64 / 33→204 / 42→965 | none / none |
| reverted | 47→61 / 34→182 / 34→945 | 45→48 / 32→182 / 47→944 | none / none |
| compacted | 48→62 / 67→199 / 34→963 | 47→59 / 34→186 / 34→954 | none / none |
| restarted | 47→60 / 35→190 / 65→946 | 48→48 / 34→187 / 36→945 | none / none |

**OBSERVED.** Overall first-paint min/median/max 31/42/90 ms, zero above 100 ms. We sampled 385 changed native tmux panes and observed 936 renderer callbacks in these positive cases. Zero false-current frames, zero false-current panes and zero old B panes lacking a historical/current label. All 18 running-case final panes contain the initial live marker and each subsequent five suffix markers exactly once. The renderer callback checks the reducer/certified cut, while the terminal samples observe the printed surface. This does not establish every physical display frame. [Summary including per-cell min/median/max](summary.json) · [Final switch log](switch-final.log)

**OBSERVED.** In the prior-visit controls a first native process actually opened and validated B, then was killed. A fresh native process opened A and used the same persisted B file. Its phone reverted test reported `prior:true`, first cached paint 32/30 ms for short/50 KiB bodies, and current new epoch after 940/941 ms. Thus a warmed TUI data store in the same process is unnecessary. [Prior visit short](native/runs/switch-reverted-phone-20-X7t0Qe/receipt.json) · [Prior visit 50 KiB](native/runs/switch-reverted-phone-50k-RSG0v1/receipt.json)

## What it costs

**OBSERVED.** Per B held window, fresh SQLite WAL/FULL file after truncate checkpoint, before adding the separate A history fixture table:

- Twenty short synthetic rows: 160 B text, 1,539 B serialized cut including row metadata, 12,288 B checkpointed SQLite file.
- Twenty 50 KiB rows: exactly 51,200 B body, 52,579 B serialized cut, 61,440 B checkpointed file.
- For 100 such held windows, serialized records total 153,900 B or 5,257,900 B. Isolated-file arithmetic totals 1,228,800 B or 6,144,000 B. Multiply actual window sizes by retention. A shared SQLite file amortizes page/index overhead; WAL, indexes, encryption, fragmentation, drafts and covered history can add costs. Actual prior-visit files also held the extra A cache table, yielding 20,480/69,632 B. These are fixture sizes and arithmetic, without assumptions about real session sizes.

**INFERRED.** An eviction rule should know serialized/allocated bytes, authorized device/session identity, epoch, record incarnation, durable/live position, covered ranges, last access/foreground route, anchor and draft state, and unresolved action custody. Pin active view and pending action provenance. Evict far inactive history before least useful inactive newest windows. Revocation governs render eligibility independently of recency. Store a bounded new window rather than letting every append expand inactive cache indefinitely. An actual 50 KiB budget needs a defined representation for a single oversized item.

## Why PageUp does not reveal the fetched page

**SOURCE.** Stock `session.page.up` calls `moveTranscript(-scroll.height/2)` at routes/session/index.tsx:934–938. For upward movement `moveTranscript` calls `revealOlderRows`; if it returns true the direct scroll path is skipped (917–929). Threshold is `scrollTop <= scroll.viewport.height`; when no rows are hidden, it calls `prependHistory(scrollBy)` (465–478) even if the requested movement fits inside the loaded history. The before-publish callback pins an existing row (414–421,441–462). The history helper awaits `loadMore`, then performs the requested scrollBar amount after layout (history.ts:11–35). The older reducer prepends the fetched unique IDs in its publication batch (data.ts:1950–1979). [Reveal and threshold](</Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/tui/src/routes/session/index.tsx:465>) · [Key command](</Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/tui/src/routes/session/index.tsx:917>) · [Continuation](</Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/tui/src/routes/session/history.ts:11>) · [Older fold](</Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/client/src/solid/data.ts:1950>)

**OBSERVED.** An instance-only diagnostic wrapper around the actual scrollBox methods recorded the real stock calls without changing their behavior. In the representative phone trace the request entered at scrollTop 14, viewport height 22. Twenty fetched four-line rows added 80 lines; pinning moved the offset to 94. The stock after-layout continuation actually executed scrollBy(-11), yielding 83. The previously loaded oldest HIST-381 was at the viewport edge; HIST-380…361 were mounted above it. Before/after panes changed from HIST-384…389 to HIST-382…386, but no newly fetched row was visible. The second physical PageUp moved 83→72 and showed HIST-379. So the key waited on prefetch and then moved correctly by its nominal half-page. It did not cross the old boundary, rather than losing the reducer publication or continuation. [Trace](native/runs/paint-base-phone-20-S0Ce37/trace.jsonl) · [Before](native/runs/paint-base-phone-20-S0Ce37/01-before-missing-key.txt) · [After page](native/runs/paint-base-phone-20-S0Ce37/03-after-page.txt) · [Second key](native/runs/paint-base-phone-20-S0Ce37/04-second-key.txt)

**INFERRED.** Public and renderer retries move −22 total instead of −11. Nearest-new-row moves −17. They test a possible alternative “first missing page jumps to the new boundary” policy, with explicit six- or eleven-line additional displacement. It is not equivalent to stock PageUp. I favor early cache fill plus immediate progress for preserving the existing semantics. Public `keymap.dispatch` and status-slot placement support the app integration, but public plugin Data lacks the stock loadMore and current viewport anchor. Automatic visibility detection here depends on the pinned renderer tree. [Public keymap](</Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/plugin/src/tui/context.ts:463>) · [Renderer context](</Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/plugin/src/tui/context.ts:544>)

### End is a navigation generation

**SOURCE.** `toBottom` clears navigation and schedules tail positioning (index.tsx:901–914). `clearMessageNavigation` invokes `prependHistory.cancel()` (315–320). In history.ts:46–50 cancel clears the continuation and after callback, leaving the pending scroll amount. Eventual success still invokes scrollBy. The separate `after()` helper zeros pending scrollBy, but End does not use it. [End](</Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/tui/src/routes/session/index.tsx:901>) · [Cancel](</Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/tui/src/routes/session/history.ts:46>)

**OBSERVED.** Physical End returned to HIST-400 while an older request was held 600 ms. Stock late response then moved away, final offset 127 rather than tail 138. Unguarded retry moved farther to 116. The guarded public and internal arms advanced navigation generation on End; the far result was stored in the older-page SQLite cache but the obsolete stock read received a bounded error before its body crossed into the client. Both final views remained at tail 58 in the still-20-row client store, with no sampled late movement. [Stock failure](native/runs/paint-base-end-phone-20-j3Feux/receipt.json) · [Naive retry](native/runs/paint-naive-end-phone-20-VFj0YV/receipt.json) · [Guarded End](native/runs/paint-public-end-phone-20-bgKxDa/receipt.json)

**OBSERVED.** The forced after-body control dispatches the actual stock End command immediately after final JSON is supplied, before ready reducer jobs. The body cannot be recalled. Naive retry showed a fetched older marker after End intent but the stock delayed timer ultimately did restore tail in that sample. Guarded integration deferred actual End until the finite local publication/layout cohort retired, 22 ms after intent in the final trace. Tail remained after display, no fetched new marker in the sampled interval. [Naive after-body](native/runs/paint-naive-end-afterbody-phone-20-yrbS9W/receipt.json) · [Guarded after-body](native/runs/paint-public-end-afterbody-phone-20-wiwF5I/receipt.json) · [Exact boundary](native/runs/paint-public-end-afterbody-phone-20-wiwF5I/trace.jsonl)

**INFERRED.** Record route/navigation generation at local read and correction boundaries. Retire old stock reads before final body, while retaining valid cached ranges. Once final body is handed off, finish the local publication cohort before executing the new navigation intent. A blind delayed retry cannot satisfy this rule. Route switch and arbitrary mouse/held-key variants still require proof.

## How the cached window becomes current

**OBSERVED.** B's local SQLite store can answer its newest-page request immediately, in a newly launched TUI whose initial route is A. The stable app-owned slot starts as B CACHED - validating; actions unavailable before B is selected. Validation starts concurrently with route dispatch. Unchanged B gets 0/50/300 ms authority-availability delays, based on nominal RTT. Five new messages, running, revert, compaction and restart get 0/160/915 ms, the prior composed newest-window times. The live suffix uses 25/176 ms clean/phone feed sensitivity. All are injected waits. [Prior composition](../../../../docs/initiatives/2026-11-central-and-mac/evidence/2026-12-04-session-path/experiments/composition/TABLES.md) · [Live edge](../../../../docs/initiatives/2026-11-central-and-mac/evidence/2026-12-04-session-path/experiments/edge/REPORT.md)

**OBSERVED.** Initial fast local resets failed because cached reducer rows were already available but the local newest fence had not yet retired, causing Transport: concurrent newest. The corrected validation waits for the cached publication and its final body checkpoint before installing the new cut. The main positive matrix uses that correction. [Original failure](native/runs/switch-reverted-local-20-jJmpYf/trace.jsonl) · [Corrected reset](native/runs/switch-reverted-local-20-tdlhzC/receipt.json)

**OBSERVED.** Unchanged B validation does no second newest read. Five new messages are delivered as ordered inbox facts, and running view gets the initial assistant text/status plus subsequent correct live suffix. Revert and rewritten compaction set readable epoch 2 and use a coherent local newest reset. Restart changes record incarnation with the same epoch and numeric through 20. B CURRENT - validated appears only after authority arrives and the expected exact row IDs/content and execution status match the reducer. Live current is the validated initial cut plus received correct provisional text, not a promise of every remote unreceived piece.

**INFERRED.** In production the historical label should include cached time/age and coverage, and the current label refer to a validated frontier. Persist record/epoch/through alongside covered rows. A new incarnation invalidates an apparently equal numeric cursor. Suppress stale active controls; enable only after validation and the prior presented-target/authority gates.

### Enter and Escape during validation

**OBSERVED.** The guarded phone action case extended validation for reproducible interleaving. Native Enter typed DRAFT-SIX and issued an actual prompt POST while B was cached. The local shim rejected it 400, optimistic input rolled back, and draft returned. Double Escape emitted no interrupt because old running status was suppressed. Independent Escape-only case also emitted no interrupt. Both reached current after validation. [Guarded Enter](native/runs/switch-action-guarded-phone-20-ofKC0X/receipt.json) · [Guarded Escape](native/runs/switch-escape-guarded-phone-20-i2D6MS/receipt.json)

**OBSERVED.** Without the guard and with stale running status exposed, actual native Enter and double Escape both sent mutation requests before validation; the fixture accepted two simulated stale effects. Escape-only also crossed the stale boundary. The first negative attempt had a fixture active-route error, /api/session/active falling through to the generic path. The explicit active-map response corrected the setup and made the intended negative real. No real Router mutation was performed. [Unguarded action](native/runs/switch-action-unguarded-phone-20-zMOXy3/receipt.json) · [Unguarded Escape](native/runs/switch-escape-unguarded-phone-20-D4okKK/receipt.json)

## Gate rows and failing controls

- **OBSERVED — responsive history feedback.** Stock phone prefetch blocks motion 473 ms; progress 33 ms or completed prefetch 35 ms closes the perception gap. Literal new-row gate requires an extra correction in this geometry. Preserve original −11 movement as a separate gate; retry −22 and nearest-boundary −17 fail that gate.
- **OBSERVED — End wins.** Baseline/naive fail after a previously displayed tail. Guarded retired read stays at tail. After-body guard defers End until local layout, then displays tail; naive shows a fetched older marker after intent in its forced schedule. The latter's final tail also succeeds, so this is not a final-tail-only counterexample.
- **OBSERVED — truthful view <100 ms.** All 108 positive cells pass. Premature label control showed old rows as CURRENT, including three false-current reducer frames. Blank-label control exposed old rows with neither historical nor current label, including three unlabelled frames. Both fail provenance. [False current](native/runs/switch-false-current-phone-20-FPRvdn/receipt.json) · [Unlabelled](native/runs/switch-unlabelled-phone-20-LDWvva/receipt.json)
- **OBSERVED — record incarnation.** A deliberately wrong restart accepted matching epoch/through 20 despite changed incarnation, skipped reset, labelled stale B CURRENT, and failed the pane and reducer-frame gate. Correct restart cells reset before current. [Scalar-only negative](native/runs/switch-restart-no-record-guard-phone-20-OLVYxt/receipt.json)
- **OBSERVED — no stale effects.** Guarded prompt rejected and draft restored; stale running Escape suppressed. Unguarded both actual requests crossed the local action boundary, as above.
- **OBSERVED — old read publication does not cross new cut.** The initial local concurrent-newest failure and corrected fence-retirement gate force a genuine local ordering issue, even with no remote wait.

**INFERRED.** Carry these as product gates. Performance requires declared device/load and real network/paint observation. Correctness does not depend on a fast benchmark and must remain true under late, refused and superseded responses.

## Run and proof boundaries

**OBSERVED.** Unchanged vendor pin `521ceac004e59fbbfca0929596107cd8430f2b26`, Bun 1.4.4, macOS, actual native TUI, synthetic in-process scoped fetch, local SQLite WAL/FULL. Main switch suite 111 cells including three boundary controls, exit 0; final paint suite 16 cells, exit 0; targeted suite nine cells, exit 0; record-incarnation negative completed. Main positive start/end one-minute load min/median/max 15.93/20.99/23.23. Targeted lower-load cells separately exercise actual prior-file reopen and the explicit active-map route corrected after the main timing matrix. Predictions were written before execution, SHA-256 `a4b488358c271eb34987e01b19d7930b942abeeac39823de2cccec0861a6f731`. No product/vendor edits or MCP. [Predictions](predictions.md) · [Full paint batch](paint-final2.log) · [Switch matrix](switch-final.log) · [Targeted controls](targeted-final.log) · [Record negative](record-negative.log) · [Fixture](code/tui-probe.tsx)

**OBSERVED.** Reproduce three deciding cells from repository root:

```sh
bun tmp/2026-12-04-experiments/sol-return/round6/code/build.ts "$PWD/tmp/2026-12-04-experiments/sol-return/round6/native/bin-two"
bun tmp/2026-12-04-experiments/sol-return/round6/run.ts paint-prefetch phone
bun tmp/2026-12-04-experiments/sol-return/round6/run.ts paint-public-end phone
bun tmp/2026-12-04-experiments/sol-return/round6/run.ts switch-reverted phone 50k
```

**OBSERVED.** I reran all three commands against the final fixture build. Exit 0; cached-page motion and second key behavior reproduced, guarded End stayed at tail, and the 50 KiB reverted phone window painted truthfully at 33 ms and became current at 940 ms. [Rerun receipt](rerun-commands.log)

**UNRESOLVED.** Real integrated Router/network/handset; protected cache authorization and eviction; arbitrary group layouts, mouse/wheel/held-key and concurrent navigation, scoped plugin lifecycle; all physical frames, production action authority and latency distribution. The tests establish native local interactions under injected availability waits, not an actual link measurement.
