# QUIC hard-cut recovery

**OBSERVED.** Stock quiche 0.30.1 reproduced the stall in all 12 hard-cut cells. The caller-only and patch parts of the bet are still under test.

| Arm | Page continues after cut | Page finishes after cut | Page bytes resent | Quiche source change |
|---|---|---|---|---|
| Stock 0.30.1 | 12/12, 165–952 ms | 0/12 by 18,000 ms | 2,336–16,328 B | No |
| Old-path re-probe | 12/12, 185–1,380 ms | 0/12 by 18,000 ms | 2,336–16,328 B | No |
| Retire old-path CID | 12/12, 162–619 ms | 0/12 by 18,000 ms | 2,336–16,330 B | No |
| Retire old-path CID at sender | 12/12, 162–619 ms | 0/12 by 18,000 ms | 2,336–16,330 B | No |
| Retire old-path CID at both peers | 12/12, 162–619 ms | 0/12 by 18,000 ms | 2,336–16,330 B | No |
| Mark old path failed or abandon it | No callable public arm | — | — | Yes |
| Fresh-stream range | 12/12, 162–619 ms | 12/12, 1,683–7,090 ms | 132,327–155,643 B | No |
| Recovery patch | 12/12, 108–619 ms | 12/12, 302–4,625 ms | 7,008–23,478 B | Yes |
| Quinn, three cuts | Pending | Pending | Pending | — |
| Quinn, cut during loss burst | Pending | Pending | Pending | — |
| Quinn, reverse stream | Pending | Pending | Pending | — |
| Quinn, handshake cut | Pending | Pending | Pending | — |

**OBSERVED.** Stock control used the copied Round 2 signed binary. All 12 commands exited 0. The capped/Cubic/29 cell continued at 165 ms, resent 2,336 B and stalled at byte 7,009. The phone/BBRv2/83 cell continued at 926 ms, resent 16,328 B and stopped at the same byte. Timings are simulated. [All stock exits](runs/control.exit) · [Host load](runs/control.host)

[Predictions](predictions.md)

**SOURCE.** The released public `probe_path` requests validation and `retire_dcid` changes CID assignment. Failure itself is reached through loss timers and the private `Path::on_failed_validation`, which sets the failed/inactive state and leaves the recovery ledger in place. The public Rust API has no force-fail or abandon-path call. [Release public methods](https://docs.rs/quiche/0.30.1/src/quiche/lib.rs.html#7324) · [Release validation timeout](https://docs.rs/quiche/0.30.1/src/quiche/path.rs.html#489)
