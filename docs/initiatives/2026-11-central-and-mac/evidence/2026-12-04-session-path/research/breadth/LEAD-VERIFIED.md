# Anchors the Lead opened itself (4 December 2026)

Clock note: section times were first written as guesses and have been replaced by the real window read from the system clock.

One line per claim the report leans on: what was opened, when, and what it showed. Claims from the family ledgers that are not listed here are the helpers' and are marked so in the report.

## Game networking and remote display (opened between 17:56 and 18:06 ET)
- Quake 3 `code/server/sv_snapshot.c` (raw GitHub, id-Software/Quake-III-Arena master): if `outgoingSequence - deltaMessage >= (PACKET_BACKUP - 3)` the server logs "Delta request from out of date packet" and sets `oldframe = NULL` (a full snapshot); otherwise it diffs against the frame the client acknowledged. Confirmed.
- Fiedler, "State Synchronization" (gafferongames.com): the priority accumulator text, "reset the priority accumulator to zero for objects that fit but leave the priority accumulator value alone for objects that didn't. This way objects that don't fit are first in line to be included in the next packet"; and "Any base older than this ... just drop back to absolute encoding". Confirmed.
- MS-RDPEGFX 3.2.5.13: for `queueDepth` in range "the server SHOULD use this value to determine how far the client is lagging in terms of graphics decoding and then attempt to throttle the graphics frame rate accordingly". Confirmed.
- RFC 6143: "The update protocol is demand-driven by the client"; "The server must not send unsolicited updates." Confirmed.
- RFC 9221 section 5.2: acknowledgement of a DATAGRAM frame "does not guarantee that the application on the receiver successfully processed the data. Thus, this signal cannot replace application-layer signals". Confirmed.

## OpenCode source (opened 16:45 to 17:30 ET; see the demand-and-deltas ledger for lines)
- `core/src/bus.ts` log, synced mark, persist default; `schema/src/session-event.ts:419`; `client/src/solid/data.ts` delta append, reconnect invalidation, revert by id; `connection.ts` 10 ms batch and the debug-only read of a position; `publish-llm-event.ts` 100 ms delta batch and the no-cross-source-order rule; `cli default.ts:105` remote server; `server/handlers/message.ts` page cursor. Confirmed.

## Rex documentation file (opened 17:15 to 17:55 ET)
- Attach and bootstrap rule (apply the result, then each event whose `seq` is higher than the response's `seq`); events in order with no gaps; closed when more than 8 MiB behind; data tickets for visible blocks, at most 8; "A client can connect to several servers at once"; a "home" keeps the hosts list; servers reached over SSH or Tailscale. Confirmed.
- Resuming a dropped data stream from an exact byte count: searched the file for it; not found. Unconfirmed.

## The Lead's own experiments (opened 17:50 ET)
- Priority experiment: the "alone" controls still ran the other sessions' live text (`run_prio.py`, ALONE settings with only catch-up and history set to zero); the datagram task sends outside the scheduler (`prio.rs:238-250`). Confirmed, as the challenger said.
- Fetch-ahead experiment: page waits recomputed from raw reader logs for the phone link cells; matched the helper's table.

## Many clients and machines through a central service (opened between 17:56 and 18:06 ET)
- Tailscale, "How Tailscale works": "The so-called “control plane” is hub and spoke, but that doesn’t matter because it carries virtually no traffic. It just exchanges a few tiny encryption keys and sets policies. The data plane is a mesh." Confirmed.
- Centrifugo, history and recovery: history is "a bounded cache of the most recent messages ... never authoritative"; "Centrifugo never delivers a partial recovery. If it can't prove the client's view can be made whole, it says so with `recovered: false` ... and the application loads fresh state from its own database". Confirmed.
- Ably AI Transport, token streaming: delta events joined "into one message with message appends"; "channel history holds one message with the full text"; for a late joiner "a response that is still streaming arrives as one update that carries the text so far". Confirmed. The figure of 25 updates a second per viewer is the helper's, from another Ably page; not opened by me.
- Claude Code Remote Control docs: "the server routes messages between the web or mobile client and your local session"; "the session transcript ... is stored on Anthropic servers. The stored transcript keeps the conversation in sync across your devices and lets the session reconnect after a network drop." Confirmed. The sentence about not knowing whether work continues on the computer is the helper's quote; not opened by me.
- Not opened by me: the Zed, happy-server, LiveKit, Media over QUIC and DERP anchors. They are the helper's.

## Chat and messaging sync (opened between 17:56 and 18:06 ET)
- Telegram, "Working with Updates": the `local_pts + pts_count` rule for apply, ignore and gap; "it may be useful to wait up to 0.5 seconds in this situation, as the missing updates may have been simply reordered". Confirmed.
- Telegram, "AI features for bots": live response streaming "is implemented using live drafts"; "To update a live draft, simply send a new sendMessageTextDraftAction with the same `random_id`"; limits "Max 20 calls in 5 seconds", "Max 40 calls in 30 seconds". Confirmed.
- Matrix 2.0 post: loading list entries as the user scrolls "is simply not good enough, especially on bad connectivity"; the SDK "starts off syncing the roomlist details for the most recent N rooms, and then in the background expands to sync all the rest ... it’s more of a QoSed incremental sync." Confirmed.
- Zulip events system: create the queue, fetch state non-atomically, fetch the events queued since, apply them. Confirmed. (The phrase "atomic result from non-atomic subroutines" is the helper's quote from the same file; the steps are what I read.)
- Not opened by me: the Matrix spec text on limited timelines, the matrix-rust-sdk gap rows, Discord and the Matrix conference slides. They are the helper's.

## Agent products (opened between 17:56 and 18:06 ET)
- T3 Code, local checkout `~/code/opensource/agent-workspaces/t3code`, `apps/server/src/orchestration-v2/ThreadStream.ts:18-21, 95-114`: `THREAD_RESUME_MAX_REPLAY_EVENTS = 128`, `THREAD_RESUME_MAX_REPLAY_ENCODED_BYTES = 1_048_576`; `decideThreadResume` returns a snapshot when the position is past the high-water mark or the replay exceeds either bound, otherwise a replay. Confirmed.
- T3 Code `threadHistoryPaging.ts:15-25`: opening snapshot bounded at 10 user turns, 75 items, 500 turn items, 1 MiB; older pages of 20 user turns. Confirmed.
- T3 Code `docs/internals/connection-runtime.md`: "Transport health and data freshness are separate"; "Cached projections remain readable offline. They must neither imply a live connection nor overwrite newer live data during a reconnect"; "Mounted consumers share one live stream, which stops when the last consumer unmounts"; a cache "retains state and its replay cursor for five idle minutes"; "Web and mobile do not keep threads alive"; "Retain state and cursor together only after an update finishes." Confirmed.
- Not opened by me: the Codex remote-control envelope and acknowledgement code, the OpenCode and Claude Code and Codex issue threads, ACP's cursor proposal, Cursor's stream documentation, Happy. They are the helper's.

## Real-time transports (opened between 17:56 and 18:06 ET)
- Huang and others, "An In-depth Study of LTE", SIGCOMM 2013: TCP downlink retransmission "38.1% of the flows have zero retransmission, and the median is only 0.06%"; "in cellular networks, most transport-layer losses are concealed by physical/MAC-layer retransmission and reduced by buffering." Confirmed.
- Winstein and others, Sprout, NSDI 2013: Verizon LTE downlink "capacity varied up and down by almost an order of magnitude within one second." Confirmed. The figure of 25 s of self-inflicted delay for Cubic is the helper's; not in what I opened.
- Meta, "Evaluating COPA" (2019): "P90 App RTT was down from 5.4 sec for CUBIC to 3.9 sec for COPA ... whereas BBR reductions started diminishing." Confirmed.
- RFC 9002 section 6.2.1: "The PTO backoff factor is reset when an acknowledgment is received". Confirmed.
- Media over QUIC transport draft 23: a fill "never extends beyond Largest Object", and the subscriber learns the Largest Object from the subscribe answer; SUBSCRIBER_PRIORITY is "the priority of a subscription relative to other subscriptions and fetch responses in the same session"; a relay must have an upstream subscription before answering a downstream subscribe. Confirmed. The object states (Exists, Does Not Exist, Gone, Unknown), pausable subscriptions and relays terminating sessions are the helper's readings; not opened by me.
- Against the helper's inference that after a 5 s outage the sender may wait about 9 s for its next probe: our own fetch-ahead experiment measured, with no return signal given to the sender, the first live datagram 177 ms (124 to 189) after a 5 s outage ended on the phone link, with a sender that never stopped sending. So the inference does not hold for an active sender and a 5 s outage. Longer outages and an idle sender are untested.
- Not opened by me: the quinn, picoquic, msquic and quiche source lines, the Cloudflare prioritisation post in this walk (it was opened in the earlier priority research), Tailscale's relay-first behaviour.

## Sync engines and stored logs (opened between 17:56 and 18:06 ET, from the helper's downloaded copies under /private/tmp/claude-501/research-2026-12-04/sync-fam/)
- Durable Streams PROTOCOL.md, idempotent producers: "Client-declared epochs, server-validated fencing: Client increments epoch on restart; server validates monotonicity and fences stale epochs"; `204 No Content` for a duplicate append; `403 Forbidden` for a stale producer epoch; `409 Conflict` for a sequence gap. The writer's epoch and sequence are for retry safety and fencing; a reader's position is the separate offset. Confirmed.
- Jazz wire v3 spec, "Ordered transport channels": "Each channel is reliable and ordered. There is no implied order across channels"; "so a future QUIC adapter can map stable logical channels to reliable streams"; per round "control eight frames, requests four, delivery two, writes two, large values one"; receiver credit per class, "Query, control and auxiliary windows cannot be consumed by a bulk upload." Confirmed (specification only; no code read).
- TanStack DB `packages/db/CHANGELOG.md:784`: "Remove the unused public subset-algebra helpers: `isWhereSubset` ... `isPredicateSubset`, and `isLoadSubsetRequestSubsumedBy`." Confirmed. So the 2025 blog line I quoted earlier today ("tracks which predicates it has already satisfied and only fetches the delta") no longer describes the code for predicates.
- Not confirmed by me: the helper's quote "A source must not add priority merely to make a subset load settle" (my search of the downloaded copy did not find it); the Zero and PowerSync source lines; Ably's 40 ms rollup figure.

## Remote terminals (opened between 17:56 and 18:06 ET)
- Rex API reference, revision 19 (a copy a Rex server generates of its own API, posted at github.com/kivlor/rex-start, commit 8a9d306, `docs/API-rev19.md`; not on Rex's site): RESUME is "the 16 bytes of the latest reconnect token, then the number of stream bytes received so far"; the server "continues the stream from the first byte you haven't received"; WELCOME states "how long the server keeps the stream for a resume"; close 1013 "data reconnect required ... also happens when more output piled up while the client was away than the server could keep". Confirmed. This corrects my 17:55 note that the resume was unconfirmed: it is not in the documentation file on Rex's site, and it is in the server's own API reference.
- Same document, control connection: each response's `seq` is "the last event the server had queued for the connection when it started the request"; an event with a higher `seq` "happened after the request started, and its change may already be in the result as well"; "Events that happen while the client has no connection are lost, and `seq` starts again at 1 on the new connection. Read the state again"; after a restart a session's "revision jumps above every revision the session had before the restart". Confirmed. So Rex's rule needs events that are harmless when applied twice, and its `seq` is per connection, not a lasting position.
- Not opened by me: tmux, WezTerm, Zellij, herdr, sshx, the mosh and cotty source lines, the builder's 2 December post.

## OpenCode client view and reducers (opened between 17:56 and 18:06 ET, from the source-reading helper's anchors)
- `tui/src/plugin/api.tsx:244-246, 265-274` and `plugin/src/tui/context.ts:509-520`: a plugin can read the current route and the list of tabs with `active`, `busy`, `attention` and `unread`, reactively. Confirmed.
- Search of `client/src` and `tui/src` for `session.status`: only type definitions and two plugin reads of a status accessor; no reducer case handles a `session.status` event. Confirmed. Our shim emits that event for turns (`open-code-stream.ts:67-74`), so it has no visible effect.
- `client/src/solid/data.ts:1900-1914`: a newest-page read builds the list from the fetched page plus only rows still in the outbox or admitted, then `reconcile(messages)` replaces the store. Confirmed. Nothing holds events that cross the read.
- Not opened by me: the per-event reducer table, the scroll and jump request shapes, the unsupported renderer route to the scroll box, the tab warm-up reads. They are the helper's.

## Opened for the second version of the report, after the challenger's third audit (18:24 to 18:34 ET)
- OpenCode client `client/src/solid/connection.ts:65-74`: `publish` pushes to `pending` and flushes on a timer, `options.flushInterval ?? 10`. So an event already queued when a page response lands is applied after it. Confirmed.
- `client/src/solid/data.ts:463-475`: `sendAdmission` chains each send behind `Promise.all([gate, created, previous])` with no timeout; a failed earlier request is caught so the next can go. Confirmed.
- `data.ts:1633-1650`: the pending-input sync reconciles events that "can overtake this HTTP response on a remote connection". Confirmed: the client has this one targeted repair.
- `data.ts:1880-1914`: the newest-page read keeps local rows only if they are in the outbox or admitted, then `reconcile(messages)`. Confirmed (same lines as before, read again with the surrounding comment).
- `data.ts:544-552`: "Streaming events target one assistant message and, within it, the latest part of a kind. A missing target means the row was never loaded or was evicted; the event is dropped." Confirmed.
- `tui/src/routes/session/index.tsx:1015-1019`: the first jump calls `data.session.message.loadMore(route.sessionID, { all: true, ... })`. Confirmed.
- `core/src/session/projector.ts:1132-1140`: a committed revert looks up the stored `seq` of the target message. Confirmed: the stock server cuts by saved order.
- `core/src/session/runner/publish-llm-event.ts:105-106`: `const deltaBatchInterval = 100` inside `createLLMEventPublisher`. Confirmed: the timer is the stock server's publisher, which is not in our path.
- `client/src/promise/generated/client.ts:940-946`: interrupt is `POST /api/session/{sessionID}/interrupt` with a `resume` query. Confirmed: no turn.
- Kubernetes API concepts: a watch starts from a `resourceVersion`; when it is too old the server answers `410 Gone` and the client must clear its cache, list again and watch from the returned version. Confirmed.
- RFC 9000 section 4.1: "it is not an error to advertise a smaller limit, but the smaller limit has no effect." Confirmed.
- RFC 9221 section 5.3: DATAGRAM frames "do not contribute to any per-flow or connection-wide data limit." Confirmed.
- Durable Streams, TanStack AI page: `materializeSnapshotFromDurableStream` returns `{ messages, offset }`; "use that offset as initialOffset ... This avoids replaying the entire session during first subscribe." Confirmed.
- SQLite WAL: "a long-running read transaction can prevent a checkpointer from making progress"; with always one active reader "the WAL file will grow without bound". Confirmed.
- Our outage experiment with the real client (`experiments/link-hidden/results/headless-r1.txt`): with the drop hidden, 80 loaded rows before and 82 to 83 after at 3 s and 30 s, 0 missing; with the drop shown, 62 rows missing. Confirmed for 3 s, 30 s and 120 s from the text file (lines 1 to 12).
- Fetch-ahead experiment `REPORT.md:49`: "Five runs per cell ... One outage length." Confirmed. Priority experiment `REPORT.md:79,125`: early switch on the phone-grade link 896 ms (602 to 1197). Confirmed. Opening experiment `bbr-phone-tables.md:17,29`: 400 ms for 20 KB and 1041 ms for 100 KB under BBR, medians of 20. Confirmed.
- Not opened by me in this pass: sshx's session source, mosh's sender, etcd's recovery guide, Happy's handlers, the Jazz reading as a "buffer receipt", Apple and Android background rules. They are the challenger's or a helper's and are marked so.

## Overalls (opened at 20:26 ET, from the helper's clone of github.com/ghuntley/overalls at trunk e329654)
- `docs/architecture/decisions/0142-*.md:87-90`: "A request whose connection drops resolves as `:unproven` and is never" replayed; "A connect always triggers a full read of durable state, and pushes are hints only." Confirmed.
- `0220-mila-client-over-porsche-ssh.md:36`: submit with `--no-wait`, "then poll `request show`; a request is never resubmitted." Confirmed.
- `0083-terminal-host-stream-and-registry.md:14-19`: the earlier design moved console bytes "through 100 ms polls at every hop ... its complexity exists mostly to make polled delivery safe. Terminal sessions are now durable inside the guest (ADR-0082), so the control plane no longer needs to own terminal bytes at all." Confirmed.
- `0140-event-driven-liveness-and-single-writer-views.md:88`: "Slowness is never evidence of loss". Confirmed.
- `0224-susan-push-relay.md:30`: the push payload is encrypted to the device's key; "Susan sees only ciphertext, push key and collapse id." Confirmed.
- `agent_stream.ex:20-21`: "Only completed output items and the final response may cross to Marshall. Partial deltas ... MUST" fail. Confirmed.
- Not opened by me: the other fifteen decision records, the sequence allocation in model_calls.ex, mutation.rs beyond its existence, the terminal attach code, the 4.3 s and 8.1 ms figures.
- Follow-up quotes opened at 20:31 ET, same clone: `marshall/lib/marshall/agents/planning.ex:227` "The first complete answer set wins atomically"; `protocol/lib/overalls_protocol/push_poke.ex:29,62` one kind, needs_input, and "Sealing MUST refuse any other" plaintext; `terminald/src/ring.rs:71` "when older bytes were truncated it MUST report the actual start"; `terminald/src/session.rs:898` above the high watermark it "MUST pause reading instead of dropping bytes"; `0222-porsche-client-commands.md:41` client-side unread state "Rejected: it diverges across devices". Confirmed. Not opened by me: the four native clients' handling of a watch notice, thread_delivery.ex and thread_feed.ex (the two-log finding), the step-by-step delivery worker.
