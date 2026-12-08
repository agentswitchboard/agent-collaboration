# Holdback experiment trace

- OBSERVED — Read the full common brief including its 21:40 rule. Wrote predictions before reading the round-two harness and before any packet run. Memory lookup found no matching entry. Work home is the supplied experiment folder and the Lead's identified conversation. Controller and queue choices below were reversible fixture decisions.
- OBSERVED — Copied the transport Sol's source, pins, vendored clock patch, and offline build script. Used a private Cargo target and reused the prebuilt BoringSSL library read-only. Local Quinn hooks record ACKed packet bytes and waiting stream payload. The local quiche hook exposes equivalent waiting and largest-emitted offsets. Libraries otherwise make scheduling and recovery decisions. Signed the scratch executable with the repository runner.
- INFERRED — Chose a two-state seeded packet loss process, a 400 ms FIFO admission threshold, a 1 MiB/s independent device application rate and a 120 s simulated trial limit. Used native stream priority in every arm. The physical cap is downlink-only and the reverse direction has the same propagation and loss with 1 MiB/s serialization. Host load is only a receipt because all timing uses the virtual clock.
- INFERRED — Chose an aggregate applied-position window across the six or 32 histories, with cumulative per-stream position reports batched every 50 ms on the existing reverse interest stream. The omission fault suppresses one sample before the reliable write. The serial experiment deliberately serves the focused history before other pages with one outstanding history lane.
- OBSERVED — Initial compile of the new binary failed because trait method scope omitted the parent trait. Added the import and confirmed a signed 16 KiB Quinn/Cubic phone smoke. The matrix uses this build. A subsequent build formatted the scratch sources and added a separately selected direct credit probe. The matrix path did not change in that build.
- OBSERVED — The direct probe fills four 16 KiB uni history streams on a loss-free warmed connection, waits for the history to be ACKed, and exercises independent high-priority downstream live and control writes. With a 64 KiB aggregate receive window both fail until application reads reopen it. With 128 KiB configured, both write before any history reads. The proof isolates connection receive credit from sender queue, packet loss and priority.
- OBSERVED — The standalone binary uses no production process or socket. No subprocess used MCP or asked for approval. Packets were synthetic and never left process memory.
- OBSERVED — Added the 256 KiB serial headroom check at the same 64 KiB stream window, repeated selected phone policies across two more burst seeds, and checked per-stream reopening with explicit reads of 2 KiB and 8 KiB + 1 B. The two additional same-seed worse-phone quiche runs varied at fresh association startup. Kept both and reported their ranges.
- OBSERVED — High fanout made the original writers construct and throw away the same synthetic bytes on many blocked attempts. Switched the remaining cells to a precomputed byte-identical payload slice. The same two Quinn BBR worse-phone position rows were byte-identical before/after. Kept completed prefix rows and complete per-row timelines, with 49 Quinn/Cubic, 63 quiche/Cubic and 45 quiche/BBRv2 missing cells run by the signed optimized binary. All three suffix commands exited 0. Quinn/BBR finished its original 309-cell command at exit 0.
- OBSERVED — The shell refused SIGTERM to the three superseded lab processes after the suffixes completed. Their remaining output is outside the selected snapshots. The signed binaries, raw snapshots, and measurements are already retained. The scratch Cargo target is held while those original processes can still use it. [Signal receipt](resume-stop.receipt)
- OBSERVED — The reducer checked **1,340** unique matrix results against the expected counts, CSV headers, every 100 ms sample's cell and sequence, and the applied-window bound, then wrote the five detail tables. The six direct Cubic probes and ten targeted replay rows have separate receipts. Start/end host load is recorded alongside each matrix, replay and probe execution. [Matrix receipt](matrix-validation.log)
- OBSERVED — Published `FINDINGS.md` after resolving every report link. Submitted the five-line handback to the Lead's exact known machine/session pair through the collaboration CLI. The service first put it in the outbox, then returned `centralMail / unknownSession`. Workspace findings and receipts remain available. [Delivery status](lead-delivery-status.json)
- OBSERVED — The workspace `FINDINGS.md.seen` acknowledgment appeared at 22:46 ET. The direct message receipt still records refusal. The three superseded original commands were still active at the last cleanup check, so the scratch target was held.

## Reproduce

```sh
holdback_dir=tmp/2026-12-04-experiments/sol-holdback
bash "$holdback_dir/code/cargo-local.sh" build --release --bin holdback
scripts/cargo_debug_signing_runner.sh --sign-only "$holdback_dir/code/target/release/holdback"
"$holdback_dir/bin/holdback-resume" quinn cubic probe
"$holdback_dir/bin/holdback-resume" quiche cubic stream-probe
"$holdback_dir/bin/holdback-resume" quinn bbr steady "$holdback_dir/repro-series.csv" position-64 worse
node "$holdback_dir/render.mts"
```

**OBSERVED —** The signed executable kept under `bin/holdback-resume` uses the final fixture sources. The build wrapper expects the same read-only BoringSSL cache as before, from the existing quiche experiment. The cached executable has no build-cache lookup at runtime.
