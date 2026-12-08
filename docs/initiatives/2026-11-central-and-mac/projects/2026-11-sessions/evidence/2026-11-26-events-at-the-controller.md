1. Claude Code and Cursor share the external ACP ingress. Message chunks can lack a message ID, and standard updates do not carry a turn ID. Codex native deltas carry thread, turn and item IDs.
2. External ACP updates, callbacks and correlated replies diverge before the session owner. Codex has separate raw relay, reverse ACP, observation and direct request paths.
3. The current ACP projector copies the cumulative text item on each chunk; the hub retains the latest snapshot. This path cannot recover original frame boundaries.
4. The embedded ACP fixtures contain 34 assistant chunks across 29 case/session pairs with chunks. Median chunk frame size is 197.5 bytes, with 24 pairs showing one chunk and five showing two.
5. A reconstructed ACP pressure frame is 1,048,760 bytes without its newline. Fixture coverage establishes example sizes and counts, with no live event rate.

# 1. Inbound frames and their first decoders

**Read in source.** Product pin `e4708e9098ec34c32dbfc1fb39f4b7a98ce9f25b`. The name column is the incoming wire kind. A patch applies only fields present and a delta contributes content. A one-off reports a transition or fact. A whole carries the current value of the named field or element. In the schema material, optional IDs are not guaranteed on every occurrence. Catalog entries are possible wire shapes, while fixture counts are the observations in §5. The authority for the native catalog is the checked-in schema, not a claimed runtime sample.

## ACP, Claude Code and Cursor

**Read in source.** Shared ingress decodes JSON at `crates/acp-client-runtime/src/provider_callback_claims.rs:25–42`, then passes lines to the ACP SDK in `agent_session_client/provider_connection_task.rs:172–209,290–322` (all short ACP paths below are under `crates/acp-client-runtime/src/`). Owning-stream dispatch recognizes exactly eleven update labels, checks kind before typed decode, and projects at `provider_update_kind.rs:5–19` and `owner_wire/owner_session_stream.rs:469–539`. For these rows, S = `params.sessionId`, M = optional `update.messageId` on a content chunk, T = `update.toolCallId`. None of the standard update envelopes has a JSON-RPC request ID or a native turn ID. Shared schema `protocol-schemas/acp-protocol/stable-schema.json`, definitions SessionNotification, ContentChunk, ToolCall, ToolCallUpdate and SessionUpdate.

| Wire kind | IDs | Wire semantics and current decoder/projection |
|---|---|---|
| session/update · user_message_chunk | S, optional M | Append text piece while kind and M match. Nontext closes current text. Stream :503 and provider_item_projection.rs:242–244,287–330. |
| session/update · agent_message_chunk | S, optional M | Append text piece; assistant text additionally feeds turn-output capture. Stream :503,527–539 and projection :245–247,287–330. |
| session/update · agent_thought_chunk | S, optional M | Append thought text piece, independently of assistant/user kind. Stream :503 and projection :248–250,287–330. |
| session/update · tool_call | S, T | Whole announcement or replacement for same T. Title/kind/status projection. Callback routing observes ownership before stream. owner_callback_routing.rs:79–116 and projection :355–380. |
| session/update · tool_call_update | S, T | Patch for T. Missing kind/title/status retains old value; requires retained item or valid turn claim. Stream :514–519 and projection :383–422. |
| session/update · plan | S | Whole plan entries snapshot. Re-renders and replaces current plan text. Stream :503 and projection :425–449. |
| session/update · available_commands_update | S, command names | Whole advertised command list. Raw metadata may inform skill rows. Stream :503 and projection :141–183,279–283. |
| session/update · current_mode_update | S, currentModeId | Whole active mode selection. Also produces a setting observation. Stream :524–525 and projection :263–266. |
| session/update · config_option_update | S, option and choice IDs | Whole advertised config options list. Stream :524–525 and projection :267–270. |
| session/update · session_info_update | S | Patch to session info, projected as a metadata fact. Stream :503 and projection :271–274. |
| session/update · usage_update | S | Whole usage observation of the reported fields, not a text delta. Stream :503 and projection :275–278. |
| session/update · plan_update | S, schema planId | Patch in the checked-in stable schema; this Router's eleven-label classifier treats it as an unknown informational update. Stream :491–501. |
| session/update · plan_removed | S, schema planId | One-off removal in the checked-in schema; this Router classifies it unknown. Stream :491–501. |
| session/update · other label | S and any opaque extras | No typed interpretation. May emit one bounded Unknown item with safe label and optional content text. Stream :491–512 and projection :465–486. |

**Read in source.** Connection-level callbacks below are parsed before the session stream. R = top-level JSON-RPC id. A request without a recognized method or live route is refused by `agent_session_client/provider_request_fallback.rs:16–36,49–65`.

| Agent-to-Router wire kind | IDs | Semantics and first specific decode |
|---|---|---|
| session/request_permission | R, sessionId, toolCall.toolCallId, permission option IDs | One request. SDK typed callback enforces live turn/route and hands off approval or responds Cancelled. agent_session_client/provider_connection_task.rs:208–288; external_approval_dispatch.rs:50–98 under same subdirectory. |
| cursor/ask_question | R, toolCallId, questions[].id and options[].id. Session is resolved from the tool claim | One question request. agent_session_client/provider_cursor_question.rs:151–200. |
| cursor/create_plan | R, toolCallId, todos[].id. Session is resolved from the tool claim | One request and proposed plan snapshot. agent_session_client/provider_cursor_create_plan.rs:125–208. |
| cursor/update_todos (request) | R, toolCallId, todos[].id | Whole replacement or ID-based merge according to merge flag, in associated owner turn. provider_cursor_plan_items.rs:130–144,191–240. |
| cursor/update_todos (notification) | toolCallId, todos[].id | Same payload and state path, no response ID. provider_cursor_plan_items.rs:223–244. |
| elicitation/create | R, scope.sessionId required by the implemented form handler and request-specific payload | One form elicitation; route/typed schema decision separate from stream. agent_session_client/provider_form_elicitation.rs:229–285. |
| _auth/status_update | Connection scoped; no session ID or R in the decoded shape | Authentication state/status fact, common handler recognizes it on its connection. agent_session_client/provider_auth_status_update.rs:32–90. |
| _session/state | sessionId; no turn or R | Whole profile state. Attached provider-originated turn can be marked ended when its session reports Idle, with matching session. owner_wire/owner_session_stream.rs:395–425 and crates/session-event-model/src/session_profile_codec.rs:23–27,285–300. |
| fs/read_text_file | R, sessionId, path | Standard whole callback request; fallback in this Host chain. |
| fs/write_text_file | R, sessionId, path | Standard whole callback request; fallback in this Host chain. |
| terminal/create | R, sessionId | Standard whole callback request; fallback in this Host chain. |
| terminal/output | R, sessionId, terminalId | Standard callback request; fallback in this Host chain. |
| terminal/release | R, sessionId, terminalId | Standard callback request; fallback in this Host chain. |
| terminal/wait_for_exit | R, sessionId, terminalId | Standard callback request; fallback in this Host chain. |
| terminal/kill | R, sessionId, terminalId | Standard callback request; fallback in this Host chain. |
| mcp/connect | R and MCP route payload | Standard request in checked-in schema; no dedicated handler found on this chain. |
| mcp/message (request) | R and MCP route/message identifiers if present | MCP envelope transported as a whole; no dedicated handler found on this chain. |
| mcp/disconnect | R and MCP route payload | Standard one-off request; no dedicated handler found on this chain. |
| mcp/message (notification) | No outer R; MCP route/message identifiers if present | No owning-stream projection found. |
| elicitation/complete | Elicitation identity as supplied; no outer R | One-off standard notification; no owning-stream projection found. |
| $/cancel_request | Referenced request ID in params; no outer R | One-off cancellation correlation, seen in fixtures. No owning-stream item projection, and no claim here about SDK internal handling. |
| Unrecognized extension request or notification | R only on requests; opaque params otherwise | Request fallback returns Method Not Found. Non-session stream notifications reaching project_update are ignored. |

**Read in source.** Outbound request responses arrive without an echoed method, so the pending JSON-RPC ID determines which consumer decodes the payload. There is no shared content-result event. The following rows enumerate the content and lifecycle result paths in the Host path. The Claude extension schema also defines `_session/goal`; recognition by this Host was not found. `_session/steering` is a Router-to-agent command whose **response** is inbound, not an incoming callback.

| Answer to request | IDs | Semantics and specific decode |
|---|---|---|
| initialize | R, capabilities and agent/auth catalog without session ID | Whole negotiation result. agent_session_client/provider_connection_task.rs:324–335, agent_session_client/provider_initialize_request.rs:13–55. |
| authenticate | R | One completion/error; runtime auth status can arrive separately. agent_session_client/provider_connection_task.rs:324–348. |
| session/new | R, returned sessionId; model/mode/config IDs when present | Whole new binding/setup response. owner_wire/owner_session_open.rs:65–103,145–203. |
| session/load | R; existing session resolved from request context | Whole restored setup; replay content is a stream of separate session/update notifications. owner_wire/owner_session_open.rs:204–248 and owner_session_replay.rs:25–113. |
| session/resume | R; existing session from context | Whole setup/ack, with history reported separately as unavailable on this route. owner_wire/owner_session_open.rs:204–248. |
| session/list | R; session IDs in returned records and pagination cursor where supplied | Whole returned page. agent_session_client/provider_lifecycle_requests.rs:5–40. |
| session/set_mode | R; selected mode from command or compatibility evidence | One ack, with independent mode notification possible. owner_wire/owner_session_setting.rs. |
| session/set_config_option | R; option and value IDs in returned configuration | Whole current config returned, validated and fed to setting observation. provider_setting_application.rs:417–492. |
| session/prompt | R, stopReason; scoped by local run/turn | One terminal fact. Assistant content arrived via separate notifications. owner_wire.rs:129–153 and provider_prompt_result_codec.rs:6–28. |
| _session/steering | R; referenced input ID in requested/confirmed command when present | One work receipt. owner_wire/owner_work_offers.rs:58–90 and crates/session-event-model/src/session_profile_codec.rs. |
| session/close | R; known target in command | Terminal ack/error. Owner lifecycle has separate close state. owner_wire/owner_session_open.rs and owner_wire.rs. |
| JSON-RPC error | R, code/data; only any IDs in data | One failure, interpreted by request's waiting task. provider_acp_error_mapping.rs and provider_prompt_result_codec.rs. |

## Codex app-server

**Read in source.** The raw relay forwards frames, including notifications or request methods unknown to the Router. The typed native reader first decodes text to JSON object in `crates/codex-native-integration/src/native_protocol_connection.rs:221–231`. Reverse ACP next validates the native envelope against the generation's loaded server schemas and projects a subset in `crates/codex-acp-adapter/src/native_prompt_execution.rs:151–265`. The catalog below enumerates all checked-in Codex 0.166.0 experimental server notification and request shapes, with schema line for the discriminant. A deployed backend supplies its own generation schema and must not be inferred from this catalog. The source anchors above are the first common JSON decoder and first reverse ACP schema gate for each row. An envelope ID on every server request is implicit in the table. A path in brackets is an array element field; wire spelling is preserved. Resource IDs unrelated to session correlation are included when directly declared in the payload.

| Native notification | IDs in params | Shape (inferred from per-method fields) | Schema line |
|---|---|---|---|
| error | threadId, turnId | One-off event or control fact | 6570 |
| thread/started | thread.forkedFromId, thread.id, thread.parentThreadId, thread.projectId, thread.sessionId | Whole lifecycle snapshot and one-off edge | 6590 |
| thread/status/changed | threadId | Whole reported state or named value | 6610 |
| thread/readState/changed | threadId | Whole reported state or named value | 6630 |
| thread/archived | threadId | One-off event or control fact | 6650 |
| thread/deleted | threadId | One-off event or control fact | 6670 |
| thread/unarchived | threadId | One-off event or control fact | 6690 |
| thread/closed | threadId | One-off event or control fact | 6710 |
| thread/reverted | threadId | One-off event or control fact | 6730 |
| skills/changed | None directly declared | Whole reported state or named value | 6750 |
| thread/name/updated | threadId | Whole reported state or named value | 6770 |
| thread/attachment/updated | attachmentId, threadId | Whole reported state or named value | 6790 |
| thread/goal/updated | goal.threadId, threadId, turnId | Whole reported state or named value | 6810 |
| thread/prediction/updated | sourceTurnId, threadId | Whole reported state or named value | 6830 |
| thread/goal/cleared | threadId | One-off event or control fact | 6850 |
| thread/queue/changed | threadId | Whole reported state or named value | 6870 |
| project/changed | projectId | Whole reported state or named value | 6890 |
| thread/project/updated | projectId, threadId | Whole reported state or named value | 6910 |
| thread/environment/connected | environmentId, threadId | One-off event or control fact | 6930 |
| thread/environment/disconnected | environmentId, threadId | One-off event or control fact | 6950 |
| thread/settings/updated | threadId | Whole reported state or named value | 6970 |
| thread/tokenUsage/updated | threadId, turnId | Whole reported state or named value | 6990 |
| turn/started | threadId, turn.id, turn.rootTurnId | Whole lifecycle snapshot and one-off edge | 7010 |
| hook/started | threadId, turnId | One-off event or control fact | 7030 |
| turn/completed | threadId, turn.id, turn.rootTurnId | Whole lifecycle snapshot and one-off edge | 7050 |
| hook/completed | threadId, turnId | One-off event or control fact | 7070 |
| turn/diff/updated | threadId, turnId | Whole reported state or named value | 7090 |
| turn/plan/updated | threadId, turnId | Whole reported state or named value | 7110 |
| item/started | item.clientId, item.id, item.pluginId, item.processId, item.receiverThreadIds, item.senderThreadId, item.agentThreadId, item.generationId, item.fileId, threadId, turnId | Whole lifecycle snapshot and one-off edge | 7130 |
| item/autoApprovalReview/started | reviewId, targetItemId, threadId, turnId | One-off event or control fact | 7150 |
| item/autoApprovalReview/completed | reviewId, targetItemId, threadId, turnId | One-off event or control fact | 7170 |
| autoApprovalReview/strictReviewRequired | threadId, turnId | One-off event or control fact | 7190 |
| item/completed | item.clientId, item.id, item.pluginId, item.processId, item.receiverThreadIds, item.senderThreadId, item.agentThreadId, item.generationId, item.fileId, threadId, turnId | Whole lifecycle snapshot and one-off edge | 7210 |
| item/agentMessage/delta | itemId, threadId, turnId | Piece (append/add) | 7230 |
| item/plan/delta | itemId, threadId, turnId | Piece (append/add) | 7251 |
| command/exec/outputDelta | processId | Piece (append/add) | 7272 |
| process/outputDelta | None directly declared | Piece (append/add) | 7293 |
| process/exited | None directly declared | One-off event or control fact | 7314 |
| item/commandExecution/outputDelta | itemId, threadId, turnId | Piece (append/add) | 7334 |
| item/commandExecution/terminalInteraction | itemId, processId, threadId, turnId | One-off event or control fact | 7354 |
| item/fileChange/outputDelta | itemId, threadId, turnId | Piece (append/add) | 7375 |
| item/fileChange/patchUpdated | itemId, threadId, turnId | Whole current patch as reported | 7395 |
| serverRequest/resolved | requestId, threadId | One-off request resolution | 7415 |
| item/mcpToolCall/progress | itemId, threadId, turnId | One-off progress message | 7435 |
| mcpServer/oauthLogin/completed | loginId, threadId | One-off event or control fact | 7455 |
| mcpServer/startupStatus/updated | threadId | Whole reported state or named value | 7475 |
| mcpServer/event/stream/notification | subscriptionId | One-off event or control fact | 7495 |
| account/updated | None directly declared | Whole reported state or named value | 7515 |
| account/gatewayOAuth/changed | providerId | Whole reported state or named value | 7535 |
| account/rateLimits/updated | None directly declared | Whole reported state or named value | 7555 |
| app/list/updated | None directly declared | Whole reported state or named value | 7575 |
| remoteControl/status/changed | environmentId, installationId | Whole reported state or named value | 7595 |
| externalAgentConfig/import/progress | importId | One-off event or control fact | 7615 |
| externalAgentConfig/import/completed | importId | One-off event or control fact | 7635 |
| fs/changed | watchId | Whole reported state or named value | 7655 |
| item/reasoning/summaryTextDelta | itemId, summaryIndex, threadId, turnId | Piece (append/add) | 7675 |
| item/reasoning/summaryPartAdded | itemId, summaryIndex, threadId, turnId | Piece (append/add) | 7695 |
| item/reasoning/textDelta | contentIndex, itemId, threadId, turnId | Piece (append/add) | 7715 |
| thread/compacted | threadId, turnId | One-off event or control fact | 7736 |
| model/rerouted | threadId, turnId | One-off event or control fact | 7756 |
| model/verification | threadId, turnId | One-off event or control fact | 7776 |
| modelProvider/authRecoveryStarted | threadId, turnId | One-off event or control fact | 7796 |
| modelProvider/authRecoveryCompleted | threadId, turnId | One-off event or control fact | 7816 |
| turn/moderationMetadata | threadId, turnId | One-off event or control fact | 7836 |
| model/safetyBuffering/updated | threadId, turnId | Whole reported state or named value | 7856 |
| warning | threadId | One-off event or control fact | 7876 |
| guardianWarning | threadId | One-off event or control fact | 7896 |
| deprecationNotice | None directly declared | One-off event or control fact | 7916 |
| configWarning | None directly declared | One-off event or control fact | 7936 |
| fuzzyFileSearch/sessionUpdated | sessionId | One-off event or control fact | 7956 |
| fuzzyFileSearch/sessionCompleted | sessionId | One-off event or control fact | 7976 |
| thread/realtime/started | realtimeSessionId, threadId | One-off event or control fact | 7996 |
| thread/realtime/itemAdded | threadId | One-off event or control fact | 8016 |
| thread/realtime/item/started | item.id, item.realtimeSessionId, threadId | One-off event or control fact | 8036 |
| thread/realtime/item/transcript/delta | itemId, threadId | Piece (append/add) | 8056 |
| thread/realtime/item/completed | item.id, item.realtimeSessionId, threadId | One-off event or control fact | 8076 |
| thread/realtime/transcript/delta | threadId | Piece (append/add) | 8096 |
| thread/realtime/transcript/done | threadId | One-off event or control fact | 8116 |
| thread/realtime/outputAudio/delta | threadId | Piece (append/add) | 8136 |
| thread/realtime/sdp | threadId | One-off event or control fact | 8156 |
| thread/realtime/error | threadId | One-off event or control fact | 8176 |
| thread/realtime/closed | threadId | One-off event or control fact | 8196 |
| windows/worldWritableWarning | None directly declared | One-off event or control fact | 8217 |
| windowsSandbox/setupCompleted | None directly declared | One-off event or control fact | 8237 |
| account/login/completed | loginId | One-off event or control fact | 8257 |

| Native server request | IDs in params | Shape (inferred from per-method fields) | Schema line |
|---|---|---|---|
| item/commandExecution/requestApproval | approvalId, environmentId, itemId, threadId, turnId | One-off callback/request | 8295 |
| item/fileChange/requestApproval | itemId, threadId, turnId | One-off callback/request | 8320 |
| item/tool/requestUserInput | itemId, threadId, turnId | One-off callback/request | 8345 |
| mcpServer/elicitation/request | threadId, turnId, elicitationId | One-off callback/request | 8370 |
| item/permissions/requestApproval | environmentId, itemId, threadId, turnId | One-off callback/request | 8395 |
| item/tool/call | callId, threadId, turnId | One-off callback/request | 8420 |
| account/chatgptAuthTokens/refresh | previousAccountId | One-off callback/request | 8444 |
| attestation/generate | None directly declared | One-off callback/request | 8469 |
| currentTime/read | threadId | One-off callback/request | 8494 |
| applyPatchApproval | callId, conversationId | One-off callback/request | 8519 |
| execCommandApproval | approvalId, callId, conversationId | One-off callback/request | 8544 |

**Read in source.** The ThreadItem union below is nested under item/started and item/completed, and can also occur in returned turns/threads. Every member has an item id; the enclosing notification supplies threadId and turnId. A ThreadItem payload is a whole item at that edge, even when earlier notifications carried deltas. Item type recognition and projection are separate.

| ThreadItem.type | Payload identity beyond id | Reverse ACP consumer at pin | Schema line |
|---|---|---|---|
| userMessage | clientId | No active-prompt item projection found | 26587 |
| hookPrompt | — | No active-prompt item projection found | 26614 |
| agentMessage | — | Completed final-answer candidate; text deltas are separate | 26681 |
| functionCallOutput | — | No active-prompt item projection found | 26714 |
| plan | — | Completed plan candidate; turn/plan/updated is a separate snapshot | 26740 |
| reasoning | — | No active-prompt item projection found | 26775 |
| commandExecution | pluginId, processId | Project announcement/completion into ACP tool call/patch | 26871 |
| fileChange | — | Project announcement/completion into ACP tool call/patch | 26904 |
| mcpToolCall | pluginId | No active-prompt item projection found | 27004 |
| dynamicToolCall | — | No active-prompt item projection found | 27064 |
| collabAgentToolCall | receiverThreadIds, senderThreadId | No active-prompt item projection found | 27147 |
| subAgentActivity | agentThreadId | No active-prompt item projection found | 27199 |
| webSearch | — | No active-prompt item projection found | 27244 |
| imageView | — | No active-prompt item projection found | 27268 |
| sleep | — | No active-prompt item projection found | 27295 |
| imageGeneration | generationId, fileId | No active-prompt item projection found | 27395 |
| enteredReviewMode | — | No active-prompt item projection found | 27419 |
| exitedReviewMode | — | No active-prompt item projection found | 27443 |
| contextCompaction | — | No active-prompt item projection found | 27464 |

**Read in source.** Native response envelopes are correlated by request id in `crates/codex-native-integration/src/native_protocol_connection.rs:127–181`. The typed path describes method/response pairs in `crates/codex-native-integration/src/native_payload_schemas.rs:27–85`. Content-bearing thread/read, thread/resume, thread/start and thread/fork return whole thread/config snapshots at the requested view, not live deltas. thread/turns/list and thread/items/list return whole pages. turn/start and turn/steer return accepted turn identity/evidence. Model and loaded-thread discovery return catalog snapshots; queue list/add and rename/interrupt reply to their targeted operation. The reverse ACP history projector consumes thread/turn/item views through `crates/codex-acp-adapter/src/history_projection.rs:5–85`. The raw channel may carry any other native response without this local classification.

# 2. Wire IDs and Router IDs

| Identity | Claude/Cursor ACP | Codex app-server |
|---|---|---|
| Session / thread | **Read in source.** Provider creates/returns sessionId for new, the Router routes by it and keeps it on load/resume. Owner scope adds service and endpoint. owner_wire/owner_session_open.rs:65–103,145–248; crates/collaboration-protocol/src/endpoint_identity.rs:94–110. | **Read in source.** Native thread.id is the session identity. Native notifications use threadId or thread.id; adapter validates exact binding and uses it as ACP sessionId. crates/codex-acp-adapter/src/session_creation.rs:339–448 and assistant_text_projection.rs:30–45. |
| Turn | **Read in source.** No standard ACP turn field. Router UUIDv7 minted at handover, kept across matching output/callbacks and exact steer. Replayed user/agent boundaries synthesize fresh IDs each replay. crates/codex-router-host/src/external_provider_supervisor/provider_owner_prompt.rs:245–270 and owner_wire/owner_session_stream.rs:427–465; owner_session_replay.rs:59–79. | **Read in source.** Native turn.id / turnId, minted upstream, subsequently reused by lifecycle, outputs and exact steer. Adapter filters by exact thread+turn. crates/codex-native-integration/src/native_input_submission.rs:34–67 and crates/codex-acp-adapter/src/native_prompt_execution.rs:170–176,187–252. |
| Input and operation | **Read in source.** Router gets or generates OperationId and InputId. Input may be supplied or generated. A notice intentionally derives both from its attempt. Different inputs can share a turn. Standard updates lack both; they are connected by current-turn context and the admitted work. crates/codex-router-host/src/provider_session_command_port.rs:321–360, external_provider_supervisor/provider_prompt_contents.rs:72–86 and provider_notice_delivery.rs:138–149 under the supervisor. | **Read in source.** Router native input may include clientUserMessageId, and a resulting native user item can report clientId while keeping its own item.id. They need not match. Native output children do not generally echo Router operation ID. crates/codex-native-integration/src/native_input_submission.rs:20–30; crates/collaboration-runtime/src/native_user_receipts.rs:128–166. |
| Item and message | **Read in source.** Provider optional messageId is used as projected itemId when nonempty. Otherwise UUIDv7 each time a new text item opens. Contiguity, kind and message-ID equality govern reuse inside an active text item. Changing kind or nontext closes it. Plan keeps one synthesized ID until finish/reset. One-shot settings/unknown items get UUIDv7. provider_item_projection.rs:287–346,425–505. | **Read in source.** Native item.id spans start/updates/completion, while deltas carry itemId. Reverse assistant text projection drops native itemId, while tool projection uses native item.id as ACP toolCallId. crates/codex-acp-adapter/src/assistant_text_projection.rs:24–50 and tool_progress_projection.rs:83–98. |
| Tool call and callback | **Read in source.** Provider toolCallId binds announcement, patch and permission request. Router checks that identity against expected owner incarnation/generation/turn. The provider's JSON-RPC callback ID is independent. Same peer ID+method is suppressed while outstanding; reuse across methods or null can get a Router SDK-only UUID. Original callback ID is restored in outgoing response. provider_callback_claims.rs:25–85,91–137 and owner_callback_routing.rs:26–55,79–116. | **Read in source.** Native server requests have outer IDs and some have approvalId, itemId or callId as separately shown above. serverRequest/resolved carries the request identity in params. The native prompt consumer returns a refusal for the exact request where supported. crates/codex-acp-adapter/src/native_prompt_execution.rs:177–204. |
| Router-sent request and response | **Read in source.** SDK correlates request/answer to the same JSON-RPC id. It is an exchange identity, separate from OperationId and from provider callback IDs. owner_wire.rs:129–153 and agent_session_client/provider_connection_task.rs:204–209,320–335. | **Read in source.** Native typed connection allocates sequential agent-collaboration-N IDs per connection and requires the same ID on reply. Raw relays preserve the caller's IDs. crates/codex-native-integration/src/native_protocol_connection.rs:127–181 and crates/collaboration-runtime/src/native_channel_relay.rs:19–46. |

**Inferred.** ACP's projected item ID does not establish a stable agent item identity across replay and live transport when there was no vendor message ID, or when one explicit ID reappears after a kind boundary. Native IDs are stable correlation keys within the protocol observations above. This reading does not establish persistence or uniqueness across every backend/run for either family.

# 3. Where the events pass

| Path | Earliest shared point and split |
|---|---|
| External ACP stdio for Claude/Cursor | **Read in source.** One per-connection line tap at the FramedRead mapping, after LinesCodec succeeds and before ProviderCallbackClaims mutates/drops anything. That function sees original successful lines, not one typed event per line (batch possible). ProviderTransportDiagnostics records bounded classifications. At decoded level there is no shared owner callback: SDK dispatch branches to approval/questions/plan/todo/auth, load replay, live stream, or the correlated waiting task. Some callbacks feed a separate owner ingress or settle without any owner item. agent_session_client/provider_connection_task.rs:172–209,290–322; owner_restore_updates.rs:62–125; crates/codex-router-host/src/session_owner_ingress.rs:40–150. |
| Codex raw WebSocket | **Read in source.** Backend-to-frontend branch of relay_native_channels checks size and forwards frames without JSON decoding. Native backend retirement cancels the carrier. To capture verbatim frame text in this route, the relay read branch is a distinct ingress. crates/collaboration-runtime/src/native_channel_relay.rs:12–59. |
| Codex direct typed commands and reverse ACP | **Read in source.** NativeProtocolConnection::read_message is the shared JSON parser for instances of this type, not a global bus. request buffers method-bearing interleaves until matching result/error. Reverse prompt next_event drains that queue/socket then validates and projects; setup and command readers consume replies directly. crates/codex-native-integration/src/native_protocol_connection.rs:127–181,199–251; crates/codex-acp-adapter/src/native_prompt_execution.rs:151–265. |
| Codex observation and backend status probe | **Read in source.** Observation opens a separate attachment and uses the typed connection before its own per-call collection. Status probe has a separate WebSocket JSON reader with different limits. crates/collaboration-client/src/observation_session.rs:151–251,273–371; crates/codex-native-integration/src/native_protocol_observation.rs:135–177. |
| Standalone Codex | **Not found.** No Router app-server event stream for a standalone terminal merely using the Router proxy. The routes above require a socket connection to a backend. This scope did not read provider transcripts, local state or model HTTP traffic. |

**Inferred.** To preserve original frame bytes, an append at the ACP owner stream or reverse ACP projection is already too late. A pre-rewrite line/relay tap preserves more evidence but has not resolved the owner scope and can see interleaved response, callback, batch and connection frames. This is a finding about current seams, not a proposed storage design.

# 4. What the Router adds

| Router fact | Producer and outlet |
|---|---|
| Sender, policy and approver | **Read in source.** Collaboration routes use admission context and saved actors, not vendor updates. Provider delivery reads requested_by/approver, and owner work includes principal/input/operation. crates/codex-router-host/src/provider_acp_delivery_route.rs:360–399, external_provider_supervisor/provider_owner_prompt.rs:235–270 and provider_session_command_port.rs:321–360. |
| Admitted work and local turn | **Read in source.** Host makes or preserves OperationId/InputId, allocates TurnId where appropriate, and puts ownership/authorization into the owner target. Prompt responses are tied back to the owner and current turn; state can be computed from reducer events even when the agent sends no state frame. crates/codex-router-host/src/external_provider_supervisor/provider_owner_prompt.rs:245–270; crates/acp-client-runtime/src/owner_wire/owner_session_stream.rs:106–121,395–465. |
| Owner incarnation, connection epoch, run and generation | **Read in source.** Host registry and lifecycle machine scope the transport. The stream buffer wraps events in owner/run/turn and the owner accepts matching fences. Native reverse ACP separately knows native generation and thread claim. crates/codex-router-host/src/session_owner_registry.rs:296–324; crates/switchboard-harness-contracts/src/harness_identity.rs:10–73,120–125; crates/acp-client-runtime/src/owner_wire/owner_session_stream.rs:78–121; crates/collaboration-protocol/src/backend_generation.rs:24–30. |
| Approval, question, refused interaction | **Read in source.** ACP callback handler adds recipient/approver and operation/turn context, acquires an interaction and observes a local outcome or refusal before returning a mapped provider response. The source callback wasn't itself a decision. Cursor question, plan and generic form have separate handlers. Codex reverse native callback can generate a refusal, matching the thread/turn with a standalone elicitation exception. crates/acp-client-runtime/src/agent_session_client/provider_connection_task.rs:208–288 and external_approval_dispatch.rs:50–105 under agent_session_client; crates/codex-acp-adapter/src/native_prompt_execution.rs:177–204. |
| State, settings, capabilities, notices and replay | **Read in source.** Owner reducer maintains state, builds setting observations from typed responses/current settings and publishes projected changes, local turns, replay turn boundaries, or output overflow. Auth is connection-wide fan-out. Hub adds sequence and observed activity time on publish. crates/provider-session-machines/src/session_owner/owner_reducer/publication_projection.rs:75–120,171–282; crates/acp-client-runtime/src/owner_session_replay.rs:59–115 and agent_session_client/provider_auth_status_update.rs:44–69; crates/switchboard-session-events/src/provider_session_event_hub.rs:283–330. |
| Native-to-ACP normalization / enrichment | **Read in source.** Native plan gets neutral priority, native file output is rendered into path/diff text, assistant delta becomes an ACP text chunk, a terminal receipt attaches selected final reply and reads thread model/effort. Native observation reports attachment target/generation outside each event. crates/codex-acp-adapter/src/tool_progress_projection.rs:27–98, assistant_text_projection.rs:41–50, native_prompt_execution.rs:250–291; crates/collaboration-client/src/observation_session.rs:325–371. |

# 5. Sizes and rates from repository fixtures

**Read in source, statically measured.** Inputs below are checked-in test frames and baseline output, not live measurements. Unit is UTF-8 bytes of the full JSON line or WebSocket text payload, excluding line delimiters and transport header. For saved ACP traces, unwrapped each JSONL record's embedded source and read its textual expected.stdout without reserializing. Matched response IDs to request methods using row stdin/input. Included only JSON-RPC 2.0 output objects. The cursor and embedded worksets are fixture scenarios, not random samples. Eleven embedded cases have hash/size objects instead of stored stdout text and cannot be counted as observed frames. Altogether 162 textual embedded cases, 11 Cursor cases and seven scripted cases were inspected; categories with zero emitted samples are unmeasured.

**Measured files.**

- `verification/fixtures/baselines/embedded-acp.jsonl` (textual expected.stdout for 162 of 173 rows), `cursor.jsonl` and `scripted.jsonl` in the same directory.
- `verification/fixtures/baselines/ordered-turn.jsonl:1–3` (stdout digest and total bytes only, no per-frame observations); `verification/fixtures/provider-streamed-items-agent.ts:5–38`, `provider-output-limit-agent.ts:5–11` and `provider-failed-turn-agent.ts:43–55` under the same fixtures directory.
- `verification/fixtures/acp-exchange.ts:34–39`, `verification/fixtures/acp-stdio.ts:72–80`, `verification/evidence-json.ts:9–27` define the space-preserving fixture serialization used for reconstructed ACP examples.
- `crates/codex-acp-adapter/tests/integration/native_prompt_execution.rs:232–246,299–334` provides canned native sends reconstructed using compact JSON from the literal and source-selected text.

| Embedded ACP agent output | n | Min | Median | Max |
|---|---:|---:|---:|---:|
| agent_message_chunk | 34 | 188 | 197.5 | 383 |
| agent_thought_chunk | 3 | 191 | 200 | 200 |
| user_message_chunk | 4 | 192 | 194 | 196 |
| tool_call | 15 | 212 | 222 | 228 |
| tool_call_update | 11 | 213 | 233 | 274 |
| plan | 1 | 212 | 212 | 212 |
| available_commands_update | 3 | 173 | 303 | 303 |
| config_option_update | 5 | 164 | 165 | 536 |
| current_mode_update | 5 | 166 | 166 | 171 |
| session_info_update | 3 | 170 | 172 | 172 |
| usage_update | 3 | 159 | 258 | 258 |
| session/request_permission | 17 | 235 | 293 | 389 |
| cursor/ask_question | 3 | 202 | 236 | 421 |
| cursor/create_plan | 4 | 241 | 258 | 283 |
| cursor/update_todos (combined request/notification) | 4 | 196 | 200 | 202 |
| elicitation/create | 5 | 189 | 240 | 623 |
| _auth/status_update | 3 | 118 | 118 | 209 |
| _session/state | 1 | 107 | 107 | 107 |
| $/cancel_request | 2 | 77 | 77 | 77 |
| Initialize result | 134 | 105 | 158.5 | 273 |
| Authenticate result | 1 | 55 | 55 | 55 |
| New result | 105 | 61 | 71 | 588 |
| Load result | 17 | 41 | 41 | 191 |
| Resume result | 7 | 41 | 41 | 41 |
| Close result | 9 | 41 | 41 | 41 |
| List result | 4 | 142 | 142 | 142 |
| Set mode result | 2 | 41 | 45.5 | 50 |
| Set config result | 13 | 69 | 397 | 585 |
| Steering result | 9 | 62 | 68 | 97 |
| Prompt result | 90 | 65 | 65 | 70 |

**Read in source, statically measured.** Cursor settings baseline emitted 11 initialize results at 208 bytes each; nine session/new results 1,044–1,442 bytes (median 1,240); one load result 1,208; eight config results 1,171–1,408 (median 1,205.5); one config update 1,312; four config errors at 116. Largest exact saved line in the measured baselines was 1,442 bytes, Cursor's ambiguous session/new result. Scripted JSON-RPC samples include initialize 61 and 70, permission 68, prompt error 104 bytes.

**Read in source, reconstructed.** The streamed-items canned reply is two text chunks of 188 and 189 bytes (Hello and world), then its separate thought frame is 191. Its tool announcement and update are 220 and 213. Largest per-frame example reconstructed among these inputs is 1,048,760 bytes from the ACP output-limit fixture's 1,048,577-character ASCII chunk. The ordered-turn cancel baseline's 1,049,579 bytes is the *whole stdout*, not a frame. Native literal examples yield 131 bytes for the early agentMessage delta, 139 for a plan completion, and 1,048,734 for the pressure agentMessage completion reconstructed from the Oversized case. A further literal-only scan found six delta frames (127–165 bytes, median 136.5), two item/completed plan frames (139, 147), three turn/completed frames (101, 104, 104), and two synthetic unknown callback frames (107 and 119). These counts are source occurrences, not parallel-run or live frequencies. Files with hits: native_prompt_execution.rs, native_prompt_terminal.rs, prompt_detach.rs and cancellation_reload.rs, all under crates/codex-acp-adapter/tests/integration/. The scan considered complete single-line literal JSON payloads in send expressions. Native schema rows without samples remain unmeasured.

**Inferred.** Among textual embedded cases with any assistant chunk, counting by case plus session yields 24 with one and five with two (34 chunks, 29 pairs). This is a reply-size proxy only; multiple turns in a case can share a session. One isolated streamed-items response is known to contain two chunks from its code. No representative live chunks-per-reply distribution, frame rate, burst timing or bytes/sec can be drawn from these fixtures. Hash-only total stdout and untimed JSON lines do not give time or exact chunk boundaries.

# 6. Arrival to publication and text copies

1. **Read in source.** External ACP line allocated by LinesCodec; before SDK, callback claim inspection parses the entire line to a JSON Value (allocates text), then normally passes original String. Only a changed callback/batch is serialized again. SDK decodes the envelope, separating typed request, response and notification routes. `crates/acp-client-runtime/src/agent_session_client/provider_connection_task.rs:172–209,290–322`, `crates/acp-client-runtime/src/provider_callback_claims.rs:25–42`.
2. **Read in source.** Session update first takes a borrowed raw update and checks label, then clones the full params Value into typed SessionNotification. For assistant text, the live path clones just the current text chunk for turn output separately from the item path. Retained tool items and local current-turn ownership determine eligible updates. Replay has a separate typed params clone and settings projection. `crates/acp-client-runtime/src/owner_wire/owner_session_stream.rs:469–539`, `crates/acp-client-runtime/src/owner_session_replay.rs:29–85`.
3. **Read in source.** First item copies the typed string into retained text and clones the item to publish ItemStarted. A continuation copies the chunk into retained text with push_str and clones the **entire cumulative item** to emit ItemUpdated. Completion moves its ID only. The independent turn-output path copies the same chunk into its accumulated bounded String. A tool announcement clones title and retained item; patch clones title if supplied and full updated item; plan formats/joins entries and clones replacement snapshot. `crates/acp-client-runtime/src/provider_item_projection.rs:287–348,355–459`, `crates/acp-client-runtime/src/owner_wire/owner_session_stream.rs:174–191,435–465`.
4. **Read in source.** ProjectionBuffer takes the event by value and flush moves it into OwnerEvent::Stream with run/turn before publishing. Owner reducer can discard stale events and publish normalized sequences. Hub assigns sequence, deep-clones HubEvent into latest retained item or history and clones it again for broadcast. The retained latest snapshot replaces the old one. Subscriber fan-out is via the broadcast API; exact internal allocations beyond these source-visible copies were not measured. `crates/acp-client-runtime/src/owner_wire/owner_session_stream.rs:46–70,106–127`, `crates/provider-session-machines/src/session_owner/owner_reducer/publication_projection.rs:171–279`, `crates/switchboard-session-events/src/provider_session_event_hub.rs:283–330`.
5. **Read in source.** Raw Codex relay moves the WebSocket message through after size check. Native typed reader allocates parsed JSON text; it buffers method-bearing frames by move, then clones result/error when handing back a response. Reverse ACP extracts a borrowed native delta, copies it into a new ACP JSON value and validates that value before later encoding, instead of keeping the entire native message as an ACP item. Tool projection additionally includes copied native item data as rawOutput. Final reply retains selected text from completion subject to a bound. Native observation serializes to a temporary byte vector for accounting, copies JSON if also streaming it, and moves original parsed Value into the result. `crates/collaboration-runtime/src/native_channel_relay.rs:34–46`, `crates/codex-native-integration/src/native_protocol_connection.rs:156–181,221–231`, `crates/codex-acp-adapter/src/assistant_text_projection.rs:41–50`, `crates/codex-acp-adapter/src/tool_progress_projection.rs:45–98`, `crates/codex-acp-adapter/src/final_reply_selection.rs:30–95`, `crates/collaboration-client/src/observation_session.rs:342–361`.

**Inferred.** ACP's per-chunk cumulative clone cost grows with cumulative item size and repeats again in the hub snapshot copies. Publishing projected items does not preserve inbound boundaries or unknown fields of the original message. Native reverse ACP is also a loss of original identity and unprojected fields despite retaining selected whole items in tool rawOutput.

# 7. Dropped, cut or rewritten

| Condition | Observed handling |
|---|---|
| ACP line over 64 MiB, read error or EOF | **Read in source.** LinesCodec limit, observed error/limit and cancellation token. EOF synthetic input error. This transport bound is distinct from item/turn text. crates/acp-client-runtime/src/agent_session_client.rs:61; agent_session_client/provider_connection_task.rs:172–202 under the same src directory. |
| ACP duplicate/reused request | **Read in source.** Same active peer ID and method dropped, including entries in a batch. Null or ID conflict across active methods gets a new SDK-side ID and outgoing response is rewritten back. Malformed preparse is passed through to SDK. crates/acp-client-runtime/src/provider_callback_claims.rs:25–85,91–137. |
| ACP missing route, unsupported request or refusal | **Read in source.** Unknown per-session route and unimplemented requests answer Method Not Found; permission with invalid turn/session scope is cancelled. Cursor/generic interactions may refuse or resolve in their own port. An unknown notification may fall through and has no stream item. crates/acp-client-runtime/src/agent_session_client/provider_request_fallback.rs:16–36,49–65; provider_connection_task.rs:208–288 under the same subdirectory. |
| ACP unknown/malformed kinds | **Read in source.** Unknown label can make Unknown item with optional text, safe ASCII lowercase/underscore label of at most 32 bytes or unrecognized. Malformed known typed update is silently skipped in live projection except selected unknown informational tool kind/status or plan status, which produce a placeholder. Replay warns/skips malformed known typed updates. Malformed auth status consumed without fanout. crates/acp-client-runtime/src/owner_wire/owner_session_stream.rs:483–513; provider_update_kind.rs:22–86; owner_session_replay.rs:33–58; agent_session_client/provider_auth_status_update.rs:44–55. |
| ACP output exceeds 1 MiB | **Read in source.** Per-text-item append/first chunk beyond 1,048,576 bytes is refused as an item write, without partial prefix for that append. Unknown/one-shot text uses the same bound. The live caller ignores item OutputLimit (only SinkClosed propagated), while independent current-turn assistant capture cuts at a UTF-8 character boundary, reports overflow once and emits owner OutputLimit. Replay treats projection errors as replay failures. crates/acp-client-runtime/src/provider_item_projection.rs:287–330,465–505; owner_wire/owner_session_stream.rs:174–191,448–464,534–539; owner_session_replay.rs:83–102. |
| ACP unrelated tool patch, stale generation, nontext | **Read in source.** Tool routing checks exact ownership or retained item before accepting continuation. Nontext closes the text item and contributes no projected text. Retired claimant or wrong target can lose its projection. Hub resets history on projection rejection and retains only latest item snapshot plus completion, so historical intermediate updates are not retained in attach snapshot. crates/acp-client-runtime/src/owner_callback_routing.rs:79–116; owner_wire/owner_session_stream.rs:514–539; provider_item_projection.rs:287–295; crates/switchboard-session-events/src/provider_session_event_hub.rs:300–330. |
| Native oversize, invalid JSON/shape or uncorrelated response | **Read in source.** Raw relay caps 64 MiB and terminates on retired/closed carrier. Typed native connection rejects malformed/nonobject JSON, enforces matching reply ID and caps interleaved method frames at 1,024 or 64 MiB pending during request. Reverse prompt discards/fails generation on server schema failure. crates/collaboration-runtime/src/native_channel_relay.rs:8–59,73–93; crates/codex-native-integration/src/native_protocol_connection.rs:11,156–181,199–251; crates/codex-acp-adapter/src/native_prompt_execution.rs:151–170. |
| Native unmatched or unsupported-to-project event | **Read in source.** Reverse ACP selects exact thread/turn, maps supported assistant/tool/plan events, uses completed item for final metadata and settles matching terminal. Other notifications do not become ACP stream updates. Known interaction requests can be refused, and unsupported callback surface can return NativeCallback to its own owner. Agent native whole text above the control bound gives unavailable final reply. crates/codex-acp-adapter/src/native_prompt_execution.rs:171–252; assistant_text_projection.rs:24–50; tool_progress_projection.rs:15–25,45–88; final_reply_selection.rs:30–95. |
| Native observation budget | **Read in source.** Event limit/byte limit/deadline/cancel can end collection, with no replay continuation. A next message that would exceed bytes has been read but is not included. crates/collaboration-client/src/observation_session.rs:315–371,393–395. |

# Not found

- **Not found.** Single universal decoded publish hook before any consumer. Followed `FramedRead`, `HandleDispatchFrom<Agent>`, `SessionMessage`, `next_message` and `relay_native_channels` at the pin. Found per-connection transport ingress plus independent callback, waiter, owner, observation and relay routes.
- **Not found.** Host implementation for schema-marked unstable plan_update/plan_removed, ACP filesystem/terminal/MCP extension callbacks, or Claude _session/goal. Compared checked-in schema discriminants to `is_known_update_kind` and searched methods and handler chain under `crates/acp-client-runtime/src`. Standard schema presence and generated validator support do not make a callback locally implemented.
- **Not found.** Exact version-dependent, live native event inventory and rates. Searched `verification/fixtures`, `verification/observations`, `verification/schemas` and pinned tests for checked-in frame samples. Schema rows without sampled frames describe permitted shape only. No live measurement or build was performed. Session transcripts and home runtime state are outside the fixture sources.

---

**Lead's check, 26 November 10:28 EST.** A helper's reading at main `e4708e909`; copied here with one wording change (line 59, "result paths"). I opened three decisive places myself at that commit and they are as reported: the one per-connection line tap before the callback claims step (`acp-client-runtime/src/agent_session_client/provider_connection_task.rs` 173–192), the whole text item cloned on every piece (`provider_item_projection.rs` 304–316), and the Codex relay forwarding frames without decoding (`collaboration-runtime/src/native_channel_relay.rs` 12–55). The rest of the tables are the helper's reading and are not re-checked by me.
