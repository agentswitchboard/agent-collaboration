# Router surface on main (origin/main 7259892a949fa9dfcb4f05b707329d4b48d44424)

- Source: read-only export at `scratchpad/router-main` (not a git checkout). All paths below are relative to that folder.
- Read-only. Every row has a `path:line` that was opened. "(inferred)" marks a claim not read directly.
- ACP pins: `agent-client-protocol = "=2.2.0"`, `agent-client-protocol-schema = "=1.9.1"` (`Cargo.toml:174-175`). No ACP `unstable_*` feature is enabled in the workspace (`grep unstable` in `Cargo.toml` and `crates/acp-client-runtime/Cargo.toml` found only turmoil's `unstable-barriers`).

## Headline facts (main)

1. **The new typed item (`switchboard-session-payloads::Item`) and the new watch-position types (`switchboard-session-calls`) are not used by any production crate.** Outside their own crates, they appear only in `crates/workspace-architecture-check/tests/integration/{workspace_boundaries.rs:183-184, session_read_dependency_test.rs}` (grep for `switchboard_session_payloads|switchboard-session-payloads` and the `-calls` crate). Events still carry the old `SessionItem` (`crates/session-event-model/src/session_event.rs:172-178`, `:201-206`).
2. **Managed approvals and questions are refused on this build.** The Host's `RequestPolicy` answers every approval `ApprovalPortOutcome::Unavailable` and every question `QuestionResponse::Cancelled` (`crates/codex-router-host/src/host_request_policy.rs:48-65`), and `managed_refusal()` returns `ApprovalsUnavailableOnBuild` (`:85-87`; reason text "approvals are not available on this build" at `crates/session-event-model/src/managed_interaction_refusal.rs:5-23`). No production code builds a `SessionEvent::InteractionRequested` (grep found only match arms in `provider-session-machines/.../publication_projection.rs:179` and the hub `switchboard-session-events/src/provider_session_event_hub.rs:128`). The MCP tools `approval_list`, `approval_decide`, `question_list` and `question_answer` are retired (`crates/collaboration-mcp/src/mcp_server/tests/catalog_tests.rs:182-190`). Approvals now live in Central's protocol (`crates/approval-request-protocol`, RPCs in `crates/central-link-protocol/src/approval_rpc.rs:150-197`).
3. **Antigravity is a third built-in ACP provider:** `ProviderKind::Antigravity`, endpoint `antigravity-local` (`crates/collaboration-protocol/src/provider_conversation_contract.rs:12-41`), with behavior in `crates/acp-provider-adapters/src/antigravity_behavior.rs:1-118`.
4. **Specta is on main, behind a `wire-export` feature, in 11 crates.** None of the session crates have it: `switchboard-session-payloads`, `switchboard-session-calls`, `switchboard-session-events`, `session-event-model`, `switchboard-harness-contracts`, `provider-session-machines` and `collaboration-contracts`.
5. A prompt's `InputId` can be caller-made only on internal paths. The MCP prompt input has no such field, and every external front door mints it (B.3).

---

## 1. Session operations and their Rust types

### 1.0 Front doors

| Front door | Anchor | What it serves |
|---|---|---|
| MCP `/mcp/session` | `crates/collaboration-mcp/src/collaboration_api_router.rs:1-5`; group `crates/collaboration-mcp/src/mcp_server.rs:117-125`; enum `crates/collaboration-protocol/src/mcp_endpoint.rs:15-22` | Session tools, provider-control tools, carrier tools, and the three conversation-operation tools (21 tools) |
| MCP `/mcp/coordination` | `mcp_server.rs:126-129` | `message_inbox`, `message_send`, `message_status` (`mcp_server/message_tools.rs`), `notice_cadence_set` (`mcp_server/notice_tools.rs`) |
| MCP `/mcp/workspace` | `mcp_server.rs:130` | 42 board/link tools (`mcp_server/link_tools.rs`); not session tools |
| Codex app-server protocol face for provider sessions | `crates/collaboration-runtime/src/router_session_app_server_methods.rs:24-555`; `skills/list` at `router_session_app_server.rs:435` | `account/read`, `model/list`, `config/write`, `config/batchWrite`, `hooks/list`, `thread/start`, `thread/list`, `thread/resume`, `thread/settings/update`, `thread/compact/start`, `turn/start`, `turn/steer`, `turn/interrupt`, `skills/list` |
| ACP agent face for provider sessions | `crates/collaboration-runtime/src/provider_acp_session_route.rs:235-246`, `:472`, `:496` | `session/new`, `session/list`, `session/load`, `session/resume`, `session/prompt` (busy → steer or queue: `provider_acp_busy_prompt.rs:1-60`), `session/cancel`, `_session/steering`, `_session/queue/add`, `_session/queue/list`, `_session/queue/cancel` |
| Rust port `SessionCommandPort` (used by both faces) | `crates/collaboration-contracts/src/session_command_port.rs:205-238` | create, load_session, resume_session, prompt, compact, steer, queue_add, queue_outcome, queue_list, queue_cancel, cancel, close, set_setting |
| Session owner (pure machine) | `crates/provider-session-machines/src/session_owner.rs:71-150` | `SessionOwnerCommand`, 19 variants (internal; front doors reach it through the Host) |
| Harness boundary (controller ↔ harness) | `crates/switchboard-harness-contracts/src/harness_binding.rs:147-197`, `harness_lifecycle.rs:99-210` | Internal: offer_prompt, offer_steer, offer_setting, hand_over, take_back, begin_cancel, send_cancel; open, configure_created, put_setting_back, close, activate, use_settings, retire, set_scope; `model_catalogue` |
| Central approval RPCs | `crates/central-link-protocol/src/approval_rpc.rs:150-197` | Decide, PassOn, ListApprovalsForSession, ReadApprovalForSession, DecideApprovalAsSession, PassOnApprovalForSession, ApprovalNotice |

### 1.1 Create / load / resume / close / list / inspect

| Operation | Input (fields) | Result / outcome (variants) | Anchor | Front door |
|---|---|---|---|---|
| `conversation_create` | `ConversationCreateInput{operation_id:OperationId, endpoint:EndpointRef, working_directory:PathBuf, access:RouterAccess, created_by:ConversationActor, approver?:ConversationActor, generation?:CodexGeneration, model?, mode?, effort?:String, fast?:FastSetting, fork?:SessionId, root_message_id?:UuidIdentity, work_roots:Vec<PathBuf>}` | `ConversationCreateOutcome{Created{operation_id, target, effective_settings?, permission_differences} \| CreatedWithoutSettings{operation_id, target, applied, failed, not_applied} \| Pending{operation_id}}` | tool `crates/collaboration-mcp/src/mcp_server/carrier_tools.rs:21`; input `crates/collaboration-client/src/conversation_client.rs:26-56`; outcome `crates/collaboration-protocol/src/conversation_create_outcome.rs:16-36` | MCP |
| `conversation_load` | `ConversationLoadInput{operation_id?, target:SessionRef, working_directory, requested_by:ProviderIdentity, approver?, access, generation?}` | `ConversationOperationResult{Completed{target, operation_id?, settlement:ConversationSettlement} \| Pending{operation_id, target} \| Queued{operation_id, target, follow_up:String} \| Running{target, turn_id?, follow_up}}` | `carrier_tools.rs:65`; `conversation_client.rs:67-78`; `crates/collaboration-client/src/conversation_operation_result.rs:19-45` | MCP |
| `conversation_resume` | `ConversationResumeRequest` | `ConversationOperationSubmission{admission:ConversationAdmissionState{Admitted\|Existing}, operation:ConversationOperationSnapshot}` | `mcp_server/interaction_tools.rs:36`; `provider_conversation_contract.rs:636`, `:590-600` | MCP |
| `conversation_close` | `ConversationCloseRequest` | `ConversationOperationSubmission` | `interaction_tools.rs:50`; `provider_conversation_contract.rs:649` | MCP |
| `sessions_list` (Codex) | `NativeSessionListParams` | `NativeSessionListResult` | `mcp_server/session_tools.rs:36`; `native_session_catalog.rs:60` | MCP |
| `provider_sessions_list` | `ProviderSessionListParams` | `ProviderSessionListResult` | `session_tools.rs:63`; `provider_session_list.rs:16` | MCP |
| `provider_session_inspect` | `ProviderSessionInspectRequest{target}` | `ProviderSessionInspectResult{target, state, capabilities, history, settings_catalog?, requested_mode?, mode_reason?}` | `session_tools.rs:77`; `provider_session_inspect.rs:23` | MCP |
| `session_inspect` / `session_rename` (Codex) | `NativeInspectParams` / `NativeRenameParams` | `NativeInspectResult` / `NativeRenameResult` | `session_tools.rs:91`, `:105` | MCP |
| `endpoints_list`, `installation_show` | `EmptyToolInput` | `EndpointInventory`, `InstallationIdentity` | `session_tools.rs:14`, `:25` | MCP |
| Port `create` / `load_session` / `resume_session` / `close` | `CreateSessionCommand{endpoint, working_directory, settings:SessionSettingsCommand{model, mode, effort}, actor:Identity}`; `SessionTargetCommand{target, actor}` | `SessionRef` / `()`; errors `CommandFailure` (18 variants incl. `SteerTurnMismatch`, `RestoreFailed`, `ProviderOperation`, `ProviderSteerOperation`) | `session_command_port.rs:15-28`, `:91-95`, `:107-153`, `:208-212`, `:236` | app-server `thread/start`/`thread/resume`; ACP `session/new`/`session/load`/`session/resume` |
| Owner `Create`, `Restore{attempt, via}`, `Close{generation, attempt}`, `CloseWithCapability(CloseRequest{run, provider_supports_close})`, `DependOnRestore` | — | `SessionOwnerReply::RestoreFinished(RestoreResult{attempt, phase, disposition, observed, replay})`, `CloseFinished{run, outcome:CloseOutcome{Confirmed, RouterOnly, DrainExpired, NotEnqueued, RefusedLive, RefusedLoading, OutcomeUnknown}}` | `session_owner.rs:72-88`, `:397-448`, `:459-464`; `session_owner/owner_ports.rs:393-400`, `:824-827` | internal |
| Settlement variants (for wait/show) | — | `ConversationOperationSettlement{Created, CreatedWithoutSettings, Loaded, Resumed{history}, Closed{router_closed}, PromptCompleted{stop_reason, response?}, CancelRequested{target_operation_id}, Steered{turn_approver?}}` | `provider_conversation_contract.rs:726-774` | MCP `conversation_operation_wait` |

### 1.2 Prompt

| Operation | Input | Result | Anchor | Front door |
|---|---|---|---|---|
| `conversation_prompt` | `ConversationPromptInput{operation_id?, target, working_directory?, requested_by, approver?, message:PublicPromptContent{Agent{sender,text} \| HumanUser{text}}, effort?, generation?, delivery:MessageDelivery{Auto(default)\|Queue\|Steer}}`. **No `input_id` field.** | `ConversationOperationResult` (Completed / Pending / **Queued** / Running) | `carrier_tools.rs:106`; `conversation_client.rs:80-101`; `crates/collaboration-client/src/conversation_contract.rs:80`; `crates/collaboration-protocol/src/message_content.rs:75-80` | MCP |
| `conversation_create_and_prompt` | `ConversationCreatePromptInput{create, prompt_operation_id?, message, prompt_effort?}` | `ConversationCreatePromptOutcome{CreatePending \| CreatedWithoutSettings \| Prompt{create_operation_id, prompt}}` | `carrier_tools.rs:186`; `conversation_client.rs:118-125`; `conversation_operation_result.rs:84-100` | MCP |
| Service contract `ConversationPromptRequest` | `{operation_id, input_id?:InputId, target, generation?, requested_by, approver, prompt:MessageContent, delivery}` | — | `crates/collaboration-protocol/src/provider_conversation_contract.rs:660-675` | internal (client sets `input_id: None`: `crates/collaboration-client/src/conversation_session_operations.rs:280`) |
| Port `prompt` | `PromptSessionCommand{target, input_id:InputId, submission:ProviderSubmission, actor}` | `SessionTurnHandle{turn_id:String}` | `session_command_port.rs:30-36`, `:78-81`, `:213` | app-server `turn/start`; ACP `session/prompt` |
| Owner `Prompt{input, admission:PromptAdmission}`, `PromptWithSkills{…, selected}`, `WarmPrompt(OwnerInput)`, `PlaceDelivery{input, delivery:DeliveryInput}`, `QueueColdDelivery{…}` | `OwnerInput{generation, operation:Uuid, input:InputId, turn:TurnId}`; `PromptAdmission{Direct, DirectWhenIdle, Queue, Auto{steering_supported}, DeliveryAuto{steering_supported}}` | replies `InputFinished{input, remote:RemoteEffect}`, `PromptCompleted{input, completion:PromptCompletion}`, `PromptFailed{input, remote, failure:ProviderWireFailure}`, `PromptCancelUnconfirmed{input}`, `InputUnsent{input, reason:RevokeReason}` | `session_owner.rs:33-69`, `:89-118`, `:459-508` | internal |
| Harness `offer_prompt` | `DispatchAuthorization{incarnation, run, input_id, authorization_seq:u64, target}`, `TurnId`, `HarnessContent{Input \| Compaction}` | `DispatchResult` (16 variants, below) | `switchboard-harness-contracts/src/harness_binding.rs:10-15`, `:148-154`; `harness_dispatch.rs:12-19` | internal |

**Caller-made ids.** `InputId` is a validated string (1 to 4096 bytes, no NUL); `InputId::generate()` returns a UUIDv7 (`crates/switchboard-harness-contracts/src/input_identity.rs:5-29`; re-exported by `session-event-model/src/input_identity.rs:1`). The service request carries an optional `input_id`, and the Host falls back to `InputId::generate` when it is absent (`crates/codex-router-host/src/external_provider_supervisor/provider_prompt_contents.rs:80-82`). On the MCP path, the client crate sends `None`. The ACP face and app-server face always mint one (`provider_acp_session_route.rs:630`, `:707`; `router_session_app_server.rs:460`; `native_request_dispatch.rs:14`). Message delivery uses the push correlation id as the `InputId` (`crates/codex-router-host/src/provider_acp_delivery_route/provider_delivery_request.rs:51-56`), and notices use the notice attempt id (`external_provider_supervisor/provider_notice_delivery.rs:140`).

**Where the id is echoed:**
- `SessionEvent::TurnStarted{turn_id, input_id}` and `InputAccepted{input_id, turn_id}` (`session-event-model/src/session_event.rs:189-196`), produced from the owner publication (`crates/codex-router-host/src/session_owner_publication.rs:145-150`).
- `ConversationOperationSnapshot.input_id` (`provider_conversation_contract.rs:581-582`).
- The ACP queue replies `{"inputId","position"}` (`provider_acp_session_route.rs:772`, `:791`).

**Turn id:** `TurnId(pub Uuid)`, "a UUIDv7 minted at the handover" (`switchboard-harness-contracts/src/harness_identity.rs:30-34`). It is minted at `codex-router-host/src/external_provider_supervisor/provider_owner_prompt.rs:273`, `provider_owner_delivery.rs:355` and `acp-client-runtime/src/owner_wire/owner_output.rs:387`, `:420`.

### 1.3 Steer

| Operation | Input | Result | Anchor | Front door |
|---|---|---|---|---|
| Port `steer` | `SteerSessionCommand{target, input_id, expected_turn_id:String, intent:SessionSteerIntent{Named\|Auto}, submission, actor}` | `SessionSteerOutcome{Injected{turn_id} \| StartedNewTurn{turn_id} \| PromptRequired \| Failed{reason}}`; mismatch → `CommandFailure::SteerTurnMismatch{expected, actual}` | `session_command_port.rs:38-53`, `:83-89`, `:133-134`, `:215` | app-server `turn/steer` (needs `expectedTurnId`, `router_session_app_server_methods.rs:513-540`); ACP `_session/steering`; ACP busy `session/prompt` |
| Owner `Steer{input, supported, origin:SteerOrigin{Named,Auto,Notice}}`, `SteerExisting{…}` | — | `SteerStarted{input, turn}`, `SteerInvalidReply{input}`; refusals `CannotSteer`, `NoActiveTurn`, `NamedSteerTurnChanged{actual}` | `session_owner.rs:52-57`, `:99-108`, `:481-486`, `:550-564`; steer reducer `session_owner/owner_reducer/steer_effects.rs:1-30` | internal |
| Harness `offer_steer(authorization, content, idle:SteerIdlePolicy{AllowOwnerPrompt\|Refuse})` | — | `DispatchResult::{SteerFinished{outcome:WireOutcome<()>}, SteerInvalidReply, SteerNeedsPrompt, SteerStartedNewTurn{turn}}` | `harness_binding.rs:26-30`, `:156-162`; `harness_dispatch.rs:147-156` | internal |
| Wire choice per agent | `SteerWire{RouterExtension (_session/steering, only if `_meta.steering.supported`) \| ConcurrentPrompt (second session/prompt)}` | — | `crates/acp-client-runtime/src/provider_behavior.rs:84`, `:121-130`; `owner_wire/concurrent_prompt_turns.rs:1-18` | internal |

**Steer vs queue:**
- A steer targets the running turn, names it (`expected_turn_id`), and is injected into it. Its settlement is `Steered` and carries no reply of its own (`provider_conversation_contract.rs:765-773`).
- A queue entry waits in the session's line until the running turn ends, then starts its own turn (`queued_entry_machine.rs:1-8`). `queue_outcome` gives `Started{turn_id}` only from the real `TurnStarted` carrying that input id (`session_command_port.rs:217-225`).
- The turn machine refuses `TurnRunning` with the hint "steer, queue, or cancel it", and also `NoTurnToSteer` and `CannotSteer` (`provider-session-machines/src/session_turn_machine.rs:41-52`).
- MCP `delivery`: `auto` steers if the agent can and otherwise refuses `CannotSteer`; `queue` waits in the line; `steer` steers or is refused (`provider_conversation_contract.rs:670-674`).

### 1.4 Queue (add, list, outcome, cancel; no edit)

| Operation | Input | Result | Anchor | Front door |
|---|---|---|---|---|
| Port `queue_add` | `QueueInputCommand{target, submission, actor}` (no caller id) | `QueuedSessionInput{input_id:String, position:u64, preview:String}` | `session_command_port.rs:55-60`, `:71-76`, `:216` | ACP `_session/queue/add`; ACP busy prompt (`provider_acp_busy_prompt.rs:140-180`) |
| Port `queue_outcome(target, input_id)` | — | `QueuedInputOutcome{Started{turn_id} \| NotSent{reason:String}}`; default impl `Unsupported` | `session_command_port.rs:62-69`, `:217-225` | ACP busy prompt only |
| Port `queue_list` / `queue_cancel(input_id)` | `SessionTargetCommand` (+ `String`) | `Vec<QueuedSessionInput>` / `()` | `session_command_port.rs:226-234` | ACP `_session/queue/list`, `_session/queue/cancel` (`provider_acp_session_route.rs:782`, `:804`) |
| Owner `CancelQueued{generation, input}` | — | refusal `QueueFull`; unsent reasons `RevokeReason::{QueueCancelled, QueueClosed, QueueConnectionLost, …}` (21 variants) | `session_owner.rs:123-126`, `:559`; `session_owner/owner_ports.rs:99-121` | internal |
| Queued entry machine | states `Waiting, Held, Committed, Marking, Withdrawing(NotSentReason), Sent, Done(EntryEnding)`; `EntryEnding{Sent(SentOutcome{Applied, Refused, Unknown}) \| NotSent(NotSentReason{SessionClosed, CancelledFromQueue, RouterShuttingDown, ProviderConnectionClosed, DispatchNotRecorded, DispatchRecordUncertain, AgentStopped, LoadFailed})}`; refusal `AlreadySent` ("already sent; cancel the turn instead"), `Settled` | — | `provider-session-machines/src/queued_entry_machine.rs:14-121` | internal |
| Queue line machine | `QueueLine{Open{epoch:SessionGeneration, next_sequence:u64} \| Ended{epoch, reason, next_sequence}}`; refusal `Ended(NotSentReason)` → "load or resume the session and send again" | — | `queue_line_machine.rs:13-60` | internal |
| MCP | `delivery: queue` on `conversation_prompt`; result `Queued{operation_id, target, follow_up}`; snapshot `queue_state:ConversationOperationQueueState{RouterQueued \| NotSubmitted{reason}}` | — | `conversation_operation_result.rs:30-37`; `provider_conversation_contract.rs:559-564` | MCP |

No operation edits or reorders a queued provider entry. The grep found only add, list, outcome and cancel.

### 1.5 Interrupt / cancel (and what identifies the turn)

| Operation | Identifies by | Result | Anchor | Front door |
|---|---|---|---|---|
| `conversation_cancel` | the **operation** (`target_operation_id`) + `target` + new `operation_id` | `ConversationOperationSubmission`; settlement `CancelRequested{target_operation_id}` | `carrier_tools.rs:154`; `conversation_client.rs:103-114`; `provider_conversation_contract.rs:761-764` | MCP |
| `turn_interrupt` (Codex) | `NativeInterruptParams{target, generation:CodexGeneration, turn_id:NonEmptyText}` | `NativeInterruptResult{…, kind:InterruptCompleted}` | `session_tools.rs:119`; `native_control_contract.rs:43` | MCP |
| Port `cancel` | **session only** (`SessionTargetCommand`) | `()` | `session_command_port.rs:235` | app-server `turn/interrupt` (requires a `turnId` param but does not pass it on: `router_session_app_server_methods.rs:541-552`); ACP `session/cancel` |
| Owner `CancelTurn{generation, turn:TurnId}`, `CancelOperation{target:Uuid}`, `CancelSetting{input, setting}` | generation + turn / operation / setting | `PromptCancelUnconfirmed{input}`; refusal `CancelTargetInactive`; turn refusals `NoTurnToCancel`, `CancelInProgress` | `session_owner.rs:119-133`, `:478-480`; `session_turn_machine.rs:46-51`; cancel confirmation `owner_reducer/cancel_confirmation.rs:9-20` (`Waiting \| Unconfirmed \| Reconciling(PromptCompletion)`) | internal |
| Harness `begin_cancel` / `send_cancel` | `DispatchAuthorization` | `CancelDrainStart{AlreadyDrained, Waiting, Refused}`, `CancelDrainReport{Drained \| Expired{pending}}` | `harness_binding.rs:50-61`, `:184-196`; `harness_dispatch.rs:102-111` | internal |

### 1.6 Uncertain or lost replies

| Type | Variants | Anchor |
|---|---|---|
| `WireOutcome<Reply>` | `Confirmed(Reply)`, `Refused`, `Unknown` | `switchboard-harness-contracts/src/harness_dispatch.rs:34-40` |
| `DispatchResult` | `CancelDrainFinished`, `CancelTaken{drain}`, `Taken`, `Revoked`, `AlreadyTaken`, `PromptRequired{replacement_turn}`, `DefinitelyUnsent`, `StaleTarget`, `PromptFinished{outcome:WireOutcome<PromptCompletion>}`, `PromptFailed{failure}`, `SteerFinished{outcome}`, `SteerInvalidReply`, `SteerNeedsPrompt`, `SteerStartedNewTurn{turn}`, `SettingFinished{observation}`, `SettingKept{reason}` | `harness_dispatch.rs:123-165` |
| `ProviderWireFailure{kind, code:i64, correlation_id}`; `definitely_no_effect()` true for AuthenticationRequired, SessionNotFound, ResourceNotFound, UnsupportedMethod, InvalidParams | `ProviderWireFailureKind` (9 variants) | `harness_dispatch.rs:67-100` |
| `RemoteEffect` | `None`, `Applied`, `Unknown` | `session_owner.rs:389-394` |
| `WorkReply` | `Dispatch(DispatchResult)`, `ConnectionLost` | `harness_binding.rs:32-37` |
| `TurnOutcome` | `Ended{stop_reason, local_cause}`, `Lost{reason:TurnLostReason{ProviderRetired, ProviderTurnFailed, EndNotObservable}}` | `session-event-model/src/session_event.rs:7-13`, `:127-138` |
| Operation snapshot | `stage:ProviderOperationStage{Admitted, MayHaveDispatched, Terminal}`, `effect:ProviderOperationEffect{None, Applied, Unknown}`, `reconciliation:ProviderReconciliationState{Unresolved, Confirmed, NotReconcilable}` | `provider_conversation_contract.rs:525-557`, `:568-586` |
| Wait output | `ConversationOperationWaitOutput{Pending \| Available{settlement} \| OutputUnavailable{reason:{HostRestarted, NotRetained, OutputLimitExceeded, OutputInvalid}}}` | `:776-808` |
| Failure kinds | `ConversationOperationFailureKind{Overloaded, InvalidRequest, InvalidSetting, SettingsUnresolved, UnsupportedCapability, AuthenticationRequired, PermissionRejected, Busy, NotFound, ProviderSessionNotFound, StaleGeneration, Unavailable, ProviderRejected, ProtocolViolation, …}` incl. `OutcomeUnknown`, `CannotSteer`, `NoActiveTurn` (per `session_command_port.rs:171-200`) | `:819-833` |
| Store | `stage MayHaveDispatched` set by `mark_may_have_dispatched`, uncertain listing `unknown_operations`, `blocking_uncertain_operation_ids`, `StoredUncertainOperation` | `crates/switchboard-session-store/src/provider_operation_store.rs:399-485`; `provider_uncertain_operations.rs:12-20` |

### 1.7 Approvals and questions

| Operation | Input | Result | Anchor | Front door |
|---|---|---|---|---|
| Managed ACP permission / elicitation / Cursor question | — | Router's own MCP tools and in-folder actions are auto-allowed (`acp-client-runtime/src/agent_session_client/permission_answer_without_person.rs:1-20`; `router_mcp_tool_allowance.rs:1-20`). Everything else is refused `ApprovalsUnavailableOnBuild`; questions get `{"action":"cancel"}` / `cancelled` (`provider_form_elicitation.rs:237-290`, `provider_cursor_question.rs:155-210`) | `host_request_policy.rs:48-87` | none |
| Codex native approval methods | — | `ManagedInteractionRefusal::codex_response` answers `item/commandExecution/requestApproval`, `item/fileChange/requestApproval`, `item/permissions/requestApproval`, `item/tool/requestUserInput`, `mcpServer/elicitation/request` | `session-event-model/src/managed_interaction_refusal.rs:25-40` | none |
| `ListApprovalsForSessionRequest{cursor:Option<ApprovalRequestId>}` | wrapped in `ApprovalSessionCall<Secret, Payload>{session_id:CentralSessionId, secret, input}` | `ListApprovalsForSessionReply{Page{items:Vec<RequestSummary>, next:Option<ApprovalRequestId>}}` | `crates/approval-request-protocol/src/parent_session_calls.rs:15-63`; RPC `central-link-protocol/src/approval_rpc.rs:165-170` | Central link |
| `ReadApprovalForSessionRequest{request_id}` | — | `{Request{view:Box<RequestView>} \| NotVisible}` | `parent_session_calls.rs:71-86` | Central link |
| `DecideApprovalAsSessionRequest{request_id, operation_id:RequestId, value:Answer{Approval{option_id} \| Question{answer} \| UnprovenCall{decision}}}` | — | `{SavedDecision{decision} \| AlreadyDecided{by, at} \| TooLate \| PersonRequired \| Invalid{reason} \| NotVisible \| OperationConflict}` | `parent_session_calls.rs:89-113`; `approval_answers.rs:24-31` | Central link |
| `PassOnApprovalRequest{request_id, operation_id}` | — | `{PassedOn{to:ApprovalDestination{Session{session_id} \| People}} \| AlreadyDecided \| TooLate \| NotVisible \| OperationConflict}` | `parent_session_calls.rs:115-145` | Central link |
| `DecideRequest{request_id, operation_id, value:ProviderAnswer{Approval{option_id} \| Question{answer}}}` | — | `DecideReplyWire{SavedDecision \| Standing{ending} \| NotVisible \| Invalid \| TooLate \| OperationConflict}` | `destination_requests.rs:19-45`; `approval_answers.rs:6-12` | Central link |
| `PassOnRequest{request_id}`, `ApprovalNotice{request_id}` | — | `PassOnReply{Forwarded, NotVisible, TooLate, Ended}`; `ApprovalNoticeReply{Received, NotHere}` | `destination_requests.rs:47-66`; `parent_session_calls.rs:148-163` | Central link |
| Person replies | `ApprovalListFilter`, `ApprovalListReply`, `ApprovalReadReply`, `ApprovalDecideReply` (exported) | — | `approval-request-protocol/src/lib.rs:72-75` | person link (inferred: `crates/central-person-link/src/lib.rs` references these) |

### 1.8 Settings (model, mode, effort, fast)

| Operation | Input | Result | Anchor | Front door |
|---|---|---|---|---|
| `conversation_settings_set` | `ProviderSettingsSetRequest{target, actor, setting:ProviderSettingName{Mode, Model, Effort, Fast}, value:String}` | `ProviderSettingsResult{target, effective_settings:EffectiveProviderSettings{requested_policy, mapping_status, authentication, provider_permission_mode?, permission_outcome?, mode?, model?, effort?, requested_mode?, mode_reason?, fast?}}` | `interaction_tools.rs:11`; `provider_settings_contract.rs:7-28`; `provider_conversation_contract.rs:323-346`, `:434-441` | MCP |
| `conversation_settings_accept` | `ProviderSettingsAcceptRequest{target, actor}` | `ProviderSettingsResult` | `interaction_tools.rs:22`; `provider_settings_contract.rs:18` | MCP |
| Port `set_setting` | `SetSessionSettingCommand{target, setting_id, value, intent:SettingApplicationIntent, expected_model?, actor}` | `()` / `CommandFailure::{SettingsUnresolved, SettingsContextChanged, InvalidSetting{advertised}}` | `session_command_port.rs:97-105`, `:237` | app-server `thread/settings/update` (via `native_provider_settings.rs:176`) |
| Owner `Set{input, setting:OwnerSetting, value, expected_model}`, `SetInContext{…, reuse_confirmed}`, `AcceptSettings{generation}` | — | `SettingFinished{setting, remote, saved}`, `SettingKept`, `ModelFastFinished{fast:ModelFastOutcome{ConfirmedOff, NotOffered, Refused, Unconfirmed}}`, `SettingNotSent{refusal}` | `session_owner.rs:134-149`, `:488-503`; `owner_ports.rs:265-270` | internal |
| Setting machine | `SessionSetting{Current{value} \| Changing{to, application, observed, prior_outcome_unknown} \| Unresolved{cause:{DefiniteFailure, OutcomeUnknown}, observed}}` | — | `session_setting_machine.rs:13-50` | internal |
| Harness setting result | `SettingObservation{Applied(SettingValueId) \| AppliedWithReadback(SettingReadback{value, catalogue, fast:FastReadback, mode_reason}) \| Refused{current, catalogue} \| Unknown}`; `ProviderSettingKind{Mode, Model, Effort, Fast}`; `ObservedSetting{Confirmed, LastConfirmed, Unknown}`; `ObservationCause` (6) | — | `harness_dispatch.rs:113-185`; `harness_settings.rs:6-78` | internal |
| Catalog shape (wire) | `ProviderSettingsCatalogView{current_mode, modes:Vec<ProviderSettingChoiceView{value,label}>, config_options:Vec<ProviderConfigOptionView{id, name, category?:ProviderSettingName, current_value, choices}>}` | — | `provider_session_inspect.rs:44-68` | MCP `provider_session_inspect` |
| Catalog shape (internal) | `ProviderSettingsCatalogRecord{current_mode, mode_observation:{FromCatalogue,Unconfirmed}, modes, config_options:Vec<ProviderConfigOption{id,name,category,current_value:ProviderConfigValue{Select,Boolean},choices}>, model_reasoning:ModelReasoningMetadata}` | — | `switchboard-harness-contracts/src/provider_settings_data.rs:5-37`; `provider_model_reasoning.rs:8-117` | app-server `model/list` (inferred from `router_session_app_server_methods.rs:25`) |

### 1.9 Watch / history read

| Operation | Input | Result | Anchor | Front door |
|---|---|---|---|---|
| `events_observe` | `BoundedObservationRequest{target, timeout_seconds, max_events, max_bytes, after_sequence?, epoch?, service_epoch?:UuidIdentity}` | `BoundedObservationResult{target, generation, attached, events:Vec<Value>, end_reason:ObservationEndReason, continuation_gap, epoch?}`; provider events are `SequencedEvent{sequence, event:SessionEvent}` | `carrier_tools.rs:206`; `session_observation_contract.rs:11-50`, `:93-96`; `crates/collaboration-service/src/collaboration_application/provider_observation_operations.rs:303-311` | MCP |
| `conversation_operation_show` / `_wait` / `_reconcile` | `{operation_id}` / `{operation_id, timeout_seconds}` | `ConversationOperationSnapshot` / `ConversationOperationWaitResult` | `conversation_operation_tools.rs:62-72` | MCP |
| Hub `attach` | `SessionRef` | `SessionEventAttachment{snapshot, receiver, epoch, latest_issued_sequence}` | `crates/collaboration-contracts/src/session_event_hub.rs:14-25`; `switchboard-session-events/src/provider_session_event_hub.rs:429-453` | faces (internal) |
| `WatchStart{Fresh{target} \| Resume{position:Continuation{target, router_run_id, history_epoch, after}}}` | — | — | `crates/switchboard-session-calls/src/lib.rs:14-62` | **none** (crate unused) |
| `LoadRequest{target, operation_id}`, `LoadQuery{target, operation_id}` | — | — | `crates/switchboard-session-payloads/src/lib.rs:30-44` | **none** (crate unused) |

### 1.10 Skills and commands catalog

| Operation | Anchor | Front door |
|---|---|---|
| Hub `skill_view(session, cwd)` → `SkillViewAttachment{snapshot:SkillView, receiver}` | `session_event_hub.rs` (trait); used at `collaboration-runtime/src/native_skill_binding.rs:218` | app-server `skills/list` (`router_session_app_server.rs:435-441`) |
| Raw `available_commands_update` stored as a `Notice` item, text = serialized update | `acp-client-runtime/src/provider_item_projection.rs:279-282` | `events_observe` |

### 1.11 Other session-related

`compact` (`session_command_port.rs:214`; app-server `thread/compact/start` `router_session_app_server_methods.rs:484-490`); `message_send` / `message_inbox` / `message_status` and `notice_cadence_set` on `/mcp/coordination`; store API `ProviderOperationStore::{admit, admit_queued_prompt_at_dispatch, admit_with_target, inspect, mark_may_have_dispatched, unmark_undispatched, record_target, record_terminal, record_not_reconcilable, confirm_recorded_target, prune_terminal_before}` and session records `{settle_session_operation, record_session, record_session_mode, session_record, list_sessions}` (`switchboard-session-store/src/provider_operation_store.rs:246-684`, `provider_session_record.rs:107-332`). These are internal and have no client front door.

### 1.12 Operation counts by group

These count distinct client-callable entries: MCP tools, port methods, and face methods. Owner commands, which are internal, are in parentheses.

| Group | Count | Entries |
|---|---|---|
| Create / load / resume / close / list / inspect | 11 MCP + 4 port (+6 owner) | MCP: create, load, resume, close, sessions_list, provider_sessions_list, provider_session_inspect, session_inspect, session_rename, endpoints_list, installation_show |
| Prompt | 2 MCP + 1 port (+5 owner) | conversation_prompt, conversation_create_and_prompt; `prompt` |
| Steer | 0 dedicated MCP (via `delivery`) + 1 port (+2 owner) | `steer`; faces `turn/steer`, `_session/steering` |
| Queue | 0 dedicated MCP (via `delivery`) + 4 port (+1 owner) | queue_add, queue_outcome, queue_list, queue_cancel |
| Interrupt / cancel | 2 MCP + 1 port (+3 owner) | conversation_cancel, turn_interrupt; `cancel` |
| Approvals / questions | 0 MCP (4 retired); 7 Central RPCs | List/Read/Decide/PassOn for a session, Decide, PassOn, Notice |
| Settings | 2 MCP + 1 port (+3 owner) | settings_set, settings_accept; `set_setting` |
| Watch / history | 4 MCP + hub attach | events_observe, operation_show/wait/reconcile |
| Skills catalog | 1 face method | `skills/list` |
| Other | 1 port + 4 coordination MCP | compact; message_send, message_inbox, message_status, notice_cadence_set |

---

## 2. Published item and read-call types

**Production status:** neither crate is a dependency of any production crate (see headline 1). Derives: every type below derives `schemars::JsonSchema` except where marked; **none derive `specta::Type`**. Neither `Cargo.toml` declares `specta` or `wire-export` (`crates/switchboard-session-payloads/Cargo.toml:9-13`, `crates/switchboard-session-calls/Cargo.toml:9-13`). JSON Schema artifacts are generated from schemars into `crates/switchboard-session-payloads/contracts/{Item,LoadQuery,LoadRequest}.schema.json, *.fixtures.json, Item.reads.json, Item.negatives.json, session-read-contract.json`, regenerated with `UPDATE_SESSION_READ_CONTRACT=1` (`tests/integration/contract_artifacts.rs:41`, `:482-507`).

**Macro conventions** (`crates/switchboard-session-payloads/src/object_reader.rs`):
- `wire_object!` (`:34-58`): `#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]`, `#[serde(rename_all="camelCase", deny_unknown_fields)]`, plus a hand-written `Deserialize` that accepts only a map.
- `wire_enum!` (`:62-90`): same derives, `#[serde(tag="kind", rename_all="camelCase", rename_all_fields="camelCase", deny_unknown_fields)]`; unit variants read through empty named-field variants.
- `wire_string_enum!` (`:94-123`): same derives, `#[serde(rename_all="camelCase")]`, string-only `Deserialize`.

### 2.1 `switchboard-session-payloads`

| Type | Kind / macro | Anchor | Fields / variants (Rust type) |
|---|---|---|---|
| `Item` | wire_object | `src/session_item.rs:9-20` | `id:ItemId`, `turn:Option<TurnId>` (skip if none), `order:ItemOrder`, `first_seen_at_ms:FirstSeenAtMs` ("Set when the Router first sees this item and carried forward on updates"), `body:ItemBody`. Doc: "The latest body of an item at its fixed place in session history." |
| `ItemBody` | wire_enum | `session_item.rs:22-29` | `User{body:UserBody}`, `Assistant{group:GroupPlace, body:AssistantBody}`, `Session{body:SessionBody}` |
| `GroupPlace` | wire_object | `:31-37` | `id:GroupId`, `order:ItemOrder` |
| `UserBody` | wire_enum | `:39-43` | `Message{text:String}` |
| `AssistantBody` | wire_enum | `:45-57` | `Message{text}`, `Thinking{text}`, `ToolCall{call:ToolCall}`, `Plan{entries:Vec<PlanEntry>}`, `Other{source_kind:String, text:Option<String>}` |
| `SessionBody` | wire_enum | `:59-70` | `Notice{text}`, `SettingChange{text}`, `Usage{reading:UsageReading}`, `Other{source_kind, text?}` |
| `PlanEntry` | wire_object | `:72-79` | `text:String`, `state:PlanEntryState`, `priority:Option<PlanEntryPriority>` |
| `PlanEntryState` | wire_string_enum | `:81-87` | `Pending`, `InProgress`, `Completed` |
| `PlanEntryPriority` | wire_string_enum | `:89-95` | `High`, `Medium`, `Low` |
| `ToolCall` | wire_object | `src/tool_call.rs:11-22` | `source_name:Option<String>`, `kind:ToolKind`, `title:Option<String>`, `action:ToolAction`, `state:ToolState`, `locations:Vec<FileLocation>` |
| `ToolKind` | wire_string_enum | `:24-36` | `Read, Edit, Delete, Move, Search, Execute, Think, Fetch, Other` |
| `ToolAction` | wire_enum | `:38-62` | `NotReported`, `Shell{command:String, folder:Option<String>}`, `FileChange{changes:Vec<FileChange>}`, `FileRead{path:String, lines:Option<LineRange>}`, `Search{query:String, over:SearchOver}`, `Fetch{url:String}`, `SubAgent{description:Option<String>, child:Option<workspace_ids::SessionRef>}`, `Other{input:RawInput}` |
| `FileLocation` | wire_object | `:64-70` | `path:String`, `line:Option<u32>` |
| `LineRange` | struct; derives Clone, Copy, Debug, Eq, PartialEq, Serialize, JsonSchema; `rename_all="camelCase", deny_unknown_fields`; custom Deserialize validates ≥1 | `:72-80`, `:124-139` | private `first_line:u32`, `line_count:u32` (schemars range 1..u32::MAX) |
| `LineRangeError` | enum, no serde, no JsonSchema | `:82-86` | `FirstLineZero`, `LineCountZero` |
| `SearchOver` | wire_string_enum | `:141-147` | `FileNames, FileContents, Web` |
| `FileChange` | wire_object | `:149-156` | `path:String`, `change:FileChangeKind`, `diff:Option<FileDiff>` |
| `FileChangeKind` | wire_enum | `:158-165` | `Added`, `Changed`, `Removed`, `Moved{from:String}` |
| `FileDiff` | wire_enum | `:167-176` | `Texts{old:Option<String>, new:String}`, `UnifiedPatch{patch:String}` |
| `RawInput` | wire_enum | `:178-186` | `NotReported`, `Value{value:serde_json::Value}`, `TooLarge{bytes:DecimalCount}` |
| `ToolState` | wire_enum | `:188-214` | `Pending`, `Running{output_so_far:Option<BoundedText>}`, `Completed{output?:BoundedText, exit_code?:i32}`, `Failed{output?, exit_code?:i32, message?:BoundedText}`, `Declined{message?}` |
| `BoundedText` | wire_object | `:216-222` | `text:String`, `cut:bool` |
| `UsageReading` | wire_object | `src/usage_reading.rs:7-13` | `metric:UsageMetric`, `scope:UsageScope`, `amount:UsageAmount` |
| `UsageMetric` | wire_enum | `:15-26` | `ContextUsed, InputTokens, OutputTokens, ReasoningTokens, CacheReadTokens, CacheWriteTokens, Cost, Other{source_name:String}` |
| `UsageScope` | wire_string_enum | `:28-33` | `Turn, Session` |
| `UsageAmount` | wire_enum | `:35-47` | `Count{value:DecimalCount, capacity:Option<DecimalCount>}`, `Money{amount:MoneyAmount, currency:MoneyCurrency}` |
| `ItemId`, `TurnId`, `GroupId` | newtype macro; derives Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize, JsonSchema; `try_from/into String`; schema minLength 1, maxLength 256, control-free pattern | `src/item_identifiers.rs:45-96` | `String` (1..=256 bytes, no control chars) |
| `ItemIdentifierError` | enum, no serde | `:13-18` | `Empty, TooLong, ControlCharacter` |
| `ItemOrder` | newtype; Copy, Ord, Serialize, Deserialize, JsonSchema; `#[serde(transparent)]` over `DecimalCount` | `:98-138` | `u64` as **decimal string** |
| `DecimalCount` | newtype; Copy, Ord, Serialize, Deserialize, JsonSchema; `try_from/into String`; schema pattern = canonical u64 decimal, maxLength 20 | `src/decimal_count.rs:29-35`, `:36-62` | `u64` as **decimal string** |
| `DecimalTextError` | enum, no serde | `:8-14` | `Empty, NonDecimal, LeadingZero, OutOfRange` |
| `FirstSeenAtMs` | newtype; Copy, Ord, Serialize, Deserialize; `try_from/into u64`; **hand-written JsonSchema** `{integer, 0..=9007199254740991}` | `src/first_seen_at_ms.rs:8-14`, `:58-66` | `u64` as **JSON integer**, max 2^53−1 (doc `:8-11`) |
| `FirstSeenAtMsError` | struct, no serde | `:43-44` | — |
| `MoneyAmount` | newtype; Serialize, Deserialize, JsonSchema; `try_from/into String`; pattern nonneg decimal, maxLength 40 | `src/money_reading.rs:12-19` | `String` |
| `MoneyCurrency` | newtype; same; minLength 1, maxLength 16, control-free | `:101-110` | `String` |
| `MoneyAmountError`, `MoneyCurrencyError` | enums, no serde | `:52-58`, `:143-148` | — |
| `LoadRequest`, `LoadQuery` | structs; Clone, Debug, Eq, PartialEq, Serialize, JsonSchema; camelCase deny_unknown; custom Deserialize | `src/lib.rs:30-78` | `target:workspace_ids::SessionRef`, `operation_id:SessionOperationId` |

`workspace_ids::SessionRef` here is `{machine_id:MachineId, session_id:SessionId}`. It has no endpoint, and it derives `specta::Type` under `wire-export` (`crates/workspace-ids/src/lib.rs:210-224`). This differs from `message_board::SessionRef{endpoint, session_id}`, which events and the hub use (`crates/message-board/src/board_identity.rs:220-223`).

### 2.2 `switchboard-session-calls`

| Type | Anchor | Derives / serde | Fields / variants |
|---|---|---|---|
| `Continuation` | `src/lib.rs:14-49` | Clone, Debug, Eq, PartialEq, Serialize, JsonSchema; camelCase deny_unknown; custom Deserialize | `target:SessionRef`, `router_run_id:RouterRunId`, `history_epoch:HistoryEpoch`, `after:IssuedPosition` |
| `WatchStart` | `:51-62` | Serialize, Deserialize, JsonSchema; `tag="kind"`, camelCase, deny_unknown | `Fresh{target:SessionRef}`, `Resume{position:Continuation}` |
| `HistoryEpoch`, `IssuedPosition` | `src/position_number.rs:33-83` | Copy, Ord, Serialize, Deserialize, JsonSchema; `try_from/into String` | `u64` as **decimal string** |
| `DecimalPositionError` | `:7-18` | thiserror | `Empty, NonDecimal, LeadingZero, OutOfRange` |
| `FrameOrdinal` | `src/frame_ordinal.rs:7-12` | Copy, Ord, Serialize, Deserialize, JsonSchema; `try_from="u64", into="u32"` | `NonZeroU32` (FIRST = 1) |
| `FrameOrdinalError`, `FrameOrdinalExhausted` | `:26-40` | thiserror | `Zero, OutOfRange`; `AtMaximum` |

---

## 3. Session events on main

| Fact | Anchor |
|---|---|
| `SessionEvent` still has the same 12 variants (TurnStarted, InputAccepted, TurnEnded, ItemStarted, ItemUpdated, ItemCompleted, InteractionRequested, InteractionResolved, StateChanged, CapabilitiesChanged, SettingsChanged, ResyncRequired) and now **derives `schemars::JsonSchema`** | `crates/session-event-model/src/session_event.rs:180-229` |
| Item events carry the **old** `SessionItem{item_id:String, kind:SessionItemKind, text:Option<String>}` (now with JsonSchema) | `session_event.rs:149-178` |
| `StopReason`, `LocalCause` moved to `switchboard-harness-contracts` and re-exported | `session_event.rs:5`; `switchboard-harness-contracts/src/harness_dispatch.rs:49-65` |
| `InputId`, `PromptContent` re-exported from harness contracts | `session-event-model/src/input_identity.rs:1`, `prompt_content.rs:1-4` |
| `PendingInteractions` has hand-written JsonSchema (minItems 1) | `session-event-model/src/session_state.rs:20-30` |
| Hub moved to `switchboard-session-events::ProviderSessionEventHub`; per-session `replay_epoch` (starts 0), `next_sequence` (starts 1), `items:BTreeMap<String, RetainedItem{latest, completion}>` | `crates/switchboard-session-events/src/provider_session_event_hub.rs:34-61`, `:73-80` |
| Only the **latest** update per item, plus its completion, is retained for replay | `provider_session_event_hub.rs:57-61`, `:95-96`, `:321-324` |
| Epoch +1 / sequence reset on resync paths (projection rejection, Unloaded/Closed, `begin_history_replay`) | `:198-213`, `:339-352`, `:359-395` |
| Attach now also returns `latest_issued_sequence` | `collaboration-contracts/src/session_event_hub.rs:19-25`; `provider_session_event_hub.rs:452-453` |
| New publication inbox: `HubPublicationStamp{incarnation:Uuid, sequence:u64}`, `HubPublicationFact{Event, PreviousTurnEnded, Skills, ReplayBoundary, HistoryUnavailable}` | `switchboard-session-events/src/provider_session_event_hub_inbox.rs:17-39` |
| Wall clock: no event field. The hub uses the injected `RuntimeClock::utc_now()` only for inventory activity (`updated_at_seconds`). The app-server face stamps `startedAtMs` / `completedAtMs` at render time. `first_seen_at_ms` exists only in the unused payload crate. `LastLiveTurn.observed_at_ms` is owner state, not an event | `provider_session_event_hub.rs:36`, `:296-298`; `collaboration-runtime/src/app_server_event_forwarding.rs:211`, `:309`; `provider-session-machines/src/session_owner.rs:154-162` |
| Provider observation emits `SequencedEvent{sequence, event}`; `ObservationCursor{epoch, after_sequence}`; request adds `service_epoch` | `collaboration-service/.../provider_observation_operations.rs:303-311`; `collaboration-protocol/src/session_observation_contract.rs:35-50`, `:93-96` |

---

## 4. Specta on main

| Fact | Anchor |
|---|---|
| Pins: `specta = { version = "=2.0.0-rc.28", default-features = false }`, `specta-serde = "=0.0.15"`, `specta-typescript = "=0.0.15"` | `Cargo.toml:243-245` |
| Crates with a `wire-export` feature (11): approval-request-protocol, collaboration-central-core, fleet-engine, fleet-runtime-ports, fleet-signin, message-board, central-link-protocol, fleet-contracts, fleet-identity-protocol, workspace-model, workspace-ids | `grep -l wire-export crates/*/Cargo.toml` |
| Feature examples: `approval-request-protocol` `wire-export = ["dep:specta", "dep:specta-typescript", "workspace-ids/wire-export"]`; `workspace-ids` `wire-export = ["dep:specta"]`; `central-link-protocol` adds `dep:specta-serde` | `crates/approval-request-protocol/Cargo.toml:13-14`, `:27-31`; `crates/workspace-ids/Cargo.toml:9-10`; `crates/central-link-protocol/Cargo.toml:11` |
| Annotation: `#[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), derive(specta::Type))]` next to serde and schemars derives | e.g. `crates/approval-request-protocol/src/approval_values.rs:172-179` (`ApprovalWindow`), `crates/workspace-ids/src/lib.rs:215-221` (`SessionRef`) |
| Exporter = an integration test (no binary or xtask): `Types::default().register::<T>()…`, then `Typescript::default().header(..).export(&types, specta_serde::PhasesFormat)`. It compares with the committed file and rewrites it with `UPDATE_APPROVAL_TYPES=1`. Module gated `#[cfg(all(feature = "wire-export", not(target_arch = "wasm32")))]` | `crates/approval-request-protocol/tests/integration/typescript_export.rs:8-71`; gate `tests/integration/main.rs:9-10` |
| Output paths | `crates/approval-request-protocol/contracts/approval-requests.ts`; `crates/central-link-protocol/contracts/{mac-call-capabilities,message-settlement}.ts` (`src/*_typescript_test.rs:37`, `:47`); `crates/fleet-identity-protocol/contracts/session-lifecycle.ts` (`tests/integration/session_typescript.rs:28`); `crates/collaboration-central-core/contracts/central-sign-in.ts` (`src/signin_wire_export_test.rs:242`) |
| Tagged enums: `specta_serde::PhasesFormat` follows serde's `tag="kind"`, `rename_all`. Output is a discriminated union, e.g. `export type Answer = { kind: "approval"; optionId: OfferedOptionId } \| …` | `contracts/approval-requests.ts:3`; macro serde attrs `src/approval_wire_codec.rs:84-85` |
| 64-bit integers: specta-typescript 0.0.15 **forbids** exporting `usize/isize/i64/u64/i128/u128` (`BigIntForbidden`). No `BigIntExportBehavior` setting is used. The Router overrides per field with `specta(type = specta_typescript::Number)` for bounded timestamps (max 2^53−1) or `specta(type = String)`, or with a manual `impl specta::Type` returning `Number` | `~/.cargo/registry/.../specta-typescript-0.0.15/src/error.rs:9-14`, `:412-414`; `crates/fleet-identity-protocol/src/identity_values.rs:87-99`; `crates/fleet-signin/src/fence_revision.rs:9-11`; `crates/approval-request-protocol/src/destination_requests.rs:21` |
| **Session crates: no `wire-export`** in switchboard-session-payloads, switchboard-session-calls, switchboard-session-events, session-event-model, switchboard-harness-contracts, provider-session-machines, collaboration-contracts (not in the grep list; payload/calls Cargo deps listed in §2). Their u64 wire values are decimal strings (`DecimalCount`, `ItemOrder`, `HistoryEpoch`, `IssuedPosition`) or a bounded integer (`FirstSeenAtMs`), which would sidestep `BigIntForbidden` (inferred) | — |

---

## 5. Per-agent differences on main

### 5.1 Kind enums

| Enum | Anchor | Variants |
|---|---|---|
| `ProviderKind` (ACP providers) | `crates/collaboration-protocol/src/provider_conversation_contract.rs:12-41` | `ClaudeCode`→`claude-local`, `Cursor`→`cursor-local`, `Antigravity`→`antigravity-local`; `ALL` has 3 |
| `HarnessKind` (remote start; specta under wire-export) | `crates/fleet-identity-protocol/src/remote_start.rs:25-35` | `Codex`, `Claude`, `Cursor` (**no Antigravity**) |
| `SessionProviderFamily` | `crates/agent-session-inventory/src/session_provider_family.rs:4-8`, label `:16` | `Codex`, `External(ProviderKind)`, `Unclassified` |
| TUI provider filter | `crates/agent-session-tui/src/session_picker/filter/provider_filter_model.rs:12-30` | includes `Antigravity` |
| Built-in profile (per-kind Host facts) | `crates/codex-router-host/src/built_in_provider_profile.rs:59-73` | Antigravity: executable `agy`, flags `--antigravity-acp-executable/arguments`, generation ordinal 3, picker `Standard`, persistence `Unspecified`, full-access flag `--dangerously-skip-permissions` |
| Behavior wiring | `crates/codex-router-host/src/provider_startup_composition.rs:138-139` | `Antigravity → AntigravityAcpBehavior` |

### 5.2 Antigravity: every Rust file

**Antigravity-specific behavior** (`crates/acp-provider-adapters/src/antigravity_behavior.rs`):

| Facet | Anchor | Fact |
|---|---|---|
| Auth | `:26-31` | `NotRequested` (Mac's existing sign-in) |
| Setting confirmation reuse | `:33-38` | never |
| Model metadata | `:40-51` | `Unavailable` / `Unknown(UnsupportedSource)`; model and thinking level are plain `configOptions` `model`, `thought_level` (doc `:15-16`) |
| Auto permission mode | `:53-63` | realized by `auto`, fallback `default`, realization `Unknown` |
| Skills | `:65-77` | `Unavailable(UnestablishedClassification)`; `compaction: None` |
| Prepare | `:79-86` | selected skills refused `SourceUnavailable`; slash commands pass through |
| Compact | `:88-92` | sends `/compact` |
| Steer | `:94-96` | `SteerWire::ConcurrentPrompt` (rejects `_session/steering` with -32601, doc `:5-8`) |
| MCP schema patterns | `:98-102` | `Re2` |
| MCP tool call identity | `:104-117` | name `mcp_<server>_<tool>`, title `Run mcp_<server>_<tool>` |
| Tests | `antigravity_behavior_test.rs:5-39` | concurrent-prompt steer; `/compact`; auto→default; slash pass-through and refused skills |

**Production files that mention Antigravity:**

| File | What it does with Antigravity |
|---|---|
| `crates/acp-provider-adapters/src/lib.rs:8,16` | exports the behavior |
| `crates/acp-client-runtime/src/provider_behavior.rs:115` | trait doc for RE2 workaround (shared hook `mcp_tool_schema_patterns`) |
| `crates/acp-client-runtime/src/router_mcp_tool_allowance.rs:1-20` | auto-allows permission requests for the Router's own MCP tools, matched by the agent's `name`/`title` (shared; motivated by Antigravity) |
| `crates/acp-client-runtime/src/owner_wire/concurrent_prompt_turns.rs:1-18` | steering by a second `session/prompt` (shared mechanism; Antigravity is its user) |
| `crates/collaboration-client/src/mcp_stdio_bridge.rs:1-3,57` | stdio-to-HTTP MCP bridge for agents without HTTP MCP (Antigravity) |
| `crates/collaboration-client/src/re2_schema_patterns.rs:1-5` | rewrites tool-schema `pattern`s for agy's RE2 |
| `crates/collaboration-protocol/src/provider_conversation_contract.rs:17,22,30` | enum variant and endpoint id |
| `crates/codex-router-host/src/built_in_provider_profile.rs:59-73` | launch profile |
| `crates/codex-router-host/src/provider_startup_composition.rs:138-139,274` | behavior wiring; groups with Cursor at `:274` |
| `crates/codex-router-host/src/provider_settings_section.rs:88-105` | opt-in `providers.antigravity` entry in `settings.jsonc` |
| `crates/codex-router-host/src/external_provider_supervisor/provider_full_access_guard.rs:14-20` | no Antigravity ACP mode counts as full access |
| `crates/codex-router-host/src/recipient_antigravity_inventory.rs:1-16` | read-only custody evidence for interactive `agy` conversations in `$HOME/.gemini/antigravity-cli/conversations/<uuid>.db` |
| `crates/codex-router-host/src/recipient_session_inventory.rs:4,47` | `ManagedAntigravity` inventory source |
| `crates/codex-router-host/src/host_configuration.rs:73,113,189`, `collaboration_runtime.rs:34,107-108`, `collaboration_runtime/startup_composition.rs:71,143,475`, `lifecycle_owner/collaboration_lifecycle.rs:15,77-78`, `lib.rs:126`, `collaboration_runtime/message_startup_cases.rs:48`, `host_manifest_publication_tests.rs:74,151` | conversations-directory config and plumbing; built-in launch constructor |
| `crates/switchboard-message-custody/src/recipient_sessions.rs:85-86,154` | `ManagedAntigravity`, `AntigravityCli` recipient sources |
| `crates/codex-router-cli/src/host_command/{mod.rs:129-161, start_flag_validation.rs:16-17,76, provider_launch_configuration.rs:37-40}` | CLI flags; opt-in launch merge |
| `crates/codex-router-cli/src/doctor_command.rs:352-354` | doctor row |
| `crates/agent-collaboration/src/current_session_identity.rs:32-33,246` | `ANTIGRAVITY_CONVERSATION_ID` → `antigravity-local` |
| `crates/agent-collaboration/src/{lib.rs:27, conversation_commands.rs:44,72}` | CLI help text |
| `crates/agent-session-inventory/src/{session_provider_family.rs:16, session_commands/session_catalog_records.rs:260}` | label; grouped with Cursor for records |
| `crates/agent-session-tui/src/session_picker/{filter/provider_filter_model.rs:12-30, grouping/session_grouping/mod.rs:111}` | filter chip; sort order 3 |
| `crates/switchboard-coordination-ports/src/message_tools/message_tool_text.rs:128-143`, `crates/collaboration-service/src/collaboration_application/link_answers.rs:275-279` | wording lists the env var |
| `crates/codex-router-debug-hosts/src/bin/provider-only-debug-host.rs:24-40` | `--antigravity` debug host |

**Tests that mention Antigravity:**
- `codex-router-host/tests/integration/provider_acp_busy_prompt/{antigravity_placements.rs, antigravity_mcp.rs, acp_busy_host.rs}`: real-Host steer placement and Router MCP tools inside Antigravity.
- `acp-client-runtime/src/{router_mcp_tool_allowance_test.rs, mcp_http_server_test.rs, owner_wire/concurrent_prompt_turns_test.rs}`.
- `collaboration-client/src/mcp_stdio_bridge_test.rs`.
- `codex-router-host/src/{built_in_provider_profile_test.rs, provider_settings_section_test.rs, recipient_antigravity_inventory_test.rs, recipient_*_test.rs, provider_full_access_guard_test.rs, provider_startup_model_picker_test.rs, provider_retention_startup_test.rs}`.
- `codex-router-cli/src/{doctor_command_test.rs, host_command/command_contract_tests.rs}`.
- `agent-collaboration/tests/...`: mostly `env_remove("ANTIGRAVITY_CONVERSATION_ID")`.
- `agent-session-tui` filter and grouping tests.
- `switchboard-message-custody/src/recipient_sessions_test.rs`.
- `fleet-wakes/src/keep_warm_store_test.rs:28`.
- `collaboration-mcp/src/mcp_server/snapshots/session_success_schemas.json`: endpoint enum in a schema snapshot (inferred).

### 5.3 Fact matrix (main)

Projection for all three ACP providers is the shared `crates/acp-client-runtime/src/provider_item_projection.rs` (536 lines), plus the per-provider `ProviderBehavior`. **"New item" cells are never "typed field in the new item" on main.** The new `Item` has typed slots for these facts (`tool_call.rs`, `usage_reading.rs`, `session_item.rs`), but no producer fills them. So each cell names the slot that exists and then what actually reaches `SessionEvent`.

Codex: no `SessionEvent`s. `events_observe` passes native frames through as `Value` with no cursor (`crates/collaboration-client/src/observation_session.rs:356`). This is a **separate channel** for every Codex row unless noted.

| Fact | Claude (ACP) | Cursor (ACP) | Antigravity (ACP) | Codex | New-item slot (unused) |
|---|---|---|---|---|---|
| Assistant text | old item `AgentMessage`; `ItemUpdated` carries the full accumulated text (`provider_item_projection.rs:287-332`); non-text blocks dropped (`:292-295`) | same | same | separate channel | `AssistantBody::Message{text}` `session_item.rs:47` |
| Thinking | old item `AgentThought` (`:248-250`) | same | same | separate channel | `AssistantBody::Thinking` `:48` |
| Tool name | **dropped** (ACP `ToolCall.name` not read; item has `tool_kind` category + title text, `:355-370`, `:509-522`). The name is read only for permission auto-allow (`router_mcp_tool_allowance.rs:1-20`) | dropped | dropped (but agy's `mcp_<server>_<tool>` name is matched for allowance, `antigravity_behavior.rs:104-117`) | separate channel | `ToolCall.source_name` `tool_call.rs:13-14` |
| Tool input | **dropped** | dropped | dropped | separate channel | `ToolAction::*`, `RawInput` `tool_call.rs:38-62`, `:178-186` |
| Tool output | **dropped** | dropped | dropped | separate channel | `ToolState::{Running,Completed,Failed}.output`, `exit_code` `:188-214` |
| Diff | **dropped** | dropped | dropped | separate channel | `FileChange.diff:FileDiff` `:149-176` |
| Terminal output | **dropped** | dropped | dropped | separate channel | `ToolState` output (inferred mapping) |
| Plan entries | **rendered into text** `- {status:?}: {content}`, priority dropped (`:425-450`) | text; plus `cursor/update_todos` → `Plan` item `plan:{tool_call_id}` (`provider_cursor_plan_items.rs:102-123`, `:230-236`) | text (ACP path) | separate channel | `AssistantBody::Plan{entries:Vec<PlanEntry>}` with state and priority |
| Usage counters | **rendered into text**: serialized ACP `UsageUpdate{used,size,cost}` in `Usage` item (`:275-278`); end-of-turn usage not compiled (no unstable feature) | same | same | separate channel | `UsageReading{metric, scope, amount}` `usage_reading.rs:7-47` |
| Approval | **refused** (`ApprovalsUnavailableOnBuild`), no event (`host_request_policy.rs:48-87`); Router-tool and in-folder requests auto-answered | same | same; Router MCP tools auto-allowed by agy naming | refused (`managed_interaction_refusal.rs:25-40`) | none |
| Question | **refused** (elicitation answered `cancel`, `provider_form_elicitation.rs:237-290`) | same, plus `cursor/ask_question` cancelled (`provider_cursor_question.rs:155-210`) | same | refused (`item/tool/requestUserInput`, `managed_interaction_refusal.rs:31`) | none |
| Model / mode / effort | **typed** `SettingsChanged{SessionSettings}`; text `ModeChange` / `ConfigChange` items (`:263-270`); catalog via `provider_session_inspect`, `model/list` | same; model list via `cursor/list_available_models` (inferred unchanged) | same; model + `thought_level` as configOptions, metadata `Unavailable` (`antigravity_behavior.rs:15-16`, `:40-51`) | separate (`session_inspect`) | `SessionBody::SettingChange{text}` (text only) |
| Session state | **typed** `StateChanged` from owner publications (`codex-router-host/src/session_owner_publication.rs:134-145`) | same | same | separate channel | none |
| Turn start / end | **typed** `TurnStarted{turn_id (UUIDv7), input_id}`, `TurnEnded{TurnOutcome}` (`session_owner_publication.rs:145-175`) | same | same; turn ends with the last concurrent RPC's reply (`concurrent_prompt_turns.rs:1-18`) | separate channel | `Item.turn:Option<TurnId>` |
| Sub-agent link | not found (no field on `SessionItem`) | not found | not found | separate (Codex stored-thread `subagents` filter, inferred unchanged) | `ToolAction::SubAgent{description, child:SessionRef}` `tool_call.rs:54-59` |
| Compaction notice | `ToolCall` item with `tool_kind = "contextCompaction"` from the Claude `_meta` hint (`provider_item_projection.rs:49-98`, `:359-363`) | not found (no hint) | not found (`compaction: None`, `antigravity_behavior.rs:73-76`); `/compact` is sent as a prompt | separate channel | none |
| Error detail | typed `TurnOutcome::Lost{reason}` only; unknown update kinds → `Unknown{source_kind}` items (`:465-486`); operation failures carry text on MCP results (`ConversationOperationFailure.message`, `session_command_port.rs:149-152`) | same | same | separate channel | `ToolState::Failed{message}`, `AssistantBody::Other` |

---

## Could not establish

- Whether any branch or plan wires `switchboard-session-payloads::Item` into a producer. On main it has none.
- Which client calls the Central approval RPCs for a TUI session (`central-person-link` was not read in depth).
- Whether Claude or Cursor emit `usage_update` in practice.
- Whether Cursor model discovery is unchanged (`cursor_behavior.rs` on main was not reopened).
- How the Codex column renders on main beyond native passthrough (the `codex-acp-adapter` projections on main were not reopened).
