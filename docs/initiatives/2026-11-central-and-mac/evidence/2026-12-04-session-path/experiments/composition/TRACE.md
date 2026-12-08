# Composition run

- OBSERVED — Predictions precede measurements. The assignment is confined to this scratch directory. Read D26–D30, both transport journeys, the two-device commission, and the preceding paging evidence. No external message channel is needed for this watched handback.
- INFERRED — Try one shared canonical session log, a separate volatile text cursor, a device-owned page-demand generation, and a per-device admission owner. Replace the association separately from each durable or staged position. These are reversible fixture choices. D28 and permission policy remain owner choices.
- INFERRED — Preserve the established 10–20 s blackhole schedule as a comparison. Re-run the original waveform as calibration and record the composed path separately because pages, guarded admission and an extra device change packet ordering.
- OBSERVED — Original Quinn BBR calibration matched the recorded 10,967 ms useful-cut stall and 9,847 ms first post-blackhole large datagram. The composed sample differed materially. [Calibration](results/original-recovery.csv)
- OBSERVED — The initial whole journey exposed old text presented as fresh in the laptop view. Simply suppressing that display while gating the prompt on replay failed the independence check on 16 phone-profile rows. Kept those red receipts. Cold snapshot text anchoring and a separate action-readiness gate corrected the check in all final matrix rows. [Pre-anchor reds](results/pre-anchor)
- OBSERVED — Rebinding sometimes left a page stalled and in other cases stopped live publication too. Added one bounded same-association page attempt when live advanced, followed by one fresh candidate if required. The only raw uncontextualized InvalidState failure occurred in an intermediate retry build. The final 32-row matrix returned named phase outcomes with no command failures. The production cause of the intermediate error remains unresolved. [Intermediate error](results/quiche-cubic-phone-race-retry-29.err)
- OBSERVED — Kept a deliberately late page attempt and previously decoded window across their respective fences. The ledgers carry separate per-device positions and per-stream debt. Tightened quiet admission to check outstanding foreground stage debt as well as the sender's next offset. Added explicit high-priority data and command allowances and measured them per tick.
- OBSERVED — The initial forced missing-Home controls on quiche had an already impaired live lane from the earlier rebind. Re-ran the deadline comparison after normal bounded migration repair. All four guarded cases returned home_needs_coverage at five seconds and then displayed the bottom tail. Removing that deadline failed its named check. [Isolated deadline results](results/recoverable)
- OBSERVED — The signed fixture builds validated 32 matrix runs, 8 guarded wire controls, 24 expected wire failures, 10 model failures, and five targeted tail runs. The final reporting binary reproduced the capped Quinn BBR phase CSV byte for byte. [Validation](validation.log) · [Replay](results/replay/quinn-bbr-capped.receipt)
- OBSERVED — Cleaned only the unused Round 3 Cargo release profile after receipts closed. The filesystem showed 425,528 KiB more available at the next sample. The exact signed runners and all evidence remain. [Cleanup](cleanup.receipt)

## Run identities

- OBSERVED — The main matrix and most packet controls use the signed compose-positions binary. The late live-lane diagnostics use compose-tail and the repaired missing-Home deadline comparison uses compose-report. The standalone calibration uses the archived transport-return-race binary with the original program. [Hashes](build-hashes.txt)

```sh
round3_dir=tmp/2026-12-04-experiments/sol-holdback/round3
"$round3_dir/bin/compose-report" guards
"$round3_dir/bin/compose-report" quinn bbr capped race-retry 29 "$round3_dir/repro" 
"$round3_dir/bin/compose-report" quinn bbr capped lease-probe 29 "$round3_dir/window-negative" window
node "$round3_dir/render.mts"
```
