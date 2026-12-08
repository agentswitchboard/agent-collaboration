# Router live path: one agent text chunk, from agent stdout to an outside reader

Lane: router (code reading only). Source: `codex-router` at `origin/main` = `0a049403db052f11f3521be49724d1610d9fe4eb` (confirmed with `git rev-parse origin/main`). Every path below is read with `git show origin/main:<path>`; `file:line` is at that commit. Third-party code read from the local cargo registry: `agent-client-protocol-2.2.0` (the pinned ACP SDK) and `rmcp-3.9.0` (the pinned MCP server). Nothing was run; no experiment, no timing.

Labels: OBSERVED = I read the code at the cited line. SOURCE = primary third-party source. INFERRED = my reasoning from the cited code. UNRESOLVED = could not establish.

---

## Conclusions first

### Q1. One text chunk, end to end (ACP agents: Claude, Cursor, Antigravity)

- **Nothing on the per-chunk path is timed, batched, rate-limited or written to disk.** Every hop is "forward as soon as scheduled". OBSERVED: no timer or interval exists between the agent's stdout and the hub broadcast; the only timers are failure deadlines (10 s publication deadline, `publication_effects.rs:12,326`). The owner's store requests have no item or event variant (`provider-session-machines/src/session_owner.rs:340-355`), and the only SQLite tables are `provider_operations` and `provider_session_records` (migrations listed in Q4).
- **One ACP chunk becomes exactly one hub event, carrying the item's whole accumulated text.** The projection appends the chunk and emits `ItemUpdated{item}` with the full text so far (`acp-client-runtime/src/provider_item_projection.rs:304-315`), and the stream reader flushes after every single update (`owner_wire/owner_session_stream.rs:599`). The owner commits one publication batch per stream event (`provider-session-machines/.../publication_projection.rs:205`, `publication_effects.rs:322-327`). OBSERVED. So text is never merged on the way in; it is re-sent whole each time (bytes per chunk grow with the reply; INFERRED: O(n^2) bytes per long reply).
- **Text is merged only at read time, for readers that re-attach:** the hub keeps only the latest `ItemUpdated` per item plus its completion (`switchboard-session-events/src/provider_session_event_hub_inbox.rs:414-424`, `provider_session_event_hub.rs:57-61,92-100`), so a reader catching up from history gets one event per item, not one per chunk. OBSERVED.
- **Hops (in order), all bounded queues named with size:** see the timeline at the end. In short: stdout line codec (max line 64 MiB) -> per-frame JSON re-parse under a mutex -> SDK unbounded transport channel -> SDK dispatch actor + handler chain -> SDK unbounded per-session update channel (or the Router's unbounded restore channel for loaded sessions) -> projection (third JSON decode) -> `ProjectionBuffer` (mutex Vec) -> owner completion carrier (mpsc 32, 16 stream credits) -> owner task (synchronous reducer, snapshot rebuild) -> Host publisher (spawned task per batch) -> per-session hub inbox (capacity 16) -> inbox worker (takes the hub-wide `histories` async mutex, then the session's history async mutex) -> history apply -> `tokio::broadcast` (256 per session). OBSERVED.
- **Back-pressure and loss:** the stream reader awaits the owner carrier's credit, so a slow owner slows the agent read loop (OBSERVED, `reply_carrier.rs:104-135`). Further along there is no waiting: if the hub inbox is full (16) the batch is **refused**, the owner marks history unavailable and arms a rebase that fires after the 10 s `LOCAL_BUDGET` (`publication_effects.rs:366-380`); every later batch is refused out-of-sequence until then (`provider_session_event_hub_inbox.rs:318-333`), and the rebase clears the hub's retained items (`:460-469`, `replace_history` true because history is Unavailable). The `CapacityReturned` early-rebase signal exists but nothing in production sends it (grep of `PublicationResult::` and `capacity_returned` finds only the enum, the reducer arm and the inbox's own `watch` sender). OBSERVED code path; whether the inbox fills in practice is UNRESOLVED (not measured).

### Q2. How an outside reader gets it today

- **MCP `events_observe`** (`/mcp/session`, `collaboration-mcp/src/mcp_server/carrier_tools.rs:206-230`) is the outside call. One call: attach to the hub, emit retained history after `afterSequence`, a `snapshotEnd` marker, then live events until a bound. OBSERVED.
  - **Each event is pushed immediately** as an MCP notification `notifications/codexRouter/observationEvent` `{event, cursor}` while the call is open (`carrier_tools.rs:241-295`; driver sends per effect, `collaboration-service/.../observation_call_driver.rs:52-78`). rmcp, configured stateless with `json_response(true)` (`collaboration-mcp/src/collaboration_api_router.rs:101-105`), falls back to an SSE response once a notification precedes the result (SOURCE: `rmcp-3.9.0/src/transport/streamable_http_server/tower.rs:2443-2486`). So the shortest delay from hub broadcast to the reader's socket is one task wake plus JSON serialization: no poll period. OBSERVED.
  - **The call's result does not return on the first live event.** In the Live state a record keeps the call open; it ends only on deadline, event/byte limit, gap, or disconnect (`observation_call_machine.rs:131-147`). OBSERVED.
  - Limits: `timeout_seconds >= 1` (whole seconds), `max_events` 1..4096, `max_bytes` 1..1,048,576; one event larger than 1 MiB - 64 KiB is replaced by an `eventTooLarge` marker (`provider_observation_operations.rs:65-69,76-83,311-335`). OBSERVED.
- **The Router's own follow client** (`collaboration-client/src/provider_session_observation.rs:24-31,223-251`) does not use the notifications: it asks for `max_events = 1` with a 30 s timeout, so **each call returns as soon as one event exists** (long-poll that returns at once), then issues a **new call per event**. Each new call re-attaches: endpoint check, up to three SQLite reads under the shared store mutex when the registration read scope is installed, and a clone + sort of the session's whole retained snapshot (`provider_session_event_hub.rs:429-461`, `:92-100`). OBSERVED. Delay per event therefore = one HTTP round trip + attach cost; attach cost grows with retained history (INFERRED; not measured).
- **Other readers inside the Router process** subscribe to the hub broadcast directly and push without timers: the ACP agent face (`collaboration-runtime/src/provider_acp_event_projection.rs:322-384`; rebuilds a delta per chunk with `strip_prefix`, `:155-168`; output queue 1,024 frames / 64 MiB, overflow closes the connection, `codex-acp-adapter/src/queued_frame_budget.rs:24-28,46`), the Codex app-server face (`router_session_app_server.rs:341,362`), and the new turn follower for scheduled prompts (`turn_observation.rs`). OBSERVED.
- A reader that lags the broadcast by more than 256 events gets `Lagged`; `events_observe` ends with `resyncRequired` (`provider_observation_operations.rs:173`), and the follow client then stops (`provider_session_observation.rs:277-282`). OBSERVED.

### Q3. Positions

- Today's position is `ObservationCursor{epoch: u64, after_sequence: u64}` plus `service_epoch: UuidIdentity` echoed from the result's `generation` (`collaboration-protocol/src/session_observation_contract.rs:33-50,90-96`). OBSERVED.
- Tied to: `service_epoch` = one Host process run (a fresh UUID at startup, `codex-router-host/src/collaboration_runtime/startup_composition.rs:141`); `epoch` = one in-memory history of one session inside that run (starts 0); `after_sequence` = per-session counter that restarts at 1 whenever the epoch advances. OBSERVED (`provider_session_event_hub.rs:73-90`).
- The epoch advances (sequence back to 1, retained history cleared) on: projection rejection (`:197-215`), a published `StateChanged{Unloaded|Closed}` or `TurnEnded` while Unloaded (`:331-353`), `begin_history_replay` (`:359-396`), a load's `ReplayBoundary`/`HistoryUnavailable` (`provider_session_event_hub_inbox.rs:366-368,433-458`), and any owner rebase (`:460-482`). OBSERVED.
- On restart: hub history is memory only, so everything is gone; a continuation with the old `service_epoch` is refused with `resyncRequired` (`provider_observation_operations.rs:108-116`). OBSERVED. Gap: `service_epoch` is optional; a request with only `epoch` + `afterSequence` is accepted (`:200-213`), so after a restart a caller that omits it can be matched against a fresh history whose epoch is again 0 (INFERRED from the check; no test read for it).

### Q4. What is kept

- **Memory (hub, per session):** `SessionHistory` = non-item events in `events: BTreeMap<u64, HubEvent>` (all retained), items in `items: BTreeMap<item_id, {latest, completion}>`, state/settings/pending, a 256-slot broadcast, skill view (`provider_session_event_hub.rs:42-61`). No size cap or trimming found (INFERRED from absence: no eviction code in the file). Cleared on each epoch change (Q3).
- **Disk:** one SQLite file `provider-operations.sqlite` (`startup_composition.rs:180`), one `SqliteConnection`, WAL, `synchronous=FULL`, behind one async mutex shared by the hub and the session owner door (`switchboard-session-store/src/provider_operation_store.rs:187-203`; `session_owner_door.rs:105`). Tables: `provider_operations` (operation stage/effect/reconciliation/timestamps/stop reason) and `provider_session_records` (session identity, working dir, policy, creator, approver, resume inputs, registration and Central fields) (`migrations/*.sql`). **No transcript, item or event table.** OBSERVED.
- **Reading the newest part of a session:** an attach clones and sorts the whole retained snapshot, then the observe call filters `sequence > after` (`provider_session_event_hub.rs:92-100`, `provider_observation_operations.rs:131-135`): a full in-memory scan per call, no disk. After a restart or epoch change the only way back to history is the agent's own `session/load` replay, which the Router projects and publishes as **one commit batch** containing every replayed event (each `ItemUpdated` carrying cumulative text) (`owner_session_replay.rs:15-101`; `publication_projection.rs:136-152`; `publication_effects.rs:269-296`). OBSERVED.

### Q5. Granularity from the agents

- **Router side: pass-through, no split, no merge.** One `agent_message_chunk` -> one `ItemUpdated` (Q1). A chunk that would push an item past 1 MiB is dropped and the turn is cancelled via `OutputLimit` (`provider_client_contract.rs:14`; `provider_item_projection.rs:306-308`; `owner_session_stream.rs:588-598,668-672`; `owner_reducer.rs:133`). OBSERVED.
- **Claude adapter (claude-agent-acp):** runs the SDK with `includePartialMessages: true` and turns each API `text_delta` / `thinking_delta` into one `agent_message_chunk` / `agent_thought_chunk` (SOURCE, local checkout `~/code/opensource/agent-runtimes/claude-agent-acp` at `0ce42f2`, `package.json` 0.97.0: `src/acp-agent.ts:11739`, `:7835-7900`, `:13586-13620`). Whether the installed `claude-agent-acp` is that version: UNRESOLVED.
- **Cursor (`agent`) and Antigravity (`agy`):** closed binaries; adapter behaviour UNRESOLVED from code.
- **Measured (from the inventory, not re-run):** Claude 31 pieces at 46.88/s, 23.26 B each; Cursor 187 pieces at 363.17/s, 4.65 B each; one real answer each, 26 Nov, debug Router (`earlier-measurements-inventory.md:37-38`). Antigravity: none. Reply text median 167 B, p99 4,334 B, max 25,884 B (`:20`).

### Q6. What changed after `7259892` (11 commits on main; those touching session/observe/event/storage paths)

- `a7518e1e0` Complete the Mac session lifecycle: hub `attach` and `state` now check managed read visibility against the store before and after building the attachment; new `retire_ended_managed_attachment` resets subscribers for durably ended managed sessions; `reset_owner_history` made crate-visible; store gains registration records (`provider_session_registration*`).
- `d842ffb6a` Use persisted Session proof for Mac Wakes: store exports `ProviderRegistrationRead`, `ReadableProviderRegistration`.
- `3c0c2a810` Schedules S4b: adds `collaboration-runtime/src/turn_observation.rs` (follows one turn across live events and retained replay) and `scheduled_prompt_runner.rs` (another hub attach consumer).
- `72feebfa5` Prompt-cache keep-warm: owner mailbox gains fenced submissions (`try_submit_fenced`; a tripped fence is refused `IgnoredLate`) in `session_owner_task.rs:372-381`.
- `d245648f2` Require live Session proof for Central requests: registration store read changes (`provider_session_registration_store.rs`).
- `e250c54fc`, `0a049403d`, `a29785c79`, `315876688`, `1b42e9f64`, `3ac52c0a7`: approvals provenance, board notices, wakes, workspace-collaboration; no change to the chunk path found in their stats for the event/hub/projection/observe files.
- Since `7259892`, no commit touched `provider_item_projection.rs`, `owner_session_stream.rs`, `provider_observation_operations.rs`, `observation_call_machine.rs`, `provider_session_observation.rs`, `reply_carrier.rs`, `session_owner_publication.rs` or `publication_projection.rs`. `session_owner_door.rs` changed only to add Central-ending retirement (`a7518e1e0`) and fenced admission (`72feebfa5`), and `publication_effects.rs` changed only in its create-deadline handling (`a7518e1e0`). The 32/16/256 capacities are untouched. OBSERVED (`git log 7259892..origin/main -- <files>` and those two diffs).

---

## Timeline of one chunk (Q1)

```
agent process (claude-agent-acp | agent | agy)
  | stdout, one JSON-RPC line per session/update
  v
[1] FramedRead<LinesCodec> max 64 MiB          provider_connection_task.rs:212-213; agent_session_client.rs:62
    record_incoming_frame (debug builds only)   provider_transport_diagnostics.rs:114-124
    ProviderCallbackClaims::incoming: JSON parse #1 under std Mutex, may re-serialize
                                                provider_callback_claims.rs:25-43
  v
[2] SDK transport actor: JSON parse #2 -> unbounded mpsc        agent-client-protocol-2.2.0 jsonrpc/transport_actor.rs:223-249
  v
[3] SDK incoming dispatch actor (single loop per connection),   jsonrpc/incoming_actor.rs:59-140
    handler chain: ProviderRequestSessionGuard -> OwnerToolCallHandler -> OwnerRestoreUpdateRouter -> ...
                                                provider_connection_task.rs:269-272
  v
[4a] created session: ActiveSessionHandler -> unbounded mpsc     session.rs:176, :1214-1224; read_update :1054-1062
[4b] loaded session:  OwnerRestoreUpdateRouter -> std Mutex taps -> unbounded mpsc
                                                owner_restore_update_router.rs:11-45; owner_restore_updates.rs:35-55
  v
[5] stream reader task (per run): select{retired, update, terminal}   owner_session_stream.rs:473-483
    project_update: serde_json::from_value parse #3                    :637
    ProviderItemProjection::observe_text: push_str, clone whole item,  provider_item_projection.rs:287-332
       emit ItemUpdated -> ProjectionBuffer (std Mutex<Vec>)          owner_session_stream.rs:49-78
    flush_facts after EVERY update                                      :599, :152-174
  v  await
[6] owner completion carrier: stream credit (Semaphore 16) + mpsc(32)  reply_carrier.rs:58-73,104-135; session_owner_door.rs:112-121
  v
[7] owner task (one per session): reducer observe_stream -> 1 commit batch per event,
    arm 10 s publication deadline, rebuild SessionSnapshot, watch publish
                                                session_owner_task.rs:347-478; publication_projection.rs:154-207; publication_effects.rs:322-327
  v
[8] Host publisher: reserve completion slot (try, of 32) -> HubSessionInbox::try_offer (cap 16, Full => refused)
    -> spawn task awaiting receipt              session_owner_publication.rs:35-60; provider_session_event_hub_inbox.rs:204-242
  v
[9] inbox worker task: Notify wake -> lock hub-wide `histories` (tokio Mutex) -> lock session history (tokio Mutex)
    -> validate on throwaway copy -> project -> retain latest-per-item -> broadcast.send
                                                provider_session_event_hub_inbox.rs:252-299, 339-431
  v
[10] tokio::broadcast (256 per session)        provider_session_event_hub.rs:248-250; provider_startup_composition.rs:76
  |----> events_observe live loop (if a call is open) -> JSON serialize x2 -> unbounded mpsc -> notify task
  |       -> rmcp SSE event to the HTTP client   provider_observation_operations.rs:160-178,311-335; carrier_tools.rs:249-295
  |----> ACP face task -> delta via strip_prefix -> AcpOutputSender (1,024 frames / 64 MiB)
  |----> app-server face, scheduled-turn follower
```

What bounds each hop's delay: [1]-[5], [9], [10] are scheduler wake-ups plus work proportional to frame or item size (three JSON decodes of the frame; one clone of the accumulated item text in [5]; another in [9]; two serializations per reader in [10]). [6] waits only if the owner has 16 unprocessed stream events. [7] runs synchronously, one event at a time per session. [8] never waits (try only). [9] waits on two async mutexes, the second of which is also held by every `attach` while it clones the whole snapshot. No hop has a timer. All of this is INFERRED from the code; none of it is timed.

## Every place delay or burstiness can be introduced inside the Router today

1. Three JSON decodes per incoming frame ([1] claims filter, [2] SDK, [5] projection), plus a possible re-serialize in [1]. Cost scales with frame size, not chunk text. OBSERVED code; cost UNRESOLVED.
2. SDK single dispatch actor per agent connection: all sessions on one agent process share one handler loop ([3]). Head-of-line blocking if any handler awaits (handlers for permission, elicitation, Cursor todo run in this chain). INFERRED.
3. Per-chunk whole-item clone and whole-item event ([5], [9], [10]): bytes per chunk grow with reply length; a reader serializes the whole accumulated text for every chunk. INFERRED quadratic cost.
4. Owner carrier back-pressure (16 stream credits, [6]): stalls the agent read loop when the owner is busy (owner also serves commands, store replies, deadlines, and rebuilds a `SessionSnapshot` after every event, `session_owner_task.rs:465-472`). OBSERVED mechanism.
5. Hub inbox capacity 16 with refuse-on-full ([8]) and no early `CapacityReturned`: one refusal leads to all later batches being refused for up to 10 s, then a rebase that clears retained items and forces every reader to resync. Burst plus data-loss risk. OBSERVED path; frequency UNRESOLVED.
6. Hub-wide `histories` tokio Mutex taken per applied batch for every session ([9], `provider_session_event_hub_inbox.rs:259`) and by attach, `sessions()`, `state()`: cross-session contention point. OBSERVED.
7. Per-session history mutex held by `attach` while it clones and sorts the whole snapshot (`provider_session_event_hub.rs:449-457`): long sessions make attaches slow and delay applies. INFERRED.
8. Shared SQLite store mutex (one connection, `synchronous=FULL`) taken by attach (up to 3 reads when the registration read scope is installed) and by owner store writes: attach latency includes waiting for fsync-bound writes. OBSERVED sharing; cost UNRESOLVED.
9. Follow client = one new HTTP call + attach per event (`max_events=1`): per-event round trip, and the snapshot clone per event. OBSERVED.
10. `events_observe` result only at deadline/limit: a reader that ignores notifications waits up to `timeout_seconds` (whole seconds, minimum 1). OBSERVED.
11. Broadcast 256: a reader more than 256 events behind is cut (resync). At Cursor's measured 363 pieces/s that is about 0.7 s of lag (INFERRED arithmetic).
12. Load replay published as one batch of every replayed event with cumulative text: a burst at session open, sized by the whole session. OBSERVED path; size not measured.
13. Epoch changes (close, unload, resync, rebase) clear retained history; readers must re-attach and see a burst of the new snapshot. OBSERVED.
14. ACP face output queue (1,024 frames / 64 MiB) closes the client connection on overflow. OBSERVED.

## Evidence table

| Claim | Label | Anchor |
|---|---|---|
| Commit is 0a049403d | OBSERVED | `git rev-parse origin/main` -> `0a049403db052f11f3521be49724d1610d9fe4eb` |
| Line codec, 64 MiB max line | OBSERVED | `acp-client-runtime/src/agent_session_client/provider_connection_task.rs:212-213`; `agent_session_client.rs:62` |
| Diagnostics only in debug builds | OBSERVED | `provider_transport_diagnostics.rs:114-116` |
| Claims filter parses every frame under a mutex | OBSERVED | `provider_callback_claims.rs:25-43`; call `provider_connection_task.rs:233-237` |
| SDK: unbounded transport and session channels | SOURCE | `agent-client-protocol-2.2.0/src/jsonrpc/transport_actor.rs:223-249`; `src/session.rs:176,1054-1062,1214-1224` |
| SDK: one incoming dispatch loop | SOURCE | `src/jsonrpc/incoming_actor.rs:59-140` |
| Restored sessions: Router's own unbounded channel | OBSERVED | `owner_wire/owner_restore_update_router.rs:11-45`; `owner_restore_updates.rs:35-55` |
| Reader loop and per-update flush | OBSERVED | `owner_wire/owner_session_stream.rs:473-483,532-600` |
| Third decode of the notification | OBSERVED | `owner_session_stream.rs:637` |
| ItemUpdated carries cumulative text | OBSERVED | `provider_item_projection.rs:304-315` |
| 1 MiB item cap, chunk dropped, turn cancelled | OBSERVED | `provider_client_contract.rs:14`; `provider_item_projection.rs:306-308`; `owner_session_stream.rs:588-598,668-672`; `owner_reducer.rs:133` |
| Carrier mpsc 32, credits 16 | OBSERVED | `switchboard-harness-shared-mechanics/src/reply_carrier.rs:58-73,104-135`; `codex-router-host/src/session_owner_door.rs:112-121` |
| One commit batch per stream event | OBSERVED | `publication_projection.rs:205`; `publication_effects.rs:322-327` |
| Snapshot rebuilt after every event | OBSERVED | `acp-client-runtime/src/session_owner_task.rs:465-472` |
| No item store request; tables | OBSERVED | `session_owner.rs:340-355`; `switchboard-session-store/migrations/*.sql` |
| Inbox capacity 16, refuse on full | OBSERVED | `session_owner_door.rs:245`; `provider_session_event_hub_inbox.rs:204-242` |
| Refusal -> history Unavailable -> rebase after 10 s | OBSERVED | `publication_effects.rs:12,366-380`; `provider_session_event_hub_inbox.rs:318-333,460-469` |
| CapacityReturned never sent in production | OBSERVED | `git grep 'PublicationResult::'` and `capacity_returned`: only `publication_effects.rs:359-362`, `owner_ports.rs:594`, inbox `:98,147,199,246-247,295` |
| Inbox worker locks hub-wide map then session | OBSERVED | `provider_session_event_hub_inbox.rs:252-272` |
| Latest-per-item retention | OBSERVED | `provider_session_event_hub_inbox.rs:411-431`; `provider_session_event_hub.rs:57-61,92-100` |
| Broadcast 256 in production | OBSERVED | `provider_session_event_hub.rs:248-250`; `codex-router-host/src/provider_startup_composition.rs:76` |
| Attach: store checks, snapshot clone under lock | OBSERVED | `provider_session_event_hub.rs:429-461,564-595` |
| Read scope installed in production | OBSERVED | `switchboard-session-store/src/provider_session_registration_store.rs:59-67`; caller `switchboard-session-registration/src/provider_registration_recovery.rs:55` |
| events_observe limits and live loop | OBSERVED | `collaboration-service/src/collaboration_application/provider_observation_operations.rs:65-192` |
| Call stays open after a live record | OBSERVED | `observation_call_machine.rs:131-147,184-186` |
| Notifications per event | OBSERVED | `observation_call_driver.rs:52-78`; `collaboration-mcp/src/mcp_server/carrier_tools.rs:206-295` |
| rmcp stateless JSON then SSE fallback | SOURCE + OBSERVED | `rmcp-3.9.0/src/transport/streamable_http_server/tower.rs:2443-2486`; `collaboration-mcp/src/collaboration_api_router.rs:101-105` |
| Follow client: 1 event per call, 30 s | OBSERVED | `collaboration-client/src/provider_session_observation.rs:24-31,223-251` |
| ACP face push, strip_prefix delta, 1,024 frames / 64 MiB | OBSERVED | `collaboration-runtime/src/provider_acp_event_projection.rs:155-168,322-384`; `codex-acp-adapter/src/queued_frame_budget.rs:24-28,46` |
| Cursor fields and service epoch per run | OBSERVED | `collaboration-protocol/src/session_observation_contract.rs:33-50,90-96`; `codex-router-host/src/collaboration_runtime/startup_composition.rs:141` |
| Continuation checks | OBSERVED | `provider_observation_operations.rs:108-116,200-213` |
| Epoch reset sites | OBSERVED | `provider_session_event_hub.rs:197-215,331-353,359-396`; inbox `:366-368,433-482` |
| Store: one connection, WAL, FULL | OBSERVED | `provider_operation_store.rs:187-203`; file name `startup_composition.rs:180` |
| Load replay as one batch | OBSERVED | `owner_session_replay.rs:15-101`; `publication_projection.rs:136-152`; `publication_effects.rs:269-296` |
| Claude adapter: one chunk per API delta | SOURCE (local checkout, version caveat) | `claude-agent-acp` `src/acp-agent.ts:11739,7835-7900,13586-13620`; `package.json` 0.97.0 |
| Measured piece rates and sizes | inventory (not re-run) | `evidence/2026-12-03-stream-experiments/earlier-measurements-inventory.md:20,37-38` |
| Commits after 7259892 | OBSERVED | `git log --oneline 7259892..origin/main -- <session crates>`; `git show --stat` per commit; diffs of `a7518e1e0`, `72feebfa5`, `d842ffb6a` |

## Gaps (could not establish)

- No timing of any hop; no measurement of the inbox filling, of attach cost on a long session, or of owner-task per-event cost. Nothing was run (lane is code reading; the machine is shared).
- Whether the hub inbox refusal path (5 above) has ever fired in practice.
- Cursor `agent` and Antigravity `agy` chunking behaviour (closed binaries); Antigravity rates (never measured).
- Whether the installed `claude-agent-acp` matches the 0.97.0 checkout read here.
- Whether rmcp's 15 s SSE keep-alive default (`tower.rs:339`) applies to the stateless per-request SSE response; not traced.
- Memory held per session by the hub (unbounded retained `events`, latest item texts, 256-slot broadcast of cumulative-text events): not measured.
- Whether a restarted Host can wrongly accept a continuation that omits `serviceEpoch` (inferred from the validation code; no test read).
- Codex sessions are a separate native path (not ACP) and were not traced.
- Searches that found nothing: production senders of `PublicationResult::CapacityReturned` or subscribers of `capacity_returned()` (none); any item/event/transcript table in `switchboard-session-store/migrations` (none); any timer/interval on the stream path in `owner_session_stream.rs`, `provider_item_projection.rs`, `session_owner_task.rs`, `provider_session_event_hub*.rs` (none besides failure deadlines).
