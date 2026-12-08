# S4b Schedules and Runs (Central + Mac Router + `/mcp/coordination` + CLI)

Cold-start verification recipe for `schedules-and-runs/DEL-02`: Central S4b schedule and `U16` run-log storage (migration `0023`), firing/retry/timeout/60-day-retention engine, authenticated machine-link RPCs (`ScheduleCommandRpc`, `StartScheduleRun`, `ReportScheduleRunOutcomeRpc`), Mac Router schedule execution (including loading unloaded sessions), `ScheduleCoordinator`, `ScheduleOperations`, all 9 `/mcp/coordination` schedule/run tools, and `agent-collaboration schedule ...`.

## Scope and Named Stand-in Boundary

- **Covered locally (real code paths, injected `ManualClock` where time-driven):**
  1. `fleet-schedules` port isolation (`D100` / `V2` Case 2: zero direct `agent-automation` dependency; timing types imported via `workspace_model::automation_timing`) and Mac surface isolation (`switchboard-coordination-ports` only).
  2. Central schedule and `U16` run-log schema (`0023_s4b_schedules_and_runs.sql`), partial unique index for `ownThread` exclusivity across all states vs multi-schedule `existingSession`, byte-bounded keyset pagination (`List` ascending, `RunsList` descending), write idempotency (`automation_operation_receipts`), engine due/3-retry/15-minute-window/timeout/overlap-`Missed`/`CO3`-inclusive-end execution, and cross-machine report refusal on **both** Tokio and local `workerd` (`collaboration-central-cloudflare`, default + `link` variants).
  3. Mac Router `MacCallKind::StartScheduleRun` capability advertisement and handler (`switchboard-message-system`), `ManagedAcpScheduleAdapter` (opening unloaded sessions via `LoadPolicy::MayLoad`, busy/blocked/gone start refusals, exact turn `TurnAccepted -> TurnFinished`/`TurnFailed` reporting), `ScheduleCoordinator`, `ScheduleOperations`, 9 `/mcp/coordination` MCP tools & golden success schemas (see the [endpoint schema inventories](../../../../crates/collaboration-mcp/src/mcp_server/tests/inspect_snapshot_tests.rs); zero schedule tools on `/mcp/session` or `/mcp/workspace`), `CollaborationClient`, and un-retired `agent-collaboration schedule ...` CLI.
  4. Joined end-to-end Tokio Central + real WebSocket machine link + Mac `MessageSystem` + `/mcp/coordination` (`codex-router-host::integration joined_schedule_stack`) using real `RegisterFleetSessionRpc` `(CentralSessionId, SessionSecret)` proofs.
- **Explicit unverified boundary:**
  - Production `codex-router-host` startup (`crates/codex-router-host/src/collaboration_runtime/message_startup.rs`) wires `ScheduleCoordinator` to the shared persisted `provider_session_records` `LocalSessionProofProvider` alongside Wakes. Live deployed staging two-Mac schedule execution remains separate and requires staging authorization.

## Commands (Run from Repository Root)

Always run Cargo / Node / `worker-build` commands with `env -u CC -u CXX`. Never run `prepare-sqlx.ts` concurrently with Cargo.

### 1. Central S4b Schedules & Runs (Tokio + Workerd Conformance)

```sh
env -u CC -u CXX node verification/tooling/prepare-sqlx.ts --check
env -u CC -u CXX cargo nextest run -p fleet-storage-schema -p fleet-schedules -p collaboration-central-core -p collaboration-central-tokio -p central-link-call-composition
```

Rebuild both unoptimized `collaboration-central-cloudflare` test-support Workerd bundles (matching `.github/workflows/ci.yml`), run the TypeScript and Rust Workerd suites, and confirm no orphaned `workerd` process remains:

```sh
env -u CC -u CXX CARGO_PROFILE_DEV_OPT_LEVEL=1 worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir build-test-support -- --locked --features test-support
env -u CC -u CXX CARGO_PROFILE_DEV_OPT_LEVEL=1 worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir build-link-test-support -- --locked --no-default-features --features link,test-support
env -u CC -u CXX pnpm --dir verification run test:workerd
env -u CC -u CXX cargo nextest run --locked -p collaboration-central-cloudflare --features test-support --test integration -E 'test(/s4b_schedule|admission_negatives|migration/)'
pgrep -x workerd || true
```

### 2. Mac Router Execution, `/mcp/coordination`, CLI, and Joined End-to-End Stack

```sh
env -u CC -u CXX cargo nextest run \
  -p switchboard-message-system \
  -p collaboration-service \
  -p collaboration-mcp \
  -p collaboration-client \
  -p agent-collaboration \
  -p workspace-architecture-check \
  -E 'not binary(e2e)'

env -u CC -u CXX cargo nextest run -p codex-router-host -E 'test(/joined_schedule_stack|schedule_delivery|message_startup/)'
```

### 3. Static & Architecture Gates

```sh
env -u CC -u CXX cargo clippy --workspace --all-targets -- -D warnings
env -u CC -u CXX cargo clippy --locked --manifest-path crates/collaboration-central-cloudflare/Cargo.toml --target wasm32-unknown-unknown --all-features -- -D warnings
env -u CC -u CXX cargo clippy --locked -p collaboration-central-core -p fleet-runtime-ports -p fleet-contracts -p fleet-runtime -p fleet-storage-schema -p fleet-workspace-access -p fleet-engine --target wasm32-unknown-unknown --lib -- -D warnings
env -u CC -u CXX cargo nextest run -p workspace-architecture-check --run-ignored only
cargo fmt --all -- --check
node verification/tooling/check-rust-file-size.ts
```

## Deciding Evidence

- **Central parity:** `s4b_schedule_rpc_scenarios` and `s4b_schedule_run_scenarios` pass identically on Tokio and local `workerd` (covering all 9 operations, `SessionProofNotAccepted`/`AuthorityLapsed` skipping alarm publication, byte-bounded `List`/`RunsList` pages under `LINK_MAX_EGRESS_TEXT_BYTES`, capability-gated `StartScheduleRun`, failed-send recovery, 3 retries on 5-minute marks, run timeout, overlap `Missed(PreviousRunStillRunning)`, and cross-machine run-report refusal).
- **Mac execution & unloaded-session open:** `provider_schedule_delivery::*` proves loading an unloaded ACP session (`LoadPolicy::MayLoad`) before prompting, exact `TurnAccepted -> TurnFinished`/`TurnFailed` reporting, busy/blocked/gone start refusals, and leaving ambiguous post-submit turns unresolved instead of risking duplicate submission.
- **Joined end-to-end proof:** `joined_schedule_stack::*` proves `/mcp/coordination` schedule creation -> `ownThread` exclusivity vs `existingSession` multi-schedule -> Central fire -> WebSocket `StartScheduleRun` -> Mac outcome reports -> `U16` `schedule_runs_list` / `schedule_run_show` readback with frozen instruction isolation across `schedule_update_instruction`, `Failed`/`TimedOut`/3-retry `Missed`/overlap `Missed`, disable/re-enable preserving prior runs without catching up disabled marks, and inclusive `CO3` `ends_at` finishing without late runs.
- **Surface, port isolation & schema contract:** `/mcp/coordination` serves all 9 schedule/run tools alongside wakes and messages, zero schedule tools appear on `/mcp/session` or `/mcp/workspace`, the [Coordination success-schema snapshot](../../../../crates/collaboration-mcp/src/mcp_server/snapshots/coordination_success_schemas.json) matches the registered Coordination success schemas, `workspace-architecture-check` confirms `fleet-schedules` has no direct `agent-automation` edge and zero module-cycle growth, and `agent-collaboration schedule` commands succeed over the served coordination socket.
