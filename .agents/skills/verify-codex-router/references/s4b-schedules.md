# S4b Schedules and Runs (Central + Mac Router + `/mcp/coordination` + CLI)

Cold-start verification recipe for `schedules-and-runs/DEL-02`: Central S4b schedule and `U16` run-log storage (migration `0023`), firing/retry/timeout/60-day-retention engine, authenticated machine-link RPCs (`ScheduleCommandRpc`, `StartScheduleRun`, `ReportScheduleRunOutcomeRpc`), Mac Router schedule execution (including loading unloaded sessions), `ScheduleCoordinator`, `ScheduleOperations`, all 9 `/mcp/coordination` schedule/run tools, and `agent-collaboration schedule ...`.

## Scope and Named Stand-in Boundary

- **Covered locally (real code paths, injected `ManualClock` where time-driven):**
  1. `fleet-schedules` port isolation (`D100` / `V2` Case 2: zero direct `agent-automation` dependency; timing types imported via `workspace_model::automation_timing`) and Mac surface isolation (`switchboard-coordination-ports` only).
  2. Central schedule and `U16` run-log schema (`0023_s4b_schedules_and_runs.sql`), partial unique index for `ownThread` exclusivity across all states vs multi-schedule `existingSession`, byte-bounded keyset pagination (`List` ascending, `RunsList` descending), write idempotency (`automation_operation_receipts`), engine due/3-retry/15-minute-window/timeout/overlap-`Missed`/`CO3`-inclusive-end execution, and cross-machine report refusal on **both** Tokio and local `workerd` (`collaboration-central-cloudflare`, default + `link` variants).
  3. Mac Router `MacCallKind::StartScheduleRun` capability advertisement and handler (`switchboard-message-system`), composite schedule delivery (`CompositeScheduledPromptRunner` in `crates/collaboration-runtime/src/scheduled_prompt_outcomes.rs`, wired by `crates/codex-router-host/src/provider_schedule_delivery.rs` and `crates/codex-router-host/src/collaboration_runtime/message_startup.rs`) chaining managed ACP (`ScheduledPromptRunner` in `crates/collaboration-runtime/src/scheduled_prompt_runner.rs`, opening unloaded sessions via `LoadPolicy::MayLoad`, keeping store-read failures and ambiguous ownership terminal) to native Codex (`NativeScheduledPromptRunner` in `crates/collaboration-runtime/src/native_scheduled_prompt_runner.rs` backed by the pure `NativeScheduleRunMachine` in `crates/provider-session-machines/src/native_scheduled_prompt.rs` and shared parser `crates/collaboration-runtime/src/native_thread_status.rs`), `ScheduleCoordinator`, `ScheduleOperations`, 9 `/mcp/coordination` MCP tools & golden success schemas (see the [endpoint schema inventories](../../../../crates/collaboration-mcp/src/mcp_server/tests/inspect_snapshot_tests.rs); zero schedule tools on `/mcp/session` or `/mcp/workspace`), `CollaborationClient`, and un-retired `agent-collaboration schedule ...` CLI.
  4. Joined end-to-end Tokio Central + real WebSocket machine link + Mac `MessageSystem` + `/mcp/coordination` (`codex-router-host::integration joined_schedule_stack`) using real `RegisterFleetSessionRpc` `(CentralSessionId, SessionSecret)` proofs.
  5. Library-level real `codex app-server` integration (not built-entry) via the permanent `#[ignore]`d test `real_codex_app_server_native_schedule_journey` (`crates/collaboration-runtime/src/native_scheduled_prompt_runner_codex_app_server_test.rs`), using installed `codex` on `PATH`, a private temporary `CODEX_HOME`, real schemas exported via `codex app-server generate-json-schema --experimental` and loaded with `NativeSchemaBundle::from_export_directory`, and a loopback mock OpenAI Responses SSE HTTP server (`requires_openai_auth = false`, zero live LLM tokens, zero touches to normal `$HOME/.codex` or `$HOME/.codex-router`).
- **Explicit unverified boundary:**
  - **Tier 4 real-entry gap:** Central `StartScheduleRun` -> built debug Router Host (`crates/codex-router-host/src/collaboration_runtime/startup_composition.rs` / `crates/codex-router-host/src/collaboration_runtime/message_startup.rs`) -> native Codex is not yet exercised end-to-end; `real_codex_app_server_native_schedule_journey` drives the library runners directly against a real `codex app-server`.
  - **Tier 5 cold-start gap:** The S4b Mac journey has not been re-run cold end-to-end for native Codex.
  - **Native Codex approval custody & `LoadedAtRead` recurrence:** Native Codex interactive Central approval custody (routing native Codex approvals through Switchboard web/TUI) is deferred to `M5c`. Until then, `RouterOpened` native scheduled turns fail closed immediately on approval callbacks, and `LoadedAtRead` turns grant a 60 s injected-clock grace window for an attached local Codex client before failing closed. Because a thread resumed by the Router remains loaded and `idle` in the shared app-server after the first run completes, subsequent recurring runs on that thread classify as `LoadedAtRead` and take the 60 s grace window before failing closed on approvals.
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

env -u CC -u CXX cargo nextest run -p codex-router-host -E 'test(/joined_schedule_stack|schedule_delivery|message_startup|codex_app_server_notice_delivery/)'
```

### 3. Library-Level Real `codex app-server` Integration (Not Built-Entry)

Run the permanent `#[ignore]`d integration test (`crates/collaboration-runtime/src/native_scheduled_prompt_runner_codex_app_server_test.rs`) driving the compiled `CompositeScheduledPromptRunner` and `NativeScheduledPromptRunner` (`crates/collaboration-runtime/src/native_scheduled_prompt_runner.rs`) directly against the installed `codex` binary resolved on `PATH` (`codex --version`):

```sh
env -u CC -u CXX cargo nextest run -p collaboration-runtime --lib --run-ignored only -- real_codex_app_server_native_schedule_journey
```

The test uses a private temporary directory (`HOME` / `CODEX_HOME` / trusted work directory / three successive Unix sockets with `CODEX_INTERNAL_APP_SERVER_REMOTE_CONTROL_DISABLED=1`), real schemas exported via `codex app-server generate-json-schema --experimental` and loaded with `NativeSchemaBundle::from_export_directory`, and a loopback mock OpenAI Responses SSE HTTP server (`127.0.0.1:0`, `requires_openai_auth = false`, zero live LLM calls, zero touches to `$HOME/.codex`, `$HOME/.codex-router`, or any running production Router). It verifies all six sub-journeys `(a)`–`(f)`:

1. **(a) Already-loaded `idle` thread + raw notification frame check:** `CompositeScheduledPromptRunner` delivers on a loaded `idle` thread (`TurnAccepted` -> `TurnFinished`) and checks that raw `turn/completed` notifications carry absent or null `"id"`.
2. **(b) `notLoaded` persisted thread resumed by Router:** Restarts a fresh `codex app-server` on the same isolated `CODEX_HOME`, confirms `notLoaded`, runs `NativeScheduledPromptRunner` (`TurnAccepted` -> `TurnFinished`), and verifies `cwd`, `model`, `approvalPolicy`, `sandbox`, and `reasoningEffort` are preserved.
3. **(c) Active turn busy refusal:** Holds an open SSE turn on a second client and asserts `StartFailed(SessionBusy)` with `submission_started == false` (`0` marks).
4. **(d) `RouterOpened` `notLoaded` approval fail-closed:** On a freshly restarted `notLoaded` thread, triggers real `item/commandExecution/requestApproval` and asserts immediate `{"decision":"cancel"}` + `turn/interrupt` with zero grace waits, `TurnFailed`, and settled `interrupted` turn status.
5. **(e) `LoadedAtRead` two-client approval (`serverRequest/resolved` vs 60 s grace expiry):**
   - **(e1) Attending client answers:** Second client answers `{"decision":"accept"}`; while completion is withheld, asserts `serverRequest/resolved` clears the 60 s `ManualClock` grace wait with zero cancel/interrupt frames, then finishes `TurnFinished`.
   - **(e2) Unanswered grace expiry:** With no other client attached on the still-loaded `idle` thread (the same `LoadedAtRead` condition hit by subsequent recurring runs after a Router-opened run), advances `ManualClock` by 59 s then 1 s (60 s total) and asserts cancel + `turn/interrupt`, `TurnFailed`, and settled `interrupted` status.
6. **(f) Held-SSE-past-disconnect persistence:** Drops the observing future after `TurnAccepted` while SSE is held, verifies `thread.status == "active"`, confirms a second runner attempt reaches `thread/read` and refuses `SessionBusy` (proving `ScheduledThreadLease` release), and confirms the original turn settles `completed` after SSE release.

Confirm zero lingering test `codex app-server` processes remain after exit; retain any captured transcript only in private run evidence outside Git.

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
- **Library-level real `codex app-server` native proof (not built-entry):** `real_codex_app_server_native_schedule_journey` (`crates/collaboration-runtime/src/native_scheduled_prompt_runner_codex_app_server_test.rs`) proves subcases `(a)`–`(f)` directly through compiled `CompositeScheduledPromptRunner` and `NativeScheduledPromptRunner` against installed `codex` on `PATH` and real exported schemas (raw notification framing, preserved resume settings, real `item/commandExecution/requestApproval` + `serverRequest/resolved` handling, and held-SSE-past-disconnect turn survival with lease release). Central `StartScheduleRun` -> built debug Router Host -> native Codex remains an explicit Tier 4 real-entry gap, and cold-start S4b Mac re-execution for native Codex remains an explicit Tier 5 gap.
- **Joined end-to-end proof:** `joined_schedule_stack::*` proves `/mcp/coordination` schedule creation -> `ownThread` exclusivity vs `existingSession` multi-schedule -> Central fire -> WebSocket `StartScheduleRun` -> Mac outcome reports -> `U16` `schedule_runs_list` / `schedule_run_show` readback with frozen instruction isolation across `schedule_update_instruction`, `Failed`/`TimedOut`/3-retry `Missed`/overlap `Missed`, disable/re-enable preserving prior runs without catching up disabled marks, and inclusive `CO3` `ends_at` finishing without late runs.
- **Surface, port isolation & schema contract:** `/mcp/coordination` serves all 9 schedule/run tools alongside wakes and messages, zero schedule tools appear on `/mcp/session` or `/mcp/workspace`, the [Coordination success-schema snapshot](../../../../crates/collaboration-mcp/src/mcp_server/snapshots/coordination_success_schemas.json) matches the registered Coordination success schemas, `workspace-architecture-check` confirms `fleet-schedules` has no direct `agent-automation` edge and zero module-cycle growth, and `agent-collaboration schedule` commands succeed over the served coordination socket.
