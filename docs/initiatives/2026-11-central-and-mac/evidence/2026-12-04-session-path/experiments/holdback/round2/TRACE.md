# Demand-driven paging trace

- OBSERVED — Predictions precede measurements. Read the common brief and the client's Round 3 and 4 findings. This is design evidence confined to this scratch directory and the direct, one-connection packet pump. The watched file is the handback.
- INFERRED — Use local full-page readiness outside publication as the edge metric. Keep live and small downstream control records on their own priority streams. Reuse Round 1's virtual access path and sample queues, with actual reverse interest messages for demand, progress and abandonment.
- OBSERVED — The earlier BoringSSL build directory no longer exists. Copied the existing compatible cached libraries and headers into this experiment directory so the offline build survives another worker's cleanup.
- INFERRED — Preserve the client's 99 older-page byte generator for ordinary reading. Home groups the older range by up to 200 messages. Reversible fixture choices are a 4 s scroll cutoff with an End, a later 20 s reading pass, Home End at 2.2 s, five other 100 kB requests, and a 31-background request stress. A one-pending-prepend model coalesces additional gestures behind an unresolved edge.
- INFERRED — An applied-position report accounts for validated staged bytes independently of local-page readiness. Included a whole-page-only red, no-background Home, the pure drain counterpart for reset, and an ordered-lane reset when all frames can be abandoned. The bounded-range hypothesis uses K active 16 KiB records, independently from the client read size.
- OBSERVED — The primary signed build completed 507 steady cells, 135 break cells and 97 unit/repeat cells per library/controller pair. The initial fixed 950 ms worse-phone cut sometimes preceded the first delivered payload. Added matched later downshift/outage probes and recorded positive incomplete staged prefixes. The supplemental build also validated actual reordered payload bytes and separated fresh-association restart from byte-offset resume.
- OBSERVED — The third archived binary ran 58 extended-reading cases per pair and byte-for-byte reproduced the two decisive Quinn BBR K = 3 phone Home rows. The reducer accepted 3,452 packet cells, 8 fresh-association policy cases and every sampled trajectory. All accepted phases exited 0. [Reducer receipt](matrix-validation.log)
- OBSERVED — All writes stayed below this assignment directory. Direct handoff is the watched file, per the commission. The signed binaries, raw CSVs, lockfile and local clock-patch sources remain available.
- OBSERVED — After all worker receipts closed, cleaned only the isolated Round 2 Cargo release profile. Cargo removed 1,017 files, and the filesystem reported 448,668 KiB more available immediately afterward. The signed executable copies, all build logs and the raw evidence remain. [Cleanup receipt](cleanup.receipt)

## Reproduce

```sh
round2_dir=tmp/2026-12-04-experiments/sol-holdback/round2
bash "$round2_dir/code/cargo-local.sh" build --release --bin page-demand
scripts/cargo_debug_signing_runner.sh --sign-only "$round2_dir/code/target/release/page-demand"
"$round2_dir/bin/page-demand-long" quinn bbr primary "$round2_dir/repro-series.csv" 'phone,home-stay,3,none,page-reset,off,client-page,29'
"$round2_dir/bin/page-demand-full" quiche bbr2 reconnect
node "$round2_dir/render.mts"
```

**OBSERVED —** The original signed runner is `bin/page-demand`. The `-full` variant adds the explicit mid-page fault and restart/resume cases plus true synthetic record reordering. The `-long` variant adds extended reading. [Binary and lockfile hashes](build-hashes.txt)
