## WHAT I WAS BUILDING

I built the Mac-to-Central call lane so a Mac service can send a typed call such as CreateFleetSession over its authenticated link and learn whether Central answered, refused it, or may have received it without answering.

## STATE

- Worktree `/Users/shravansunder/code/projects/codex-router.trial-harness-contract-types` is clean at `56b56700d3891b606d00badb339612b8328c236a` on `feat/mac-call-lane`. The call lane has no PR and is unmerged. The Lead received it and put it on hold.
- Its base is `5675aa0a2`. Observed `origin/main` at `cb82bc654` includes custody ownership PR 408 and link/enrollment PR 398. Lease stop/join PR 409 is on `feat/lease-stop-join-exclusions` at `89c83b490`, with the last feature correction at `ddc04c6c4`. PR 409's merge was not present in the observed main ref.

## WHAT WORKS, AND HOW I KNOW

All local receipts are for the call-lane branch as built. Cargo used the repository signing runner, the worktree target and the pinned tools.

- `cargo nextest run --locked --profile ci --test-threads 4 --no-fail-fast -p switchboard-central-link -p central-link-client -p switchboard-central-link-test -p switchboard-message-custody --features switchboard-central-link/test-support` — 264 passed, zero skipped. Native Central returned Reserved and a stored row, refused the wrong organization, and rolled back on CentralFault. A held Central transaction witnessed send before socket loss and the Mac returned AnswerLost. Scripted tests covered correlation, capacity, deadline, enrollment close, pre-Welcome refusal, and both writer directions while the other lane awaited a reply. C5 and custody passed in the same run.
- `bash tmp/2026-11-23-mac-call-lane/wrong-builds.sh` — nine named variants rejected, 12 intended test failures in total, source restored. Hegel ran through nextest with 150 requested histories and default health checks.
- `cargo build --locked -p switchboard-central-link`, `cargo fmt --all -- --check`, and `cargo clippy --locked --workspace --all-targets -- -D warnings` — all exited zero. Scoped Clippy with link test support also exited zero.
- `cargo nextest run --locked --profile default --test-threads 4 -p workspace-architecture-check --run-ignored only --success-output final` — one passed, 122 excluded by selection. The scan covered 100 packages and 105 targets.
- Earlier lease ownership receipts and counts are in the separate R3 handback. I ran no build for this stand-down.

## WHAT IS NOT BUILT OR NOT VERIFIED

- Session-start bridge, Host and executor integration, latest-main integration, live or installed Router, real Keychain, and live provider calls were not run. The scripted peer stands in for wire fault scenarios. The native fixture uses real loopback Central and its storage with a signed fixture token. I did not run Bind, End or an approval call from this new handle against native Central.
- The caller still owns operation-specific reply validation, enrollment and connection currentness at delivery, credential custody, and retry. RegisterRun's existing matching path is separate.
- A queued offer can wait for its socket turn to learn its deadline elapsed. That turn prevents it from sending. The existing custody receive backpressure can delay reading a call reply on the shared stream.

## WHAT I WOULD RIP OUT OR SIMPLIFY

Paths here are repository-relative under the worktree above.

- `crates/central-link-client/src/ready_lane.rs`: CentralReplyExpectation is a boxed closure for a closed set of family-and-target checks. Make it inspectable typed data. Keep the exact target check and avoid retaining the request or its secret.
- `crates/switchboard-central-link/src/central_call_lane.rs`: CallAdmission is an implicit socket lifecycle spread across the gate, queue and socket drop. Put it under the existing socket admission owner, or give it an explicit state-machine-core table if it stays separate. The semaphore and bounded queue both have size eight. The permit must span queue and reply wait, but the bound should have one authority. CallCompletion should say that it owns the outcome sender and slot. The per-call evidence lifecycle already has a checked table in central_call_policy.rs.
- `crates/switchboard-central-link/src/link_driver.rs` and `src/link_driver_calls.rs` in that crate: the big loop repeats timer and write handling. Give the one socket writer a clear turn-selection boundary and keep all reply deadlines there. “Written” in the call policy means first-byte evidence, so name the state for that evidence.
- `crates/switchboard-link-lease/src/lib.rs` and `src/lease_worker.rs` on PR 409: acquisition seal, ending-report seal, cutoff, worker-exit observation and retained receipt make an implicit lifecycle. Model those facts in one state-machine-core machine. Reaper loss is possible during runtime teardown, but the extra task and shared JoinSet make it harder to reason about. Prefer one owner which can prove its children dropped, then see whether the separate outer-loss branch still needs its own machinery. Keep the driver report gate through its physical join. I found no unreachable review case proven safe to delete.

## WHERE THINGS ARE

- Assignment: `/Users/shravansunder/code/projects/codex-router.feat-acp-cli-actions/tmp/2026-11-23-staging-path-briefs/lane-call-lane.md`.
- Call plan, evidence and cleanup: `/Users/shravansunder/code/projects/codex-router.trial-harness-contract-types/tmp/2026-11-23-mac-call-lane/` contains `step-zero.md`, `handback.md`, `final-*.command`, `final-*.log`, `red-*.log`, `wrong-builds.sh` and `wrong-build-cleanup.txt`.
- Prior lease rulings and results: `/Users/shravansunder/code/projects/codex-router.trial-harness-contract-types/tmp/2026-11-23-piece-ownership/` contains `r3-handback.md`, both `lead-rulings-*.md` files, and the R3 receipts. The original lease implementation evidence is in `/Users/shravansunder/code/projects/codex-router.trial-harness-contract-types/tmp/2026-11-23-w2-link-lease/handback.md`.

## RESIDUE

- The worktree above remains in place. Local feature branches remain for the Lead. Shared `target/` is 4.7 GiB. Worktree-local pinned `tmp/rust-tools/` is 57 MiB. Call-lane evidence is 504 KiB, lease ownership evidence 740 KiB and original lease evidence 12 MiB. Older task traces remain under the same `tmp/`.
- The call wrong-build restore directory was removed. No surviving separate wrong-build target or `/private/tmp` artifact is known from this lane. No call-lane build or test process is running. I found no session-owned wake or schedule to cancel.
