# Router and Central limits and timers

- **Audited Revision:** `beec085d414b98cf5d156a2556fa050b6e56962c`
- **Owner Principle (`D204`):** Zero silent limits, hidden caps, or give-up rules that quietly drop user or agent work. Bounds that exist for protocol frame safety, memory protection on already-delivered history, or explicit owner-decided retention windows must be explicit, non-silent, and documented.

---

Source locations below refer to the audited revision. Pending admission hints coalesce on overflow. The socket histories below retain recent settled calls separately from open work. The 256-entry Rex history covers completed notifications only.

## 1. Work-Losing Silent Limits — Removed / Repaired in `DEL-19`

| # | Area | Exact Anchor | Previous Limit / Rule | Failure Mode | `DEL-19` Repair |
|---|---|---|---|---|---|
| 1 | Rex fallback nudge channel & pending queues | `crates/switchboard-rex-delivery/src/worker.rs:28-29,48-56,68-74,130-132` | `mpsc::channel(256)` + `try_send`; `pending_approvals` capped at `64` (`pop_front`); `inbox` capped at `256` (`pop_front`) | Silently drops Rex hints on full channel (`"Rex hint dropped"`), silently evicts oldest pending approvals >64 and inbox IDs >256 | Unbounded `mpsc` channel (keeping `256` only as per-tick fairness drain slice); unbounded pending `pending_approvals` and `inbox` (dedup history only stays bounded) |
| 2 | Agent-output correlation ("seen at agent") | `crates/switchboard-session-command-service/src/agent_output_correlation.rs:24,26,95-97,108-111` | `MAX_AWAITED_PROMPTS = 256` (`pop_front`); `REMEMBERED_OUTPUT_TURNS = 64` (`pop_front`) | Silently evicts oldest placed prompt >256 so it is never marked seen at agent; evicts older turn outputs | Awaited prompts clear when matching agent output arrives on their turn. A turn ending without output leaves its prompt in memory until the correlation state is reset or Router restarts. Reattaching a view clears output positions only. |
| 3 | Remote prompt settlement retention | `crates/switchboard-session-registration/src/remote_prompt_state.rs:18-20,322-345` | `MAX_RETAINED_SETTLEMENTS = 256` with `.unwrap_or(0)` fallback | Silently evicts oldest **undelivered** (`fully_delivered: false`) settled remote prompt outcome when >256 results exist | Evict ONLY `fully_delivered: true` entries; retain all undelivered outcomes until delivered, then trim excess delivered entries |
| 4 | Native user receipts | `crates/collaboration-runtime/src/native_user_receipts.rs:14-56` | 128 outstanding inputs | Evicting the oldest lost its client ID before completion | D204 keeps correlations until delivery or refusal |
| 5 | Turn event observation | `crates/collaboration-runtime/src/turn_observation.rs:9,58-60` | `MAX_EPOCH_REATTACHES = 8` cumulative lifetime counter | Silently returns `None` after 8 legitimate hub epoch resets during a long turn | Allow eight reattachments without progress across resync, lag and closure. A new event sequence resets the count. |

---

## 2. Spec-Governed / Owner-Decided Limits — Kept Intact & Flagged Explicitly for Owner Visibility

These limits remain in force. The two flagged policies require owner review before their behavior changes.

| Area | Anchor | Value | Behavior | Governing Authority / Note |
|---|---|---|---|---|
| Session inventory | `agent-session-inventory/src/session_commands/native_inventory_pager.rs:138–141`, `provider_picker_inventory.rs:159–162`, `configured_inventory_loader.rs:453–455` | 4,096 rows per inventory | Row 4,097 returns a protocol error (native or provider) or InvalidInventory (configured source). The listing fails explicitly. | D204 owner visibility. Explicit work refusal. |
| Prompt output | `acp-client-runtime/src/owner_wire/owner_session_stream.rs:157–169`, `provider_text_projection.rs:47–61` | 1 MiB | The stream cuts off at a UTF-8 boundary and reports OutputOverflow. Projection rejects excess text with OutputLimit. | D204 owner visibility. The reply can be incomplete. |
| Approval custody | `crates/switchboard-approval-custody/src/approval_retry.rs:92-106`, `executor.rs:596-602` | Immediate, +5s, +30s, then `NextEvent` | Warn and keep the work in state.waits until renewal or a new connection | initiative/D203 and initiative/D205 forbid recurring calls and retain failed work |
| Busy approval notice batch | `crates/provider-session-machines/src/approval_notice_queue.rs:28,53-62` & `approval_notice_wake.rs:21` | `MAX_BUSY_NOTICES = 64`; `WAKE_EXPIRY_WINDOW = 1h` | Sets explicit `overflowed = true` directing parent to `approval_list` (Central keeps all rows durably) | Governed by `approvals/R53`; not silent |
| Central engine default retirement | `crates/central-engine-model/src/attempts.rs:11-12` & `collaboration-central-core/src/workspace_runtime/engine_dispatch.rs:102,168-195` | `RetirementThreshold::DEFAULT = After(2)` (vs `NOTICE_UNITS = 60d`) | Retires failing timed subject after 2 failures 5 min apart | Governed by `central-foundation` R4/R9. **Owner flag:** consider whether `ItemFailureClass::OtherStoreUnavailable` should retry longer than 2 attempts in a dedicated design decision |
| Remote-workspace welcome retry queue | `crates/fleet-contracts/src/mail_link.rs:63-65` & `collaboration-central-core/src/welcome_scan_policy.rs:43-50,90-141` | `MAX_REMOTE_WORKSPACE_RETRY_ITEMS = 12`, `REMOTE_WORKSPACE_RETRY_ATTEMPTS = 3` (`2s, 10s, 30s`) | Bounded to fit 2 KiB Cloudflare DO WebSocket attachment; durable mail stays in Central (7d/24h) and re-offers on reconnect | Covered by 2,000-case Hegel test (`welcome_scan_policy_test.rs`). **Owner flag:** consider slow periodic rescan on long-lived sockets if needed |
| Local outbox send window | `crates/switchboard-machine-core-store/src/outbox_deadline.rs:10` & `switchboard-message-custody/src/outbox_driver/work.rs:25` | `OUTBOX_WINDOW_MILLIS = 15 min` | Transitions unsent local outbox row to `NotSent` / `Unconfirmed` explicitly | Owner decision `record:218` (2026-11-18) |
| Direct vs system mail delivery windows | `crates/fleet-mail/src/message_deadline.rs:7,9,11,14` & `fleet-wakes/src/timing.rs:10-11` | Direct: `7 days` (`15m` still-waiting notice); System/fired wake: `24 hours` | Explicit terminal outcome recorded (`DeliveryNotConfirmed` / `Expired`) | Upgraded in `#762` (`T-0162`) |
| Session waiting prompt caps | `crates/provider-session-machines/src/session_owner/owner_reducer/input_effects.rs:18` & `switchboard-session-log/src/waiting_list.rs:15` & `switchboard-session-command-service/src/command_core.rs:58-72` | `MAX_WAITING_PROMPTS = 128`, `MAX_WAITING_ENTRIES = 32`, `max_waiting_bytes = 4 MiB / 16 MiB global`, `stage_lifetime = 10 min` | Refuses loudly (`QueueFull`) at admission; never silently drops | Governed by `A20` |
| Proxy DB write / maintenance actors | `crates/codex-router-proxy/src/db_write_actor.rs:44,410-421` & `maintenance_actor.rs:401-411` | `PROVIDER_EXHAUSTION_QUEUE_CAPACITY = 128` | Non-blocking `try_reserve` protects hot model-request path; records explicit `FullDegraded` metric/event | Intentional hot-path non-blocking bound |
| Schedule / wake retry limits & 7d horizon | `crates/fleet-schedules/src/s4b_run_model.rs:94-96`, `fleet-wakes/src/s4a_delivery_machine.rs:3-4`, `fleet-timer-policy/src/lib.rs:115` | Schedule: 1 + 3 retries (15m); Wake delivery: 1 + 1 retry (5m); Max lifetime: `7 days` | Explicit missed/retired state recorded | Adopted S4a/S4b timer design |
| Session owner local/wire store budgets | `crates/provider-session-machines/src/session_owner/owner_reducer/publication_effects.rs:13-14` | `LOCAL_BUDGET = 10s`, `WIRE_BUDGET = 30s` | Transitions to `EffectOutcome::Unknown` (fail-closed) rather than dropping | Adopted session-owner state machine |
| Side questions (`/btw`) | `crates/switchboard-harness-controller/src/external_provider_supervisor/side_questions.rs:21-23` | `SIDE_QUESTION_TIMEOUT = 60s`, `MAX_CONCURRENT_SIDE_QUESTIONS_PER_CHAT = 2`, `RETAINED = 256` | Refuses loudly past 2 concurrent; times out loudly at 60s | Adopted `/btw` spec (`#770`) |
| Session log recent query & attachments | `crates/switchboard-session-log/src/session_log_reader.rs:29` & `session_attachments.rs:14-20` | `RECENT_SESSIONS LIMIT 200`; attachments `128 MiB`, `256/session`, `10 min` unclaimed TTL | Bounded workspace index read & attachment budget | Documented read/storage bound |
| Router broker binding feed cap | `crates/switchboard-router-broker/src/session_binding.rs:21-22,102-104` & `authority_projection.rs:21` | `MAX_ROWS = 16_384`, `QUEUE = 256` | Fences / resyncs subscriber on overflow (never silently skips updates) | Intentional memory/backpressure fence |
| Session log writer busy backoff | `crates/switchboard-session-events/src/{session_log_writer.rs:34,37, recording_health.rs:14-31}` | `BUSY_ATTEMPTS = 5` (`250ms`), `FORCE_STALL_ALLOWANCE = 3s`, `BUSY_RECOVERY_PROBE_INTERVAL = 50ms` | Never drops writes; enters `RecordingHealth::Behind` and retries until recovered | Intentional R48/V25 backpressure |
| Wake handover shutdown retries | `crates/switchboard-message-custody/src/wake_handover_line.rs:25-26` | `REOPEN_RETRY_LIMIT = 5`, `50ms` backoff | Bounded by process shutdown budget; startup recovery reconciles `Writing` rows | Intentional shutdown bound |
| Central link owed work | `crates/switchboard-central-link/src/owed_work/mod.rs` | Per item, +5s → +30s → +60s → +120s → +300s, capped at 5 minutes | After two fast retries, admission, registration recovery, schedule reports, titles and keep-warm wait for a Pong or answer at or after the next distance. Reconnect wakes outstanding work immediately. Settlement, expiry or permanent refusal clears it. Nothing owed means zero extra calls. | initiative/D203 and initiative/D204 |
| Pending admission push hint queue | `crates/switchboard-session-registration/src/pending_admission_claimer.rs` | `MAX_PUSHED_APPROVALS = 256` | A push checks the named IDs. Overflow requests one full walk of the durable SQLite queue. Transient failures retry on the same budget as the claimer (immediate, +5s, +30s, then link health). | initiative/D203, initiative/D204 and initiative/D205 |
| Terminal and managed keep-warm lookup | `collaboration-runtime/src/provider_cache_warm/{terminal_claude_warm,warm_tasks}.rs` | Immediate, +5s, +30s, then link health | An unavailable lookup stays uncached. A turn end, policy change or reconnect renews it. Approval changes also wake terminal sessions. | initiative/D203 and initiative/D205 |
| Pending admission claimer | `switchboard-session-registration/src/pending_admission_claimer.rs` | Immediate, +5s, +30s, then link health | Only transient failures retry. Pending approvals wait for a push or reconnect. Expiry is local. | initiative/D203 and initiative/D205 |
| Session control and startup recovery | `switchboard-session-registration/src/provider_registration_recovery.rs` | Immediate, +5s, +30s, then link health | A failed walk or waiting startup row retries on the same registered link. A new push or reconnect starts a fresh budget. | initiative/D203 and initiative/D205 |
| Session title producer | `switchboard-session-registration/src/session_title_producer.rs` | Immediate, +5s, +30s, then link health | Keep retrying the newest unanswered update while its session remains registered. | initiative/D203 and initiative/D205 |
| Settled correlation history | `switchboard-central-link/src/{mac_call_policy,admitted_lane_socket}.rs` | 4,096 entries per rolling history | `MacCallTable` and `AdmittedSocketLane` evict the oldest settled correlation. Open calls stay tracked. | initiative/D204 |
| Unanswered-ask correction notes | `crates/provider-session-machines/src/unanswered_ask_queue.rs:29,34` | `MAX_LISTED_NOTES = 8`, `256 KiB` | Answer-carrying notes are never collapsed; ordinary notes summarize count | Non-losing UX batching |

---

## 3. Intentional Protocol, Storage, Retention & Backpressure Bounds — Documented

- **Durable Retention Windows:**
  - `60 days`: `CENTRAL_RECORD_RETENTION_MILLIS` (`central-engine-model/src/retention_policy.rs:4`), `INBOX_RETENTION_MILLIS` (`switchboard-machine-core-store/src/inbox_row_scan.rs:17`), `ANSWERED_RETENTION_MILLIS` (`outbox_store.rs:112`), `SCHEDULE_ATTEMPT_RETENTION` (`schedule_attempt_store.rs:15`), `IDLE_EXPIRY_SECONDS` (`fleet-machine-login/src/policy/decision_support.rs:12`).
  - `2 months`: `PROVIDER_OPERATION_RETENTION_MONTHS` (`switchboard-session-store/src/provider_retention_cutoff.rs:4`), batch `1_000`.
  - `30 days`: schema bundle & scratch sweep (`codex-router-host/src/collaboration_runtime/{schema_bundle_retention.rs:7, scratch_sweep.rs:38}`).
  - `7 days`: active session events & quota history (`codex-router-state/src/sqlite.rs:115-124`, batch `500`), thread subscription lifetime (`message-board/src/thread_subscriptions.rs:18-32`).
  - `24 hours`: Central `runtime_request_log` idempotency (`collaboration-central-core/src/workspace_request_gate.rs:144`), `MCP_OPERATION_RETENTION_MS`, `SESSION_APPROVAL_LIFETIME_SECONDS`.
  - `1 hour` / `65 min`: `MCP_APPROVAL_PENDING_TTL_MS = 1h`, `approval_notice_history::RETENTION = 65m`.
- **Wire / Payload / Read / Pagination Bounds:**
  - `D204` approval byte limits (`approval-request-protocol/src/approval_values.rs:23-43`): `APPROVAL_OFFER_MAX_BYTES = 1 MiB - 8 KiB`, `QUESTION_ANSWER_MAX_BYTES = 128 KiB`.
  - Link text frames: `LINK_MAX_TEXT_BYTES = 1 MiB`, `REMOTE_PROMPT_PART_MAX_BYTES = 128 KiB`, `MAX_ACP_FRAME_BYTES = 64 MiB`, `ITEM_LIMIT_BYTES = 384 KiB`, `MAX_ATTACHMENT_BYTES = 10 MiB`.
  - Read limits (`switchboard-session-read-service/src/read_limits.rs:41-57`): `page_item_cap = 64`, `page_byte_cap = 512 KiB`, `pins_per_connection = 8`, `pins_total = 64`, `pin_lifetime = 300s`, `call_deadline = 10s`.
  - Observation & wake paging: `MAX_EVENTS = 4096`, `MAX_BYTES = 1 MiB`, `MAX_WAKE_PAGE_LIMIT = 100`, `MAX_FIRST_FIRE_WAIT_SECONDS = 1500`.
- **Link Concurrency, Backoff & Shutdown Budgets (rejection, reconnect, or wait):**
  - `central-link-client`: `MAX_PENDING_LINK_REQUESTS = 64`, `PING_INTERVAL = 20s`, `CALL_DEADLINE = 30s`, `WELCOME_DEADLINE = 10s`, reconnect backoff `1s..30s` (indefinite retry).
  - `switchboard-central-link`: `CALL_CAPACITY = 8` (FIFO wait), `OPERATION_CAPACITY = 16` (`WriterBusy`), `CONNECTION_CORRELATION_LIMIT = 4096` (clean reconnect), `MAX_OPEN_MAC_CALLS = 64`, `MAX_OPEN_APPROVAL_NOTICES = 8` (matched by Central `NOTICE_LIMIT = 8`), `SOCKET_DIRECT_MAIL_LIMIT = 64` (backpressure).
  - `collaboration-central-tokio`: `MAX_DEFERRED_FRAMES = 16` (backpressure), backed-up push socket closes to trigger durable reconnect.
  - `codex-acp-adapter`: `queued_frame_budget` `64 MiB` / `1024` frames (cancels connection loudly on overflow).
  - `collaboration-runtime`: `turn_sender = 64` (JSON-RPC error `-32000`, loud refusal); `MAX_TRACKED_INVALIDATED_SCOPES = 256` (widens safely to `all = true`).
  - Auth/ticket/lease TTLs: `MAX_TICKET_TTL_MS = 300s`, `LEASE_TTL_MS = 300s` (`RENEW_AFTER = 150s`), `MAX_DELEGATE_DEPTH = 2`, `DEFAULT_REMOTE_CREATE_GRANT_TTL_MS = 60s`.
  - Shutdown budgets: `ROUTER_SHUTDOWN_TIMEOUT = 10s`, `OPERATION_DRAIN_BUDGET = 10s`, `ENDPOINT_SHUTDOWN_BUDGET = 15s`, `app_server_shutdown = 5s`, `STOP_BUDGETS = 2s..5s`.
  - Engine/vacuum batch chunking (non-losing): `due_batch_policy` (`4` batches, `250/kind`, `50s` look-ahead), `DRAIN_PAGE_LIMIT = 250`, `WELCOME_PAGE_SIZE = 250`, `INCREMENTAL_VACUUM_PAGE_LIMIT = 64`.

## Declaration locations at the audited revision

- `MAX_INVENTORY_ROWS` in `crates/agent-session-inventory/src/session_commands/native_inventory_pager.rs:9`
- `MAX_RUNTIME_ROWS` in `crates/agent-session-inventory/src/session_commands/picker_runtime_inventory.rs:17`
- `MAX_SOURCE_ROWS` in `crates/agent-session-inventory/src/session_commands/configured_inventory_loader.rs:31`
- `MAX_PROMPT_OUTPUT_BYTES` in `crates/acp-client-runtime/src/provider_client_contract.rs:14`

- `ANSWERED_RETENTION_MILLIS` in `crates/switchboard-machine-core-store/src/outbox_store.rs:112`
- `APPROVAL_OFFER_MAX_BYTES` in `crates/approval-request-protocol/src/approval_values.rs:30`
- `CALL_CAPACITY` in `crates/switchboard-central-link/src/central_call_lane.rs:35`
- `CALL_DEADLINE` in `crates/central-link-client/src/link_state.rs:17`
- `CENTRAL_RECORD_RETENTION_MILLIS` in `crates/central-engine-model/src/retention_policy.rs:4`
- `CONNECTION_CORRELATION_LIMIT` in `crates/switchboard-central-link/src/admitted_lane_socket.rs:32`
- `DEFAULT_REMOTE_CREATE_GRANT_TTL_MS` in `crates/fleet-actor-identity/src/pending_create_grants.rs:81`
- `DRAIN_PAGE_LIMIT` in `crates/collaboration-central-core/src/workspace_drain.rs:20`
- `ENDPOINT_SHUTDOWN_BUDGET` in `crates/switchboard-harness-controller/src/external_provider_supervisor.rs:137`
- `IDLE_EXPIRY_SECONDS` in `crates/fleet-machine-login/src/policy/decision_support.rs:12`
- `INBOX_RETENTION_MILLIS` in `crates/switchboard-machine-core-store/src/inbox_row_scan.rs:17`
- `INCREMENTAL_VACUUM_PAGE_LIMIT` in `crates/sqlite-storage-maintenance/src/lib.rs:26`
- `ITEM_LIMIT_BYTES` in `crates/switchboard-session-events/src/provider_session_item_guard.rs:12`
- `LEASE_TTL_MS` in `crates/switchboard-router-broker/src/daemon_peer_registry.rs:25`
- `LINK_MAX_TEXT_BYTES` in `crates/central-link-protocol/src/link_size.rs:3`
- `MAX_ACP_FRAME_BYTES` in `crates/acp-client-runtime/src/lib.rs:152`, `crates/switchboard-session-payloads/src/session_client.rs:114`
- `MAX_ATTACHMENT_BYTES` in `crates/switchboard-session-payloads/src/session_client.rs:116`
- `MAX_BYTES` for provider observations in `crates/collaboration-service/src/collaboration_application/provider_observation_operations.rs:66`
- `MAX_DEFERRED_FRAMES` in `crates/collaboration-central-tokio/src/workspace_link_reader.rs:11`
- `MAX_DELEGATE_DEPTH` in `crates/fleet-actor-identity/src/session_register_service.rs:123`
- `MAX_EVENTS` in `crates/collaboration-service/src/collaboration_application/provider_observation_operations.rs:65`
- `MAX_FIRST_FIRE_WAIT_SECONDS` in `crates/workspace-model/src/s4a_wake_wire/wake_wire_values.rs:16`
- `MAX_OPEN_APPROVAL_NOTICES` in `crates/switchboard-central-link/src/mac_call_policy.rs:17`
- `MAX_OPEN_MAC_CALLS` in `crates/switchboard-central-link/src/mac_call_policy.rs:9`
- `MAX_PENDING_LINK_REQUESTS` in `crates/central-link-client/src/pending_calls.rs:6`
- `MAX_TICKET_TTL_MS` in `crates/workspace-capability-ticket/src/ticket.rs:28`
- `MAX_TRACKED_INVALIDATED_SCOPES` in `crates/collaboration-runtime/src/provider_cache_warm/invalidated_scopes.rs:10`
- `MAX_WAKE_PAGE_LIMIT` in `crates/workspace-model/src/s4a_wake_wire/wake_wire_values.rs:9`
- `MCP_APPROVAL_PENDING_TTL_MS` in `crates/collaboration-central-core/src/mcp_control_plane/tool_calls.rs:50`
- `MCP_OPERATION_RETENTION_MS` in `crates/collaboration-central-core/src/mcp_control_plane/tool_calls.rs:52`
- `NOTICE_LIMIT` in `crates/central-link-call-composition/src/approval_notice_slots.rs:9`
- `OPERATION_CAPACITY` in `crates/switchboard-central-link/src/link_lane.rs:35`
- `OPERATION_DRAIN_BUDGET` in `crates/switchboard-harness-controller/src/external_provider_supervisor.rs:134`
- `PING_INTERVAL` in `crates/central-link-client/src/link_state.rs:16`
- `PROVIDER_OPERATION_RETENTION_MONTHS` in `crates/switchboard-session-store/src/provider_retention_cutoff.rs:4`
- `QUESTION_ANSWER_MAX_BYTES` in `crates/approval-request-protocol/src/approval_values.rs:38`
- `REMOTE_PROMPT_PART_MAX_BYTES` in `crates/central-link-protocol/src/session_remote_ops_rpc.rs:14`
- `RENEW_AFTER` in `crates/switchboard-router-broker/src/daemon_peer_registry.rs:26`
- `RETENTION` in `crates/provider-session-machines/src/approval_notice_history.rs:51`
- `ROUTER_SHUTDOWN_TIMEOUT` in `crates/codex-router-host/src/owned_router.rs:11`
- `SCHEDULE_ATTEMPT_RETENTION` in `crates/switchboard-machine-core-store/src/schedule_attempt_store.rs:15`
- `SESSION_APPROVAL_LIFETIME_SECONDS` in `crates/central-link-protocol/src/session_action_approval_rpc.rs:19`
- `SOCKET_DIRECT_MAIL_LIMIT` in `crates/central-link-protocol/src/socket_direct_mail.rs:10`
- `STOP_BUDGETS` in `crates/switchboard-message-system/src/interpreter.rs:69`
- `WELCOME_DEADLINE` in `crates/central-link-client/src/link_state.rs:18`
- `WELCOME_PAGE_SIZE` in `crates/fleet-contracts/src/mail_link.rs:16`
