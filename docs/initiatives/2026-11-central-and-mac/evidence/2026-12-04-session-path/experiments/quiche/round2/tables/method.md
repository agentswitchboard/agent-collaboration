# Fixture and receipts

**OBSERVED.** The copied composed source and toolchain are under `../code/`. The scratch build uses the copied, already built BoringSSL libraries and the pinned Cargo lockfile. A baseline binary was signed and retained before the driver change. The isolated package added a 137,000-byte page, a path-retirement counterfactual and read-only offset observers. The product checkout and the original Sol's files received no writes. [Builds](build-baseline.log) · [Final build](build-final.log) · [Digests](binary-hashes.log)

**SOURCE.** The minimal fixture uses the original cable's profiles and burst model with its unrelated early blackout disabled. It starts one server-initiated, unidirectional reliable stream and waits for at least 4,096 B of its real prefix with more data on the wire. Both peers' virtual protocol clocks advance in 1 ms ticks. Capped has 25 ms one-way delay, no injected burst loss, and a 1 MiB/s cap. Phone has 150 ms one-way delay, 5% burst loss, and 256 KiB/s downstream. The synthetic payload, one connection per cell and both interfaces' packet deliveries stay local to the process. Both stacks use their normal QUIC encryption, stream parsing and recovery. The fixture supplies packet transit time and reachability. [Minimal source](../code/src/migration_probe.rs) · [Cable](../code/src/journey_wire.rs) · [Profiles](../code/src/holdback_support.rs#L23)

**SOURCE.** Before commit the writer can submit up to 64 KiB. It supplies the remaining page after commit, so a fast old link cannot complete the entire page before the address-change arm is reached. The immediate arms hit the same prefix-trigger rule. The validated-retain arm keeps both address pairs eligible through original-page FIN. The validated-cut arm makes the old address unreachable when it sees the server choose the validated new path. The last-old-packet control stores the last stale original encrypted packet seen by the cable and releases just that one after peer switch and a bounded hold. This stimulates a real old-path acknowledgement without forging one. [Run logic](../code/src/migration_probe.rs) · [Stale-packet control](../code/src/journey_wire.rs)

**SOURCE.** Byte retransmission counts join duplicate ranges of emitted STREAM payload. They include repeats dropped by the cable and exclude QUIC header bytes, ACKs and empty FIN. In the hard-cut case the captured old-flight list also records each original packet number, stream byte offset and length, the old congestion-accounted packet flight, and the largest ACK known to that path's recovery code. CCA name `bbr` selects Quinn BBRv1. Name `bbr2` selects quiche BBRv2. The port test changes the port with the same IPv4 address. The IP test changes the IPv4 address and port together. [Raw instrumentation](../code/vendor/upstream/quiche/src/lib.rs) · [Quinn packet trace](../code/vendor/quinn-proto/src/connection/packet_builder.rs)

**OBSERVED.** The spine of the causal test is a single routing change at the same port trigger. Immediate cut stalled. Leaving all old traffic reachable finished. Re-delivering one original old packet in the otherwise hard-cut capped test advanced the old ACK frontier and finished. Leaving only a partially higher old frontier on phone BBRv2 moved the next gap but left the page stalled. Explicit send calls, CID exhaustion and candidate validation were checked independently. All 168 isolated scenarios produced an observation and exit 0, including open deadlines. A timeout with a correct partial prefix is a measured outcome. [Results](migration-results.json) · [Local load](matrix.host)

**OBSERVED.** The composed counterfactual preserved the original journey and changed only migration and its observations. The three policies were original cut, immediate overlap, and candidate validation followed by overlap. The client-side-validation follow-up both recorded peer selection and rechecked the active route at the instant of page completion. TLS/transport state and packet sequence can vary on a repeated composed seed. Finishing on the old active path or never entering the migration phase stays independent from completing on the new path. Both failures and the completed early baseline are retained under `../runs/`. [Main composed results](migration-results.json) · [Phone follow-up](composed-followup.json) · [Local load](composed-matrix.host)

## Commands

**OBSERVED.** Build from the repository root using the prebuilt BoringSSL retained in the round-two tree. The release executables were signed using the repository runner. The exact wall time of the three direct minimal invocations is recorded under `../runs/rerun-*.time`.

**OBSERVED.** After the runs exited, cleanup removed only the copied package's Cargo build directory. Available filesystem space rose by 443,744 KiB. The signed runners, rerun receipts, raw source and prebuilt BoringSSL remain in the round-two tree. [Cleanup](cleanup.log)

```sh
r2=tmp/2026-12-04-experiments/sol-quiche/round2
/bin/bash "$r2/code/cargo-local.sh" build --locked --release --bin migration-probe --bin compose
scripts/cargo_debug_signing_runner.sh --sign-only \
  "$r2/code/target/release/migration-probe" "$r2/code/target/release/compose"
ROUND2_MIGRATION=validated "$r2/bin/compose-counterfactual" \
  quiche bbr2 phone race-retry 29 "$r2/runs/replay-validated-bbr2-phone"
node "$r2/code/summarize-migration.mjs" "$r2/runs"
```
