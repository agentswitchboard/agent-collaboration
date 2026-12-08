# Isolated scheduling and admission probes

OBSERVED · All assertions passed, Quinn program exit 0 and quiche program exit 0. Quinn used 0.11.12/0.11.19 with its default Cubic for these isolated loopback probes, separate from the BBR workload. Quiche used raw upstream 0.30.1 at `499e8a28828880b43b9c1b4d4a8f9a85c5a98e39`, with Cubic. The quiche pair directly pumps packets between two real connections in one process.

| Probe | Setup | Old bytes seen before new | Intermediate-rank bytes seen | First new payload bytes | Elapsed, raw only |
|---|---|---:|---:|---:|---:|
| Quinn flip | Loopback, two queued 6,000 B streams | 5,116 | 0 | 1,391 | 0.66 ms |
| Quinn flip | Loopback, third stream already queued at intermediate rank | 1,423 | 6,000 | 1,106 | 0.50 ms |
| Quinn flip | 25 ms each way with 2 ms packet spacing, two streams | 1,297 | 0 | 1,297 | 29.00 ms |
| Quinn flip | Same relay, third stream at intermediate rank | 1,297 | 6,000 | 476 | 37.81 ms |
| Quiche flip | In-memory packet pump, two queued 3,000 B streams | 0 | 0 | 1,161 in packet 1 | 4 µs local |
| Quiche flip | Same pump, third stream at intermediate rank | 0 | 0 | 1,161 in packet 1 | 4 µs local |

OBSERVED · Quinn snapshots receiver application progress. Multiple packets can become readable in one executor turn, especially on unshaped loopback, so the old byte count is an application observation. The spaced relay exposes the first old frame and the entire guard stream. The quiche pump examines one packet at a time. The shaped relay is causal instrumentation for the probes and is distinct from the matrix's link shaper.

| Admission probe | Capacity filled by bulk | First writable signal | Bulk resubmission at first wake | Urgent initial wait, raw only |
|---|---:|---|---:|---:|
| Quinn loopback, poll bulk then urgent | 8,192 B local send window | Urgent, then bulk | 0 | 1.07 ms |
| Quinn loopback, poll urgent then bulk | 8,192 B local send window | Bulk, then urgent | 8,192 B, urgent still pending | 4.77 ms |
| Quinn 25 ms each way, poll bulk then urgent | 8,192 B local send window | Urgent, then bulk | 0 | 72.79 ms |
| Quinn 25 ms each way, poll urgent then bulk | 8,192 B local send window | Bulk, then urgent | 8,192 B, urgent still pending | 157.47 ms |
| Quiche connection flow limit | 8,192 B peer receive credit | `writable()` gives [urgent, bulk] after MAX_DATA | 0 | 117 µs local |
| Quiche connection flow limit with held feedback | 8,192 B peer receive credit | Same priority-sorted result once MAX_DATA is delivered | 0 | 93.12 ms including the observed 92.24 ms injected hold |
| Quiche transmit capacity limit | 12,000 B current congestion-based admission | Urgent from `stream_writable_next()` after feedback | 0 | 59 µs local |

OBSERVED · In Quinn both writers started pending. The controlled executor deliberately repolled the bulk future first when it was woken first. It consumed the newly opened room in both of those cases, and urgent remained pending. This demonstrates an allowed admission order. It does not assign that order to every Tokio execution. Quiche's nonempty urgent write initially returned `Done` with zero capacity in both the flow and congestion cases.

OBSERVED · The later probe trial ran with a noisy timer after standalone preflight. Quinn ticker windows reached 10.1 ms p99 and the native wake path reached 24.1 ms p99. The quiche 50 ms deliberate sleep took 92.2 ms on the spare Mac. The byte order, pending/ready transitions and per-packet selection remain usable. The raw elapsed values do not resolve small latency differences. One Quinn fresh-lane trial placed a new rank-80 stream's bytes ahead of the already pending background stream, with 30.28 ms raw completion for the 3,000 B marker. Its conclusion is the selection order.

OBSERVED · [Raw stdout, stderr, exit codes and load receipts](probe-raw/). The raw counterpart on the spare Mac is `/private/tmp/claude-experiments-2026-12-04/sol-priorities/probes/`.

## Rerun after the passing matrix preflight · Cubic

OBSERVED · Both binaries exited 0 again before the first workload cell. On the shaped 25 ms one-way Quinn probe, the two-stream flip received 1,297 old-rank bytes before preferred bytes at 28.13 ms. The guarded flip received 1,297 old-rank bytes and all 6,000 intermediate-rank bytes before preferred bytes at 36.71 ms. A newly opened rank-80 lane still arrived ahead of the already pending rank-40 payload. The urgent writer admitted at 62.07 ms when it was woken and polled first. When bulk woke first, its controlled repoll took all 8,192 B again, and urgent admitted at 124.20 ms. This is an extra feedback round in this probe. Individual 100-tick windows had p99 up to 4.25 ms and the maximum overshoot was 7.15 ms, so the two wake-path times differ by much more than the observed jitter. The 8.58 ms gap between flip variants is too close to that jitter for a general time estimate. [Quinn rerun receipt](probe-raw/quinn-priority-probes.json)

OBSERVED · Quiche again selected the improved rank in the first emitted packet in both layouts. At zero capacity it reported no normal writable stream and urgent admission returned `Done`. After MAX_DATA or congestion room came back, priority iteration offered urgent first. The immediate flow-credit and congestion cases completed locally in 49 and 47 µs. The controlled 50.00 ms hold delayed admission to 50.08 ms. This is a programmed hold of capacity feedback, with no claim about quiche's RTT on the shaped Quinn link. [Quiche rerun receipt](probe-raw/quiche-priority-probe.json)
