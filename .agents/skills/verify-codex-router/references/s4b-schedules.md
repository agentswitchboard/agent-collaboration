# S4b Schedules and Runs (Central + Mac Router + `/mcp/coordination` + CLI)

Cold-start verification recipe for `schedules-and-runs/DEL-02`: Central S4b schedule and `U16` run-log storage (migration `0023`), firing/retry/timeout/60-day-retention engine, authenticated machine-link RPCs (`ScheduleCommandRpc`, `StartScheduleRun`, `ReportScheduleRunOutcomeRpc`), Mac Router schedule execution (including loading unloaded sessions), `ScheduleCoordinator`, `ScheduleOperations`, all 9 `/mcp/coordination` schedule/run tools, and `agent-collaboration schedule ...`.

## Scope and Named Stand-in Boundary

- **Covered locally (real code paths, injected `ManualClock` where time-driven):**
  1. `fleet-schedules` port isolation (`D100` / `V2` Case 2: zero direct `agent-automation` dependency; timing types imported via `workspace_model::automation_timing`) and Mac surface isolation (`switchboard-coordination-ports` only).
  2. Central schedule and `U16` run-log schema (`0023_s4b_schedules_and_runs.sql`), partial unique index for `ownThread` exclusivity across all states vs multi-schedule `existingSession`, byte-bounded keyset pagination (`List` ascending, `RunsList` descending), write idempotency (`automation_operation_receipts`), engine due/3-retry/15-minute-window/timeout/overlap-`Missed`/`CO3`-inclusive-end execution, and cross-machine report refusal on **both** Tokio and local `workerd` (`collaboration-central-cloudflare`, default + `link` variants).
  3. Mac Router `MacCallKind::StartScheduleRun` capability advertisement and handler (`switchboard-message-system`), composite schedule delivery (`CompositeScheduledPromptRunner` in `crates/collaboration-runtime/src/scheduled_prompt_outcomes.rs`, wired by `crates/codex-router-host/src/provider_schedule_delivery.rs` and `crates/codex-router-host/src/collaboration_runtime/message_startup.rs`) chaining managed ACP (`ScheduledPromptRunner` in `crates/collaboration-runtime/src/scheduled_prompt_runner.rs`, opening unloaded sessions via `LoadPolicy::MayLoad`, keeping store-read failures and ambiguous ownership terminal) to native Codex (`NativeScheduledPromptRunner` in `crates/collaboration-runtime/src/native_scheduled_prompt_runner.rs` backed by the pure `NativeScheduleRunMachine` in `crates/provider-session-machines/src/native_scheduled_prompt.rs` and shared parser `crates/collaboration-runtime/src/native_thread_status.rs`), `ScheduleCoordinator`, `ScheduleOperations`, 9 `/mcp/coordination` MCP tools & golden success schemas (see the [endpoint schema inventories](../../../../crates/collaboration-mcp/src/mcp_server/tests/inspect_snapshot_tests.rs); zero schedule tools on `/mcp/session` or `/mcp/workspace`), `CollaborationClient`, and un-retired `agent-collaboration schedule ...` CLI.
  4. Joined end-to-end Tokio Central + real WebSocket machine link + Mac `MessageSystem` + `/mcp/coordination` (`codex-router-host::integration joined_schedule_stack`) using real `RegisterFleetSessionRpc` `(CentralSessionId, SessionSecret)` proofs.
  5. Isolated Tier 4 real `codex app-server` native schedule delivery using installed `codex` on `PATH`, a private temporary `CODEX_HOME`, real schema export (`crates/codex-native-integration/src/native_schema_export.rs`), and a loopback mock OpenAI Responses SSE HTTP server (`requires_openai_auth = false`, zero live LLM tokens, zero touches to normal `$HOME/.codex` or `$HOME/.codex-router`).
- **Explicit unverified boundary:**
  - Native Codex interactive Central approval custody (routing native Codex approvals through Switchboard web/TUI) is deferred to `M5c`; until then, `RouterOpened` native scheduled turns fail closed immediately on approval callbacks, and `LoadedAtRead` turns grant a 60 s injected-clock grace window for an attached local Codex client before failing closed.
  - Production `codex-router-host` startup (`crates/codex-router-host/src/collaboration_runtime/message_startup.rs`) wires `ScheduleCoordinator` to the shared persisted `provider_session_records` `LocalSessionProofProvider` alongside Wakes. Live deployed staging two-Mac schedule execution and production Mac Router upgrade/replacement remain separate and require explicit authorization.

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

### 2. Mac Router Execution (ACP + Native Codex), `/mcp/coordination`, CLI, and Joined End-to-End Stack

```sh
env -u CC -u CXX cargo nextest run -p provider-session-machines --success-output immediate -- native_scheduled_prompt scheduled_prompt
env -u CC -u CXX cargo nextest run -p collaboration-runtime -- native_scheduled_prompt_runner scheduled_prompt_runner native_message_dispatch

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

### 3. Tier 4 Isolated Real `codex app-server` Native Schedule Delivery Journey

Drive the compiled `CompositeScheduledPromptRunner` and `NativeScheduledPromptRunner` (`crates/collaboration-runtime/src/native_scheduled_prompt_runner.rs`) directly against the installed `codex` binary resolved on `PATH` (`codex --version`), using:

- A private temporary root (`mktemp -d /tmp/router-sched-1-t4.XXXXXX`, deleted on exit) holding an isolated `CODEX_HOME`, a trusted working directory, and Unix domain sockets (`codex app-server --listen unix://<temp>/app.sock` with `CODEX_HOME=<temp>/codex_home` and `CODEX_INTERNAL_APP_SERVER_REMOTE_CONTROL_DISABLED=1`). Never touch `$HOME/.codex`, `$HOME/.codex-router`, or any running production Router.
- Real schema export from that `codex` binary via `NativeSchemaExport::generate` (`crates/codex-native-integration/src/native_schema_export.rs`) loaded into `NativePayloadSchemas::from_bundle` on `NativeControlBackend.gate`.
- A loopback mock OpenAI Responses SSE HTTP server (`127.0.0.1:0`, `wire_api = "responses"`, `requires_openai_auth = false`, `supports_websockets = false`, `approval_policy = "on-request"`, `sandbox_mode = "workspace-write"`, `model_reasoning_effort = "medium"`) with zero live LLM calls.

Verify all six sub-journeys through the compiled runner (with `ManualClock` controlling grace timing and a raw WebSocket observer capturing unmodified server notification frames):

1. **(a) Already-loaded `idle` thread + raw notification frame check:** Run `CompositeScheduledPromptRunner` (with a `NotOwned` first tier) against a loaded `idle` thread -> assert `mark_submission_started` once, `TurnAccepted` -> `TurnFinished`, and log raw `turn/completed` frame bytes to confirm whether raw Codex notifications omit `"id"`.
2. **(b) `notLoaded` persisted thread resumed by Router:** Restart a fresh `codex app-server` on the same isolated `CODEX_HOME`, confirm pre-read reports `notLoaded`, run `NativeScheduledPromptRunner` -> assert `TurnAccepted` -> `TurnFinished`, and verify via `thread/resume` readback that `cwd`, `model`, `approvalPolicy`, `sandbox`, and `reasoningEffort` match the original persisted thread.
3. **(c) Active turn busy refusal:** Hold an open SSE stream on a second client's active turn -> run `NativeScheduledPromptRunner` -> assert `StartFailed(SessionBusy)` with `submission_started == false` (`0` marks).
4. **(d) `RouterOpened` `notLoaded` approval fail-closed:** Restart a fresh `codex app-server` so the thread is `notLoaded`, have the mock SSE emit an escalated `exec_command` tool call triggering `item/commandExecution/requestApproval` -> assert `NativeScheduledPromptRunner` immediately replies `{"decision":"cancel"}` + `turn/interrupt` (zero grace waits registered) and reports `TurnFailed` (`"The scheduled turn needed an approval that this build cannot answer without an attached Codex client."`), leaving the turn `interrupted`.
5. **(e) `LoadedAtRead` two-client approval (`serverRequest/resolved` vs 60 s grace expiry):**
   - **(e1) Attending client answers:** With a second client keeping the thread loaded (`idle`), trigger `item/commandExecution/requestApproval`; confirm `NativeScheduledPromptRunner` registers a 60 s `ManualClock` grace wait without writing a refusal; have the attending client reply `{"decision":"accept"}` -> observe raw `serverRequest/resolved` -> assert `NativeScheduledPromptRunner` clears grace and reports `TurnFinished`.
   - **(e2) Unanswered grace expiry:** Disconnect all other clients so the thread remains loaded `idle` (`LoadedAtRead`); trigger `item/commandExecution/requestApproval`; advance `ManualClock` by 59 s (still observing), then 1 s (60 s total) -> assert `NativeScheduledPromptRunner` sends `{"decision":"cancel"}` + `turn/interrupt` and reports `TurnFailed` (`"The scheduled turn needed an approval that went unanswered."`).
6. **(f) Held-SSE-past-disconnect persistence:** Hold the mock SSE stream open after `TurnAccepted` and drop/abort the `NativeScheduledPromptRunner` future (simulating run-timeout cancellation) -> verify `ScheduledThreadLease` is released, a fresh client `thread/read` observes `thread.status.type == "active"` while SSE remains held, and after releasing SSE the thread settles `idle` with the last turn `status == "completed"`.

Confirm every spawned `codex app-server` process is killed and the temporary `CODEX_HOME` directory is removed on exit; retain the raw transcript only in private run evidence outside Git.

### 4. Static & Architecture Gates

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
- **Mac execution (ACP + native Codex) & unloaded-session open:** `provider_schedule_delivery::*` (`crates/codex-router-host/src/external_provider_supervisor/provider_schedule_delivery_test.rs`) proves ACP `LoadPolicy::MayLoad` open, composite `NotOwned` fallthrough to native admission, and terminal ACP `StoreReadFailed`/`Ambiguous` isolation; `provider-session-machines` (`crates/provider-session-machines/src/native_scheduled_prompt_test.rs`) proves the pure `NativeScheduleRunMachine` invariants across fixed-seed Hegel cases with full `ReachTracker` coverage; `collaboration-runtime` (`crates/collaboration-runtime/src/native_scheduled_prompt_runner_test.rs`) proves per-thread lease exclusivity, pre-start busy/missing/invalid refusal, ambiguous `StartTurn` silence, dead held-binding disposal vs healthy restoration, `LoadedAtRead` 60 s grace resolution/expiry, `RouterOpened` immediate fail-closed cancel+interrupt, and strict server-message schema/turn-ID/status validation.
- **Tier 4 real `codex app-server` native proof:** The isolated journey against installed `codex` on `PATH` and real exported schemas proves subcases `(a)`–`(f)` directly through compiled `CompositeScheduledPromptRunner` and `NativeScheduledPromptRunner` with verified raw notification framing, preserved resume settings, real `item/commandExecution/requestApproval` + `serverRequest/resolved` handling, and held-SSE-past-disconnect turn survival.
- **Joined end-to-end proof:** `joined_schedule_stack::*` proves `/mcp/coordination` schedule creation -> `ownThread` exclusivity vs `existingSession` multi-schedule -> Central fire -> WebSocket `StartScheduleRun` -> Mac outcome reports -> `U16` `schedule_runs_list` / `schedule_run_show` readback with frozen instruction isolation across `schedule_update_instruction`, `Failed`/`TimedOut`/3-retry `Missed`/overlap `Missed`, disable/re-enable preserving prior runs without catching up disabled marks, and inclusive `CO3` `ends_at` finishing without late runs.
- **Surface, port isolation & schema contract:** `/mcp/coordination` serves all 9 schedule/run tools alongside wakes and messages, zero schedule tools appear on `/mcp/session` or `/mcp/workspace`, the [Coordination success-schema snapshot](../../../../crates/collaboration-mcp/src/mcp_server/snapshots/coordination_success_schemas.json) matches the registered Coordination success schemas, `workspace-architecture-check` confirms `fleet-schedules` has no direct `agent-automation` edge and zero module-cycle growth, and `agent-collaboration schedule` commands succeed over the served coordination socket.
