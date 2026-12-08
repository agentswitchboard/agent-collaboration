# x4 — Compaction vs load replay vs the Router's own append-only log

Read-only survey, 2026-12-02.
- Router: `codex-router.design-m3-tui-sessions-stream` @ 62286940b (paths below are relative to that checkout unless absolute).
- Design evidence: `codex-router.design-central-and-mac` @ 4781acf8e, under `docs/initiatives/2026-11-central-and-mac/`.
- Claude ACP adapter: `@agentclientprotocol/claude-agent-acp` 0.81.0 dist (Router pins 0.81.0 in `verification/package.json:28`; debug hosts launch 0.81.2), read from the local pnpm global store `.../.pnpm/@agentclientprotocol+claude-agent-acp@0.81.0*/.../dist`. Claude Agent SDK 0.3.280 from the same store.
- ACP upstream checkout `~/code/opensource/agent-runtimes/agent-client-protocol` @ 69344e53 (2026-10-26).
- Codex upstream checkout `~/code/opensource/agent-runtimes/codex` @ ca21fe65d1 (2026-11-18) — NOT the Router's pinned 0.166.0.
- OpenCode vendored `agentswitchboard-tui/vendors/opencode` @ 521ceac (2026-11-18).

## Q1. Live compaction: what the Router sees; is anything withdrawn?

### Claude over ACP
- Router's initialize advertises only `auth` and `elicitation` (+ Cursor `_meta`) — no `session.compaction` (`crates/acp-client-runtime/src/agent_session_client/provider_initialize_request.rs:18-34`). The `compaction_update` / `compaction_summary_chunk` kinds are compile-gated, not handled (`verification/observations/mcp-control/inventory/acp-inventory.json:580-597`; `provider_update_kind.rs:5-20` known kinds exclude them).
- So the adapter uses the legacy `tool_call` presentation (`acp-agent.js:1886-1890`, `context-compaction.js:173-197,263-322`):
  - On SDK `status: compacting`: `tool_call` id = that status message uuid, title "Compact conversation", kind `think`, status `in_progress`, `_meta.contextCompaction {version:1}` (no trigger), `_meta.claudeCode.toolName "compact"`.
  - On `compact_boundary`: `tool_call_update` same id, `completed`, `_meta.contextCompaction {version:1, trigger: "manual"|"automatic", preTokens, postTokens?, durationMs?}`, `rawOutput` = same metadata (`acp-agent.js:2749-2766`, `context-compaction.js:349-360`), then a `usage_update` (`acp-agent.js:2767-2775`).
  - Legacy presentation never carries the summary text ("the legacy tool call never exposed it", `context-compaction.js:241-250`).
- Router projection: tool_call -> `ItemStarted` ToolCall{tool_kind "think", InProgress}, text = title; update -> `ItemUpdated` Completed (`provider_item_projection.rs:355-423`). `ClaudeAcpBehavior::observe` turns `_meta.contextCompaction` into a `ProviderCompactionHint` (trigger Manual/Automatic/Unlabelled; version != 1 or bad trigger = MalformedMetadata) (`crates/acp-provider-adapters/src/claude_behavior.rs:83-110`); projection stores it by tool id (`provider_item_projection.rs:118-122`).
- Only when the turn was a Router `Compact` turn (`PreparedPrompt::Compaction`, `agent_session_client.rs:187-188`; `session_event_model/src/provider_submission.rs:33-50`) and it ends `EndTurn` with a completed Manual/Unlabelled hint does the Router emit ONE more `ItemUpdated` re-labelling the same item id to tool_kind `contextCompaction` (`owner_wire/owner_session_stream.rs:502-510`; `provider_item_projection.rs:49-98`). Otherwise the turn's cause is `compactionUnconfirmed` (`owner_session_stream.rs:505-522`; error `provider_client_contract.rs:151-153`).
- Withdrawn? No. Nothing is deleted or retracted; promotion is an in-place `ItemUpdated` on the same id (test `provider_item_projection_node_tap_metadata_test.rs:338-360`, "Compaction promotion emits one Updated"). Later updates keep the `contextCompaction` kind (`provider_item_projection.rs:360-364,402-406`; test `provider_item_projection_node_tap_tool_test.rs:146-175`). The hub keeps only the latest snapshot per item id (`switchboard-session-events/src/provider_session_event_hub_inbox.rs:411-428`). Hints are cleared per turn but tool items are kept (`provider_item_projection.rs:334-340`; test `..._metadata_test.rs:272-292`).
- Codex app-server face: completed `contextCompaction` ToolCall becomes native `{"type":"contextCompaction","id"}` (`crates/collaboration-runtime/src/app_server_item_translation.rs:41-46`), progress suppressed (`app_server_event_forwarding.rs:273-277`).

### Cursor over ACP
- `CursorAcpBehavior::compact` returns `Unsupported` (`crates/acp-provider-adapters/src/cursor_behavior.rs:130-132`; test `cursor_behavior_test.rs:166`); `observe` never sets a hint (`cursor_behavior.rs:83`). Whatever Cursor emits for its own automatic compaction is projected generically. Code does not know what Cursor emits.

### Antigravity over ACP
- `compact` sends `/compact` as a prompt (`antigravity_behavior.rs:88-92`; test `antigravity_behavior_test.rs:15-25`), but `observe` never returns a hint (`antigravity_behavior.rs:73-76`). Derived from code, no test: a Router compact on Antigravity cannot be confirmed (`compact_confirmed` needs a hint) and would end with cause `compactionUnconfirmed`.
- Real run: "Actual compaction behavior and completion markers remain unobserved." (`evidence/2026-11-27-structure-inventory/e-antigravity-real-session.md:30`).

### Codex native
- Router is a relay/proxy for native Codex; native items are not projected into the provider hub (design evidence `projects/2026-11-sessions/evidence/2026-11-26-session-history-router-inventory.md:18`). Native compaction is selected by the provider name "OpenAI" in the profile (`crates/codex-native-integration/src/router_profile_projection.rs:33-34`; `debug_profile_projection.rs:112`). Codex emits its own `contextCompaction` ThreadItem (`crates/vendor-protocol/src/codex/generated/thread_item.rs:45`), which the Router does not see in the hub.

### OpenCode
- Not integrated in the Router (no `opencode` in `crates/`). Own events: durable `session.compaction.started {reason: auto|manual, inputID?}`, ephemeral `session.compaction.delta {text}`, durable `session.compaction.ended {reason, model, native, text, cost, tokens}`, durable `session.compaction.failed` (`vendors/opencode/packages/schema/src/session-event.ts:598-650`). The stored message is a `compaction` message with status running/completed/failed and `summary` (`packages/schema/src/session-message.ts:250-290`). Nothing is deleted from the message table.

## Q2. Later load: full history, summary + after, or nothing?

### ACP contract
- Schema: `ResumeSessionRequest` "Resumes an existing session without returning previous messages (unlike `session/load`)" (`protocol-schemas/acp-protocol/stable-schema.json`, `$defs.ResumeSessionRequest.description`). `LoadSessionRequest` says nothing about content.
- Docs: "The Agent MUST replay the entire conversation to the Client in the form of `session/update` notifications" and compactions "are replayed using the same update, chunk, and patch semantics as live delivery. The Client's `session.compaction` capability is required for replay" (`agent-client-protocol/docs/protocol/v1/session-setup.mdx:134-139`). "Entire conversation" is not defined relative to compaction.

### Claude over ACP — summary + what came after (+ a few preserved messages)
- `loadSession` reads `getSessionMessages(sessionId)` (no options) and replays it (`acp-agent.js:1006-1020`; `resumed-session.js:26-36`).
- SDK `getSessionMessages` "builds the conversation chain via parentUuid links" (`sdk.d.ts:823-834`); `includeSystemMessages` defaults false, so `compact_boundary` records are excluded (`sdk.d.ts:846-851`). Implementation `kD` walks back from the newest leaf by `parentUuid`, relinking only `preservedMessages`/`preservedSegment` (`sdk.mjs` offset ~1103530).
- Local transcripts (`~/.claude/projects`, CLI 2.1.328-2.1.333): 443 `compact_boundary` records in 62 files; 425 have `parentUuid: null` (all have `logicalParentUuid`); the 18 non-null ones carry `preservedMessages`/`preservedSegment`. Triggers: 417 auto, 26 manual.
- Probe (this survey, SDK 0.3.280 `getSessionMessages` on 8 compacted transcripts, counts only): every result started with the `isCompactSummary` user message at index 0; 268-1631 messages returned vs 2100-7617 user/assistant records in the file; only 1-4 returned messages came from before the last boundary (the preserved ones). So the load replay = latest summary + preserved few + everything after. Earlier compactions' segments are gone from the replay too.
- Adapter confirms intent: `isCompactSummaryMessage` = "the post-compaction user message Claude Code persists (and `getSessionMessages` returns) with the summary of the dropped history" (`context-compaction.js:75-82`); "the boundary's own system record comes back from getSessionMessages without its metadata, so the summary message is the one durable marker; other clients keep the transcript text" (`acp-agent.js:5117-5129`).
- For the Router (no `session.compaction`): no compaction tool item is replayed; the summary goes through `toAcpNotifications` as role user -> `user_message_chunk` (`acp-agent.js:5130-5158`, `7348`).
- Resume: no replay (`acp-agent.js:995-1005`).

### Cursor over ACP
- Code does not know. "No Cursor proof for distinct `session/resume`, fork, native/automatic compaction identity" (`projects/2026-11-sessions/evidence/2026-11-27-session-id-and-settings-across-load.md:14`).

### Antigravity over ACP
- Load replayed all 8 history items of an uncompacted session before the reply; resume replayed none (`e-antigravity-real-session.md:60-75`). Compacted-session replay: unobserved.

### Codex native
- Upstream (ca21fe65d1, not the pin): rebuilding thread turns from the rollout keeps earlier turns across compaction — `handle_compacted` only flags `saw_compaction`; turns are cleared/truncated only by rollback (`codex-rs/app-server-protocol/src/protocol/thread_history.rs:1541-1548,1567-1569`); `ContextCompacted` adds a `ContextCompaction` item (`:1367-1370`). Unconfirmed for 0.166.0.
- Router's reverse Codex ACP adapter replays only `agentMessage` and `userMessage`; other item types (incl. contextCompaction) are skipped (`crates/codex-acp-adapter/src/history_projection.rs:48-68`).

### OpenCode
- Full list stays: `SessionStore.messages` pages every row of `SessionMessageTable` by seq with no compaction bound (`vendors/opencode/packages/core/src/session/store.ts:107-141,195-197`). Only the model context read is bounded at the latest compaction (`history.ts:26-32,202-224`; `store.ts:201` `context` = `SessionHistory.load(db, id, "latest")`).

## Q3. What the Router does with a replay today
- Replay recognition/bounding: notifications that arrive before the `session/load` reply are queued on the restored route (`owner_wire/owner_session_open.rs:305-357`); after the reply, `prepare_replay` drains the queue with `try_recv` (`owner_session_replay.rs:15-101`, `owner_session_stream.rs:339-367`). Only Load replays; Resume does not (`owner_acp_opening_restore.rs:127-199`).
- Rebuild: fresh `ProviderItemProjection`; a user chunk after agent output starts a synthetic historical turn with fresh UUIDv7 turn id and fresh input id, ended with `StopReason::Unknown("replayed")` (`owner_session_replay.rs:63-125`). Compaction is never promoted during replay (promotion only happens on a live Compact terminal).
- Publication: `Activated{via: Load}` publishes `ReplayBoundary` then the replay events; Resume publishes `HistoryUnavailable` (`crates/provider-session-machines/src/session_owner/owner_reducer/publication_effects.rs:260-285`). Hub: `ReplayBoundary | HistoryUnavailable` -> `reset_owner_history(true)`: sends `ResyncRequired{replay_epoch+1}`, new broadcast channel, clears `events`, `items`, pending, settings, sequence back to 1 (`provider_session_event_hub_inbox.rs:366-368,433-455`). `begin_history_replay` does the same (`provider_session_event_hub.rs:357-396`). Also reset on Unloaded/Closed (`provider_session_event_hub.rs:331-353`).
- So yes: in-memory history is thrown away and refilled from the agent's replay.
- If our own append-only record were refilled from that replay for a compacted Claude session, it would lose: every item before the last compaction except the few preserved messages; all earlier compactions' segments; the compaction tool item itself (and its `contextCompaction` label, tokens, trigger); the Router-only facts (who sent an input, real turn ids/boundaries, approvals). It would gain: a user-message item holding the "This session is being continued..." summary text that was not a user input. Turn ids would all be new.

## Q4. Item ids across compaction and across load
- Across a live compaction: the compaction item keeps its id (toolCallId = SDK status uuid); promotion is an in-place update (tests cited in Q1, `provider_behavior_integration.rs:445-450` asserts id `compact-tool`). Other items are not touched.
- Across load (Router side): tool items use the agent's `toolCallId`; text items use the agent's `messageId` if present, else a fresh UUIDv7; plan, mode, config, usage, notices, unknown items always get fresh UUIDv7 (`provider_item_projection.rs:320-327,436-441,475-476,497-499`). Turn ids are always fresh (`owner_session_replay.rs:71`).
- Across load (Claude side): assistant `messageId` = Anthropic API message id both live ("replay-stable id", `acp-agent.js:1841-1845,3893-3897`) and on replay (`messageIdForGrouping`, `acp-agent.js:7132-7143`). User message ids on replay = SDK uuid; live user ids not checked. The compaction entity's replay id differs from the live id by design: "The entity is keyed by the summary message's uuid, which differs from the live id (the `compacting` status uuid)" (`acp-agent.js:5124-5126`) — and for the Router it is not replayed at all.
- Codex upstream rebuild mints positional `item-N` ids (`thread_history.rs:1709-1713`); live-vs-rebuild equality not checked.
- No Router test checks item-id equality across a load (searched `item_id` in `session_owner_scripted_*_test.rs`, `provider_behavior_lifecycle_test.rs`, `owner_session_replay_test.rs`: none). Design evidence: "I found no adopted cross-harness durable transcript, stable ACP historical item/turn IDs across replays" (`projects/2026-11-sessions/evidence/2026-11-26-session-history-router-inventory.md:7`).

## Q5. Manual vs automatic
- Claude: same tool_call shape; trigger appears only on the terminal update (`"manual"` unless SDK says `"auto"`, `context-compaction.js:349-351`); the opening update has no trigger (Router reads it as Unlabelled). Router promotes to `contextCompaction` only for its own Compact turn with Manual/Unlabelled; automatic never confirms a Router compact (`provider_item_projection.rs:49-65`; test matrix `provider_behavior_integration.rs:405-470` case "auto" -> `CompactionUnconfirmed`). An automatic compaction inside a normal prompt stays a `think` ToolCall titled "Compact conversation". On load both kinds look the same (summary user message).
- OpenCode: `reason: "auto"|"manual"` on started/ended/failed events and on the compaction message.
- Cursor/Antigravity/Codex native: no difference recorded in Router code.

## Q6. Recorded decisions / observed runs
- Decision: "Normalize its version1 `_meta.contextCompaction` marker into the existing tool projection using canonical tool-kind `contextCompaction`, retaining tool ID/status and preserving it on status-only updates. No stored SessionItem variant change." (Router `docs/specs/2026-10-28-codex-acp-providers/program-design.md:154`).
- Decision (log scope): the option-3 log leaves out "Anything the agent keeps for its own continuation (its context, its compactions)" (`projects/2026-11-sessions/session-logs-design.html:128`).
- Observed: Antigravity "Actual compaction behavior and completion markers remain unobserved." (`e-antigravity-real-session.md:30`).
- Observed (this survey): SDK `getSessionMessages` on 8 real compacted Claude transcripts returns the summary first and only 1-4 pre-boundary messages.

## Unconfirmed / code does not say
- Cursor: what it emits for automatic compaction; what its load replays after one; whether ids survive.
- Antigravity: any compaction output; replay after compaction; Router compact outcome (code implies `compactionUnconfirmed`, no test).
- Claude: the probe used CLI-written transcripts, not a Router/ACP session end-to-end; not run through `session/load` + Router projection. Whether the live stream emits the summary user message as a `user_message_chunk` (not checked). Live user-message ids vs replay ids. Whether `stripLocalCommandMetadata` alters the summary text (not read).
- Codex native: history-rebuild behaviour checked on upstream ca21fe65d1, not the pinned 0.166.0; live vs rebuilt item id equality.
- ACP: "entire conversation" vs compaction is not defined by the spec.
- No real Router run with a compaction followed by a load was found in the evidence.
