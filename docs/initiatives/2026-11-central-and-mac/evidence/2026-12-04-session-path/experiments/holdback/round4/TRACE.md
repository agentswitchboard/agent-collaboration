# Bounded tail recovery and oversize staging

- OBSERVED — Wrote predictions before measurements. Both Quinn Cubic phone replays match Round 3 step CSVs byte for byte. All three raw quiche Cubic replays retained the same engine, controller, phone profile, and seed, with varying phase timings and outcomes. Kept both sets.
- INFERRED — Preserve the accepted journey through both original End and action-cut deadlines. Add one bounded recovery attempt afterward, with separate scoped-read and replacement arms. Use a distinct incident slot for transport experiments while keeping the per-device accounting. A scripted explicit retry is a separate attempt, with a local stale state visible between attempts.
- INFERRED — Test the unrun slot collision with a confirmed earlier migration replacement, a planted live-lane hold at the consumer, and End during a verified incomplete Home fill. The scripted hold controls the boundary without claiming a specific packet-loss cause.
- INFERRED — Stage oversized items as manifest-authenticated 4 KiB blocks outside publication. Retain original encoded bytes and separate the UTF-8 character boundary from the authenticated byte cursor. Reopen the partial spool on a new association.
- OBSERVED — The two Quinn controls built from this copy matched the accepted phase CSVs after dropping only the policy label. The quiche natural runs vary even when the added step never fires. An additional anchor repetition failed with a raw InvalidState before End. Three contextual reruns completed. Preserved that failing receipt. [Error](results/anchor/quiche-181-anchor-2.err) · [Diagnostic reruns](results/diagnostic)
- OBSERVED — The first bounded step could reach the action cut while old volatile backlog kept fresh publication pending. Added a separate anchor-only variant on a new tail association. The matched 105 s backlog controls varied that treatment alone. Also isolated retained old application charge and 1 KiB of additional urgent room for the selected recovery writer. [Backlog cases](results/backlog) · [Retirement and reserve](results/reserve)
- OBSERVED — The retained-debt negative initially removed the guard before the ninth incident and failed at migration. Scoped the removal to the new incident and confirmed both intended failures after its End. There was also an initial zsh argument expansion that omitted the reserve flag. Corrected the command and made the arm parser reject unknown reserve labels.
- OBSERVED — Both explicit-retry fade controls preserved the original outcome and stale cut. First-only fade cleared before retry and both recovered. The second fade set left a read-only stale fixture state on both. No real viewport renderer was exercised. [Loss controls](results/final-loss)
- OBSERVED — The reducer checked 42 item receipts, including 12 expected whole-item stalls and 18 completed reconnect resumes. Two corrupted wire blocks failed before any local write. Recovery receipts include one raw earlier command failure, without treating it as an End result. [Validation](validation.log)
- OBSERVED — Removed only the unused Round 4 Cargo release profile after all receipts closed. The next filesystem sample showed 449,972 KiB more available. Kept the signed runners, partial and complete spools, source and receipts. [Cleanup](cleanup.receipt)

## Run identities

- OBSERVED — The accepted five replays used Round 3's compose-positions binary. The natural and forced policy matrix used compose-ninth. Backlog, anchor repetitions and the final fades used compose-final. The scoped old-debt controls used compose-reserve. The item cases used oversize, with the inline sizes from oversize-layout. [Hashes](build-hashes.txt)

```sh
round4_dir=tmp/2026-12-04-experiments/sol-holdback/round4
"$round4_dir/bin/compose-reserve" quinn cubic phone 'ninth:replace:backlog:clear:anchor:retain:reserve' 29 "$round4_dir/repro"
"$round4_dir/bin/oversize" quiche bbr2 phone utf8 resume "$round4_dir/repro-item.part"
node "$round4_dir/render.mts"
```
