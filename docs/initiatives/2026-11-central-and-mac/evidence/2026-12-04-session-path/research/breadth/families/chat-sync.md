# Family: chat and messaging sync for bad mobile networks and many devices

Research helper ledger, 4 December 2026. Labels: OBSERVED (I read the line in a downloaded spec or source file), SOURCE (a document says so; quote plus URL), INFERRED (mine), UNRESOLVED.
Raw copies of the specs I read are in the session scratchpad (`chat-sync-src/`); every quote below gives its public URL.

Why this family matters: an agent session is close to a chat timeline. It has a live tail, older pages, several devices, and a phone on a poor link.

## 1. Systems against the twelve questions (one line each)

| # | Matrix v3 `/sync` + `/messages` | Matrix sliding sync (MSC3575, then MSC4186) | Telegram MTProto updates | Discord gateway | Slack (RTM, Flannel, lazy client) |
|---|---|---|---|---|---|
| 1 Unit | Room events (JSON) per room; a sync response is all changed rooms | Per-room "room result" containing only changed fields, plus list counts | `Update` objects (new/edit/delete message), each carrying `pts`/`pts_count` | Dispatch events (op 0) with `s` sequence | Events over websocket; objects fetched via a query API |
| 2 Position | Opaque `since`/`next_batch` stream token, one per account; `prev_batch` per room for going back. Survives server restart (SOURCE spec) | Opaque `pos` per connection (`conn_id`); "ephemeral and can be invalidated at any time" (3575) | `pts` per message box (one common box per account, one per channel), `qts`, `seq`. Rule: `local_pts + pts_count == pts` means apply, `>` duplicate, `<` gap (SOURCE core.telegram.org/api/updates). Boxes persist across server restarts | `s` per gateway session + `session_id`; per connection, not per data object | No public sequence/resume for clients found (UNRESOLVED) |
| 3 Opening | Initial sync: newest events per room + state at start of that timeline | Small window first: Element X asks `[0,19]` with `timeline_limit` 1, then grows (SOURCE MSC4186 "Example usage") | `updates.getState` then dialogs; open a chat → `messages.getHistory` newest page (Telegram Desktop: 30 first, 50 after; OBSERVED history_widget.cpp:236-237) | READY (2.5 MB example before compression, SOURCE Discord blog 2024); guilds start unavailable then GUILD_CREATE | Pre-2017 `rtm.start` full snapshot; after Flannel a "slimmed down" boot (7x smaller at 1.5K users, 44x at 32K; SOURCE Flannel post) |
| 4 History | `/messages` with `from=prev_batch`, `dir=b`; gaps are explicit (`limited` + `prev_batch`) | Same `/messages`; MSC4186 lets `pos` be used in `/messages` | `getHistory(offset_id, add_offset, limit)` incl. "around"; ID-range tracking for gaps; Desktop preloads when within 3 screen heights (OBSERVED history_widget.cpp:238,5579) | REST `before`/`after`/`around`, newest→oldest | `conversations.history`; 2017 client fetches only the viewed channel, prefetches unread by priority + "frecency" (SOURCE "Making Slack Faster By Being Lazy") |
| 5 Live under loss | TCP/HTTP long poll; reliable, ordered | Same | TCP; server re-sends unacknowledged "content-related" messages on a new connection (SOURCE mtproto/description). Ephemeral updates (`updateShort`, typing, live drafts) unsequenced | TCP websocket, zlib/zstd stream | TCP websocket |
| 6 Drop/resume | Re-poll with last `since`; if too much missed, `limited: true` + gap | `M_UNKNOWN_POS` → start a new connection | `getDifference` from stored pts, paged (`differenceSlice`); `differenceTooLong` when pts older than box size (~5,000,000 common, ~100,000 channel) → refetch state and fill old gaps by ID | RESUME with `session_id`+`seq` on `resume_gateway_url`; replay then `RESUMED`; too late → Invalid Session → re-IDENTIFY. Window "a few minutes" | Not documented publicly (UNRESOLVED); Flannel absorbs reconnect storms |
| 7 Demand | Filters only; no view signal | YES: client sends list ranges + room subscriptions; server sends only those | Partly: client polls `getChannelDifference` for channels "currently viewing", max 10; TDLib `openChat`: "all updates are received only for opened chats" | YES: active vs passive sessions per guild; member list by index ranges (op 14 → op 37, community docs) | Presence only for users visible on screen (SOURCE Slack "Real-time Messaging") |
| 8 Own input | `txnId` in PUT path (idempotent); `unsigned.transaction_id` returned only to the sender device → local echo pairing | Same | `random_id` dedup forever per account; `updateMessageID` (random_id → id) delivered on the update stream, so survives a lost RPC response | `nonce` + `enforce_nonce` (dedup "in the past few minutes"), nonce echoed in MESSAGE_CREATE | Not checked |
| 9 Many devices | Each device syncs independently with its own `since` | `conn_id` per tab/process; several loops per app (room list, encryption, notifications) | All sessions of an account share the same pts sequences; each session keeps its own local pts | Each client its own session/seq | Gateway server per client; channel servers by consistent hash |
| 10 Stored where | Server: full event DAG. Client: matrix-rust-sdk stores timeline as linked chunks with explicit gap chunks in SQLite (OBSERVED 006_events.sql) | Server keeps per-connection "what was sent" state (Synapse persists it; INFERRED from MSC4186 security note "connections that get persisted to the database") | Server: message boxes (bounded). Client: TDLib local DB; `only_local` history reads | Server: Scylla messages; client: cache whose hashes are sent at IDENTIFY (community docs) | Edge cache (Flannel) per region with team affinity |
| 11 Numbers | — | "within 3 order of magnitude compared to sync v2" (advertised, talk slides 2024) | — | Passive sessions: ~90% of user-guild connections in large servers; passive v1 snapshots 30-35% of gateway bandwidth → v2 deltas 5%; zstd streaming MESSAGE_CREATE 270→166 bytes (SOURCE Discord blogs, production dark launch) | Flannel 4M connections, 600K queries/s; client load time -10% (advertised) |
| 12 Known failures | Unbounded incremental sync after long absence; initial sync "tens of minutes" on large accounts (MSC4186 intro) | Server-side sorted-list ops "Super complex, incorrect by nature, and costly"; scroll-driven loading "not good enough, especially on bad connectivity"; `delta_token` "never implemented" | Lost RPC response → duplicate "not sent" message, fixed by `updateMessageID`; server may silently stop channel updates → must poll viewed channels | Passive v1 full snapshots wasted bandwidth; 2026 incident: 17% of sessions dropped at once → resume storm overwhelmed session start rate limits | `rtm.start` snapshot did not scale; reconnect storms |

| # | XMPP XEP-0198 + XEP-0313 | MQTT 5 | IRCv3 chathistory + labeled-response | WhatsApp / Signal multi-device | Zulip event queue |
|---|---|---|---|---|---|
| 1 Unit | Stanzas; ack counter `h` | PUBLISH packets per topic; QoS 0/1/2 | IRC lines; history in `BATCH` | E2E messages fanned out per device; history as encrypted archive | Typed JSON events in a per-client queue |
| 2 Position | `h` = count of handled stanzas, 32-bit wrap, per stream (SM-ID) | Packet Identifier per in-flight message; no stream position | `msgid` or timestamp; no exact position; pseudocode subtracts a `FUZZ_INTERVAL` and dedups | none beyond the mailbox | `last_event_id` per queue; event IDs "just a counter for the events a given queue has received" |
| 3 Opening | MAM: empty `<before/>` = newest page; `flip-page` to receive newest first | Retained message = last value per topic delivered on subscribe | `CHATHISTORY LATEST * 50` | Linked device: optional archive of all text + 45 days media (Signal) / recent chats (WhatsApp) | `POST /register` returns initial state + `queue_id` + `last_event_id` atomically |
| 4 History | MAM pages by archive UID; `complete='true'` on last page | none | `BEFORE`/`AFTER`/`AROUND`/`BETWEEN`; `chathistory-end` tag | none after linking (new only) | `GET /messages` with `anchor` (`newest`, `first_unread`, id) and `found_newest`/`found_oldest` promises |
| 5 Live under loss | TCP; acks requested with `<r/>` at any time | TCP; QoS1 at-least-once, QoS2 exactly-once; resend ONLY on reconnect | TCP | — | HTTP long poll |
| 6 Drop/resume | `<resume previd h>` → `<resumed h>`; both re-send unhandled; timeout → `item-not-found`, rebind | Clean Start=0 + Session Expiry Interval; Session Present flag; server resends unacked QoS>0 | Re-query by timestamp window | Mailbox held up to 45 days (Signal) | Queue GC after 10 min idle → `BAD_EVENT_QUEUE_ID` → client restarts like a cold start |
| 7 Demand | none | Subscriptions only | none | none | `narrow`s for fetch; not for the event queue |
| 8 Own input | stanza `id` helps "weeding out duplicate stanzas" | Packet Identifier | `label` tag echoed; `echo-message` | client fanout | Client gets its own events back like any client |
| 9 Many devices | Carbons copy to all resources; MAM stores one copy | Shared subscriptions | Bouncer with labels routes replies to the right client | WhatsApp dropped phone-as-source; server keeps account→device map | One queue per client; every client receives every event, including the sender's |
| 10 Stored where | Server archive; stream state for a timeout | Server session state incl. pending QoS1/2 | Server or bouncer | Server holds undelivered only | Queues in memory (saved to disk on restart) |
| 11 Numbers | — | — | — | Text history "usually fit in just a few megabytes after compression" (Signal) | Heartbeat every ~45 s for NATs that kill idle 60 s connections |
| 12 Known failures | MAM sync races live delivery: "potential to cause duplicated messages. Resolving this is beyond the scope" | No ordering beyond a connection; nothing about history | No global order across servers; clock skew | WhatsApp: companions "frequently get disconnected" when the phone was the source of truth | `apply_events` correctness is hard ("situations that it handles almost never happen") — solved with a generative test |

| # | Ably (realtime client spec) | Centrifugo |
|---|---|---|
| 1 Unit | Messages on named channels; optional `vcdiff` deltas against the previous message | Publications on channels |
| 2 Position | `connectionKey` per connection; `channelSerial` per channel; `msgSerial` for the client's own publishes | `(epoch, offset)` per channel stream; a new epoch means offsets restarted |
| 3 Opening | ATTACH; history read separately, `untilAttach` joins it exactly to the attach point | Subscribe returns the current epoch and top offset; app loads state after reading the position |
| 4 History | REST/realtime history pages; `untilAttach` bound | History API over the same bounded stream (`limit`, `since`) |
| 5 Live under loss | Websocket (TCP); deltas need an unbroken base, a bad one forces re-attach (RTL18) | Websocket or others; "positioning" catches silent loss while connected (code 2500) |
| 6 Drop/resume | Resume with `connectionKey`; server keeps state ~120 s (`connectionStateTtl`); per channel `RESUMED` true or false | Resubscribe with `(epoch, offset)`; `recovered: true` or `false`, never partial; at most 300 publications by default |
| 7 Demand | Channel attach/detach only | Subscriptions only |
| 8 Own input | `msgSerial` per publish, resent after a drop, server ignores duplicates; idempotent REST publish by message `id` | Not covered (app's own API) |
| 9 Many devices | Each connection has its own state; a recovery key can carry state to a new instance | Each client holds its own position; the server holds one stream per channel |
| 10 Stored where | Connection state on Ably for ~2 min; channel history if enabled | Memory, Redis or Postgres broker; "a cache, not your source of truth" |
| 11 Numbers | 120 s default state TTL (spec default) | 300 publications default recovery cap |
| 12 Known failures | Partial continuity loss signalled late by an unsolicited ATTACHED (RTL12) | Built "for short disconnects ... not catching a client up after an hour offline" |

Added systems and why:
- **matrix-rust-sdk event cache (Element X)**: the best public model of a client cache with gaps stored as first-class rows. Covered under Matrix.
- **Telegram live drafts (bot "live response streaming", 2025-26)**: Telegram's own answer to streaming LLM text to a phone. Directly our problem. Covered under Telegram.
- **Telegram Desktop and TDLib client code**: concrete preload numbers.
- **Ably and Centrifugo** (added on the challenger's review): per-connection recovery with offsets and epochs, an explicit yes/no on continuity, and little state per receiver. See §5.
- Deep systems are Matrix, Telegram and Discord, as three ways to represent and repair a gap (§4 opening). Zulip moved to short notes (§7), but its snapshot-plus-replay rule is kept.


## 2. Deep section A: Matrix sync, sliding sync, and why the first design was replaced

### v3 `/sync`: a gap is a first-class answer
SOURCE (https://spec.matrix.org/latest/client-server-api/, "Syncing"): "if a large number of events arrive between calls to /sync, a “limited” timeline is returned, containing only the most recent message events. A state “delta” is also returned, summarising any state changes in the omitted part of the timeline. The client may therefore end up with “gaps” in its knowledge of the message timeline. The client can fill these gaps using the /rooms/{roomId}/messages API."
- The server decides to skip ahead to the newest events, names the hole with `prev_batch`, and sends a state summary for the skipped part. The client fills the hole later, on demand. INFERRED: this is "time to usable before completeness", the opposite of Telegram's forward catch-up.

### The client stores the gap (matrix-rust-sdk, Element X)
OBSERVED (`crates/matrix-sdk-sqlite/migrations/event_cache_store/006_events.sql`, https://github.com/matrix-org/matrix-rust-sdk): `linked_chunks` has `"type" TEXT CHECK("type" IN ('E', 'G'))` ("E for events, G for gaps"); `gaps` stores `prev_token`. OBSERVED (`crates/matrix-sdk-base/src/event_cache/mod.rs`): `pub struct Gap { pub token: String }`, "The token to use in the pagination query as the `from` parameter".
SOURCE (DeepWiki, matrix-org/matrix-rust-sdk, read but not line-verified): sync and back-pagination both pass through `filter_duplicate_events`; back-pagination replaces the gap chunk with events plus, if more remain, a new gap.
INFERRED: a held timeline is a linked list of runs of events and named holes. "Complete up to here" is then a property of each run, not one mark at the tail.

### MSC3575 (sliding sync v1): what it tried
SOURCE (https://github.com/matrix-org/matrix-spec-proposals/blob/kegan/sync-v3/proposals/3575-sync.md):
- Goal: "Sync time should be independent of the number of rooms you are in."
- The client sends `lists` with `ranges` (e.g. `[[0,99]]`), `sort`, `timeline_limit`, `required_state`, plus `room_subscriptions` for rooms it has open.
- The server keeps the sorted list and sends `SYNC`/`INSERT`/`DELETE`/`INVALIDATE` operations on index positions so the client's copy of the window stays right.
- Connections are stateful with "sticky" parameters. Over HTTP long poll this needed three rules, e.g. "Long-polling Rule 1: do not send multiple concurrent sliding sync requests ... If a request is lost in transit, it can be impossible to know if it has been applied" and "Rule 3: the HTTP response you receive may not match the HTTP request you sent."
- `delta_token`: the client says what it already holds so a room re-entering the window is sent as a delta.
- "Note that clients will NOT be notified of any events or activity in rooms not in the sliding window." Room subscriptions and a notifications API were added to cover that.

### Why it was replaced (MSC4186, simplified sliding sync)
SOURCE (Matrix 2.0 post, https://matrix.org/blog/2023/09/matrix-2-0/):
- "the server doesn’t necessarily have all the data it needs to order the room list" (encrypted rooms).
- "the user experience on mobile of incrementally loading in room list entries from the server as the user scrolls around the list is simply not good enough, especially on bad connectivity - and the last thing we want to do is to design out support for bad connectivity".
- "if the network roundtrip time to your server is even 100ms ... you’re still going to end up showing a placeholders for a few frames".
- "the sliding sync implementation in matrix-rust-sdk has ended up maintaining an ‘all rooms’ list, which starts off syncing the roomlist details for the most recent N rooms, and then in the background expands to sync all the rest. At which point we’re not really sliding a window around any more: instead it’s more of a QoSed incremental sync."
SOURCE (Ivan Enderlin, Matrix Conference 2024 slides, https://2024.matrix.org/documents/talk_slides/LAB4%202024-09-21%2010_00%20Ivan%20Enderlin%20-%20Simplified%20Sliding%20Sync.pdf, text extracted with pdftotext):
- "Filtering the room list must be instantaneous ... Filtering moves on client-side".
- On server-side sorting via ops: "Super complex, incorrect by nature, and costly for the server = error-prone and inefficient. Remove ops entirely. Sorting moves client-side".
- "delta_token was never implemented"; "slow_get_all_rooms can be replaced by a growing range".
- "the proxy is too costly to run ... Bugs hide in features we may not need".
- Element X room-list state machine: Init → SettingUp (`0..=19`) → Running (growing range, batch 100) → on error Recovering (back to `0..=19`, then grow again). Separate connections: `conn_id` "room-list", "encryption", "notifications".
SOURCE (https://github.com/matrix-org/matrix-spec-proposals/blob/erikj/sss/proposals/4186-simplified-sliding-sync.md):
- A room is returned if it matches a rule and "has either never been sent to the client on that connection before, or there have been updates to the room since the last time it was sent". The server remembers, per connection, what it has sent.
- Ordering is fixed by the server (recent activity), no `sort` parameter; `bump_stamp` is returned so the client sorts locally.
- "Clients must only have a single active request in-flight at any time per connection ... the client MUST cancel the in-flight request". "The server cannot assume that a client has received a response until it receives a new request with the `pos` token set to the `pos` it returned". The next request acknowledges the last response.
- `timeline_limit` raised for a room → the server sends the latest N, possibly re-sending, flagged `expanded_timeline`. This preloads history for the top rooms in the same response.
- `limited` and `num_live` tell which timeline events are new and which are history.
- Admitted gap: "There is no specific way of detecting if there have been updates to more rooms than in the requested range." Clients use a heuristic.
- Admitted alternative: a `page_size` where the server decides how much to send, "should be explored separately".
- `M_UNKNOWN_POS` when the server expires a connection, including "because the server thinks it would be faster for the client to start from scratch".

INFERRED, for us:
- What survived: the client names what it is looking at, either a specific thing (subscription) or the top N of a server-ordered list (range). The server sends changed things only, and remembers per connection what it has sent.
- What died: the server keeping a sorted window and sending index operations; sticky request state; the client telling the server what it holds (`delta_token`).
- The owner's "optimistic loading with demand intent" is what Element X converged on: load the visible few now, then the rest in the background in priority order. Do not wait for a scroll to ask.

## 3. Deep section B: Telegram, the most complete gap protocol, and live drafts

### Positions and gaps
SOURCE (https://core.telegram.org/api/updates):
- "Each event related to a message box ... is identified by a unique auto-incremented pts". "Each channel and supergroup has its message box and its event sequence", while private chats and basic groups share one per account.
- Rule: "If local_pts + pts_count === pts, the update can be applied. If local_pts + pts_count > pts, the update was already applied, and must be ignored. If local_pts + pts_count < pts, there's an update gap that must be filled."
- "it may be useful to wait up to 0.5 seconds in this situation, as the missing updates may have been simply reordered by the server". INFERRED: the same patience applies to datagrams over QUIC.
- Gap fill: `updates.getDifference` / `getChannelDifference` with the stored pts. Large differences come back in slices with `intermediate_state` or `final` unset, and the client repeats. Recommended page limits: "10-100 for channels and 1000-10000 otherwise".
- On startup only `getDifference` is called. It returns `updateChannelTooLong` for channels that need catching up, so channels are caught up lazily, not all at once.
- Bounded resume: boxes have a fixed size ("100000 for channels and 5000000 for the common message box"). Older pts → `differenceTooLong`, then "re-fetching the latest state ... and filling any gaps in older messages manually".
- Gaps in held history: keep "known message ID ranges that do not contain gaps using a data structure like a segment tree". When scrolling into a hole, fill it with `messages.getMessages` (up to 200 IDs per call). Returned `messageEmpty` placeholders mean "deleted", so the range becomes complete.
- Demand: "clients ... should also additionally invoke updates.getChannelDifference periodically for channels and supergroups the user is currently viewing", every `timeout` seconds, and "limit to 10" such channels. TDLib `openChat` (OBSERVED td_api.tl line ~14904): "in supergroups and channels, all updates are received only for opened chats".
- Many devices: every session of an account shares the same pts sequence and keeps its own local copy. The server needs no per-device replay buffer beyond the box.

### The answer is on the stream: `updateMessageID`
SOURCE (same page): if a session is dropped between the call and the response, "the method call response is lost and cannot be recovered" and the client will "(wrongly) mark the message as not sent ... leading to two copies". Fix: `updateMessageID` (random_id → message id) "is delivered as a normal update, and even if the method response that generated it gets lost, it will eventually be re-delivered ... by updates.getDifference". `random_id` is stored by the server and never expires ("used random_ids stored by the server do not expire"), so a retried send returns the original message.
INFERRED: the confirmation of the person's own input must travel on the durable, positioned stream, not only as a reply. That is the exact case a phone dropping mid-request hits.

### Transport-level resend
SOURCE (https://core.telegram.org/mtproto/description): "the server will resend not-yet acknowledged content-related messages to a new connection if the current connection is closed and then re-opened". "The server may unilaterally forget any client sessions; clients should be able to handle this." Acks are batched: "if ... there is a large number of unacknowledged messages from the server (say, over 16), the client transmits a stand-alone acknowledgment" (https://core.telegram.org/mtproto/service_messages_about_messages).

### Live drafts: Telegram's design for streaming LLM text
SOURCE (https://core.telegram.org/api/bots/ai#live-response-streaming):
- "Live response streaming is implemented using live drafts, represented by the sendMessageTextDraftAction typing action". It is a typing action: unsequenced, no pts.
- "To update a live draft, simply send a new sendMessageTextDraftAction with the same random_id": each update carries the whole text so far, and clients animate `max(0, strlen(new) - strlen(prev))` new characters. Newest state wins.
- Expiry: "deleted automatically ... message_typing_draft_ttl seconds after they're received, or when receiving a normal message within the same chat". The final real message replaces the draft.
- Rate limits: "Max 20 calls in 5 seconds; Max 40 calls in 30 seconds" per peer. Batching is "every N generated UTF-8 chars or every M seconds, whichever comes first".
OBSERVED (TDLib td_api.tl, `updatePendingMessage`): "must be shown in the chat for at most getOption("pending_text_message_period") seconds, replace any other pending message with the same draft_id with animation, and be deleted whenever any incoming message ... is received", with `can_stop` and `updateStopMessageDraft`.
INFERRED: this is the brief's two-layer split (durable log plus a newest-state live edge) shipped by the messenger with the most experience on bad phone links. Telegram picked full-text snapshots over diffs and a few updates a second over 20 ms. The live edge is disposable and always superseded by a sequenced record.

### Client preloading (Telegram Desktop)
OBSERVED (https://github.com/telegramdesktop/tdesktop, `Telegram/SourceFiles/history/history_widget.cpp` lines 236-238, 5579-5582): `kMessagesPerPageFirst = 30`, `kMessagesPerPage = 50`, `kPreloadHeightsCount = 3; // when 3 screens to scroll left make a preload request`. Opening at an unread message loads around it (`offset = -loadCount / 2`). `getHistory` passes a `hash` of held IDs. SOURCE (https://core.telegram.org/api/offsets): "When the client passes a correct and up to date value, the API will return one of *NotModified constructors".

## 4. Deep section C: Discord, per-connection replay or start over

The three deep systems are three different ways to represent and repair a gap. INFERRED framing:
- **Matrix** names the hole and leaves it. The server skips to the newest events and hands over a token for the hole (`prev_batch`). The client stores the hole and fills it backwards when someone looks.
- **Telegram** forbids holes in the update stream. A per-data sequence (pts) shows a hole the moment it appears, and the client pages forward through it (`getDifference`) until it is closed. Only when the box has rolled past the client does it fall back to state plus ID-range repair.
- **Discord** replays a per-connection buffer. The client gives its last sequence number; the server replays what it sent on that connection, then marks the end with `RESUMED`. If the buffer is gone, the client throws everything away and starts over (IDENTIFY → READY). History comes separately over REST.

### Resume and its limits
SOURCE (https://github.com/discord/discord-api-docs/blob/main/developers/events/gateway.mdx):
- "cache the most recent non-null `s` value for heartbeats, and to pass when Resuming".
- Resume: "the Gateway will send the missed events in order, finishing with a Resumed event to signal event replay has finished and that all subsequent events will be new". That is an explicit "caught up" mark.
- Session lifetime: "the session will remain active and timeout after a few minutes". Too late gives Invalid Session and a full IDENTIFY (READY again).
- Zombie detection: no heartbeat ACK → reconnect and resume. The first heartbeat waits `heartbeat_interval * jitter` to spread reconnects.
- The sequence number is a property of the gateway session (`session_id`), not of a channel or guild. Two devices of one user have unrelated sequences. INFERRED: this is a delivery counter, not a position in the record. It cannot be used to fetch history and does not survive the session.

### Demand: active and passive, then ranges
- SOURCE (https://discord.com/blog/maxjourney-pushing-discords-limits-with-a-million-plus-online-users-in-a-single-server): "What if we didn't send them everything until they clicked in? ... We called this a "passive" connection ... around 90% of user-guild connections in large servers were passive".
- SOURCE (https://discord.com/blog/how-discord-reduced-websocket-traffic-by-40-percent): passive v1 sent "all of the channels, members, or members in voice, even if only a single element changed", about "30% of our gateway traffic" though dispatches were "around 2%". V2 "only sends the delta of what's changed since the last update": 35% → 5% of gateway bandwidth.
- SOURCE (community reverse-engineered docs, not Discord's own: https://docs.discord.food/gateway/gateway-events and https://github.com/discord-userdoccers/discord-userdoccers/issues/191): the user client subscribes per guild with `channels: {channel_id: [ranges]}` for the member list (op 14, now op 37 "Guild Subscriptions Bulk"). Member data is sent "only for members they are subscribed to". READY omits `lazy_private_channels` "because they were already in client state cache".

### Failures and history
- SOURCE (https://discord.com/blog/behind-the-scenes-of-the-3-25-26-voice-outage): a config change dropped 17% of sessions at once; the resumptions hit session-start rate limits that "hadn't yet been re-tuned".
- SOURCE (https://github.com/discord/discord-api-docs/blob/main/developers/resources/message.mdx): history is a separate REST read, `GET /channels/{id}/messages`, "from newest to oldest", with `before`, `after` or `around` (mutually exclusive). Discord has no published rule for stitching a REST page to the live gateway stream (UNRESOLVED; query noted in section 11).

## 5. Per-connection recovery with offsets and epochs: Ably and Centrifugo

Both keep a short per-channel stream on the server and let a returning client name where it was. Both say plainly when continuity was not kept.

### Centrifugo
SOURCE (https://github.com/centrifugal/centrifugal.dev/blob/main/docs/server/history_and_recovery.md):
- Position is a pair. "`offset` — an incremental `uint64` stamped on each publication". "`epoch` — an arbitrary string identifying *this particular* stream ... after that, offsets start over ... A changed epoch is Centrifugo's way of saying "this is not the stream you were reading", so a stale offset is never trusted." This is the brief's "writer epoch plus count".
- Bounded window: `history_size` and `history_ttl`. "History is a cache, not your source of truth".
- Recovery: "On resubscribe, the SDK sends back the last seen `epoch` and `offset`". The server checks "is this the same stream (epoch matches), and is the gap fully present in history". Missed publications "come back in the subscribe reply — in order and deduplicated".
- Explicit outcome: "Centrifugo never delivers a *partial* recovery. If it can't prove the client's view can be made whole, it says so with `recovered: false`". "`wasRecovering: true` with `recovered: false` is the meaningful "I tried to catch up but couldn't — reload from the backend" signal".
- Detecting loss while still connected ("positioning"): the server "periodically checks each client's position against the stream top". On a possible gap it unsubscribes with code `2500` ("insufficient state"), and the client resubscribes and recovers.
- Two modes: `stream` replays every missed publication; `cache` delivers "only the single latest publication" for channels where "each publication is a complete snapshot of state". That is newest-state-wins as a named option.
- Snapshot plus stream, without a race: "read the stream position **first**, then load your data, and return the position so the SDK subscribes from exactly there". This is Zulip's subscribe-before-read rule in another form.
- Limits: "recovery is built for short disconnects — surviving a reconnect storm, not catching a client up after an hour offline". `recovery_max_publication_limit` defaults to 300. "Tolerate duplicates."
- State kept per receiver: only the client's `(epoch, offset)` per channel, held by the client. The server keeps the per-channel stream, not per-client buffers. INFERRED.

### Ably
SOURCE (Ably client library specification, https://github.com/ably/specification/blob/main/specifications/features.md):
- Connection resume (RTN15b): the client reconnects with `resume` set to the `connectionKey` from the last CONNECTED. Success is the same `connectionId` with no error (RTN15c6). Failure is a new `connectionId` with an `error`, and the client resets its publish counter `msgSerial` to 0 (RTN15c7).
- Window: `connectionStateTtl` "default 120s" (DF1a). After that the client goes to SUSPENDED. The client "always attempts a resume on reconnecting and lets the server decide whether continuity can be preserved".
- Continuity per channel: each channel tracks a `channelSerial` from every message (RTL15b). The re-ATTACH sends it (RTL4c1). The ATTACHED reply carries a `RESUMED` flag: when true "there has been no loss of message continuity" (RTL2f). An unsolicited ATTACHED with `resumed` false signals "a partial loss of message continuity on that channel" (RTL12).
- Stitching history to live (RTL10b): history with `untilAttach` "will only retrieve messages prior to the moment that the channel was attached or emitted an `UPDATE` indicating loss of continuity", using the `attachSerial`. This is the cleanest published rule for joining an older page to a live stream without a gap or overlap.
- Recovery across a page reload or process restart (RTN16): `createRecoveryKey` packs the `connectionKey`, current `msgSerial` and every channel's `channelSerial` (RTN16g). A new instance passes it as `recover` once.
- Deltas: messages may be `vcdiff` deltas against the previous message on the channel. If one fails to decode, "it makes it impossible for a client to apply subsequent deltas", so the client discards it and re-attaches from the last good `channelSerial` (RTL18). INFERRED: this is the price of live text sent as a difference: one lost or bad base needs a repair round trip.
- Publishing (RTN7b, RTN19a): every outgoing message carries a serially incrementing `msgSerial`. After a transport drop the client "must therefore resend any ProtocolMessage that is awaiting an ACK/NACK ... The Ably service is responsible for keeping track of messages, ignoring duplicates". After a successful resume the resend keeps the same `msgSerial`; after a failed one it gets a new serial (RTN19a2).
- State kept per receiver: server-side connection state for about 2 minutes, plus per-channel serials held by the client. INFERRED.

INFERRED, for us: Ably and Centrifugo show a cheap middle layer between Discord's per-connection buffer and Telegram's durable per-data log. A short per-stream window addressed by `(epoch, offset)` serves many clients without per-client buffers. A per-channel yes/no on continuity (`recovered`, `RESUMED`) tells the client exactly when to fall back to a page read.

## 6. Acknowledge the live stream, or read the archive: XMPP XEP-0198 and XEP-0313

XMPP splits the two problems into two protocols, and the seam between them is where it fails. INFERRED.

### XEP-0198, acknowledging the live stream
SOURCE (https://xmpp.org/extensions/xep-0198.html):
- Each side counts stanzas it has handled (`h`), 32-bit, wrapping; either side can ack at any time; "The sender does not need to wait for an ack to continue sending".
- On resume the client sends `<resume previd h>` and the server answers `<resumed h>`. "The sequence values are carried over" and both sides "re-send ... any stanzas that are still marked as unhandled". After resume the client "SHOULD NOT request the roster" because missed changes are replayed.
- Expiry: if the old session timed out the server returns `item-not-found`. It "MAY also include a 'h' attribute indicating the number of stanzas received before the timeout", so the client at least learns which of its own sends arrived.
- Failure admitted: "Because unacknowledged stanzas might have been received by the other party, resending them might result in duplicates; there is no way to prevent such a result in this protocol".
- 3.0 simplification: "removed acking per number of stanzas exchanged because either entity can request an ack at any time".

### XEP-0313, reading the archive
SOURCE (https://xmpp.org/extensions/xep-0313.html):
- Newest page via an empty `<before/>`; `complete='true'` on the last page; `flip-page` so a client can "display the newest messages first". Archive IDs are opaque and never reused.
- Live messages carry a `<stanza-id>` naming their archive ID, so a live message can be placed in the archive order.
- Admitted race: "because this protocol is detached from normal routing of messages, it is possible that a client will receive messages while trying to synchronize, which has the potential to cause duplicated messages. Resolving this is beyond the scope of this specification".

INFERRED: XEP-0198 answers "what did this link deliver", and its counter dies with the session. XEP-0313 answers "what is in the record", with IDs that last. Nothing ties a live stanza count to an archive position. Our design needs both questions answered by one position, or at least a rule like Ably's `untilAttach` joining them.

## 7. Short notes on the rest

- **Slack** (one pass): the lazy client of 2017 fetches messages only for the channel in view: "If you don’t need it, don’t fetch it!". One `users.counts` call lights up every unread badge. It then prefetches in order DMs → group DMs → mentions → unreads, sorted by frecency (https://slack.engineering/making-slack-faster-by-being-lazy/). Flannel, an edge cache, "foresees data that will be requested next and pushes data proactively": it sends a mentioned user's profile just before the message (https://slack.engineering/flannel-an-application-level-edge-cache-to-make-slack-scale/). Presence goes only to users on screen (https://slack.engineering/real-time-messaging/). No public description of client resume or gap repair (UNRESOLVED).
- **IRCv3** (one pass): `chathistory` has `LATEST`/`BEFORE`/`AFTER`/`AROUND`/`BETWEEN` and a `chathistory-end` tag. Gap fill uses timestamps minus a `FUZZ_INTERVAL`, plus dedup by `msgid`. To avoid duplicates when joining, "a client could ignore messages relayed to the channel until the CHATHISTORY reply batch is complete", and "there is no well-defined global linear ordering of messages" (https://github.com/ircv3/ircv3-specifications/blob/master/extensions/chathistory.md). `labeled-response` repeats a client-chosen `label` on exactly one logical reply, so "bouncers with multiple connected clients" can route answers (https://github.com/ircv3/ircv3-specifications/blob/master/extensions/labeled-response.md).
- **MQTT 5**: session expiry, and delivered versus processed (https://docs.oasis-open.org/mqtt/mqtt/v5.0/os/mqtt-v5.0-os.html).
  - Session expiry: "If it is set to 0, or is absent, the Session ends when the Network Connection is closed. If the Session Expiry Interval is 0xFFFFFFFF (UINT_MAX), the Session does not expire." The client learns whether the old session survived from the Session Present flag in CONNACK.
  - Delivered versus processed: QoS 1, "the receiver MUST respond with a PUBACK packet ... having accepted ownership of the Application Message". The receiver "does not need to complete delivery of the Application Message before sending the PUBACK". "When its original sender receives the PUBACK packet, ownership of the Application Message is transferred to the receiver."
  - INFERRED: an MQTT ack (like a QUIC ACK) means "the next hop now holds it", not "the application applied it". A sender that must know a prompt was applied needs an application-level confirmation carrying a position. That is what Telegram's `updateMessageID` and Matrix's `transaction_id` are.
- **Zulip** (consistency of a snapshot with live events; SOURCE https://github.com/zulip/zulip/blob/main/docs/subsystems/events-system.md):
  - "it is thus nearly impossible to do all of those things together atomically. So instead, we use a more complicated algorithm that can produce the atomic result from non-atomic subroutines": create the event queue; fetch state non-atomically; fetch events queued since; "applies" them to the state.
  - `last_event_id` acknowledges by the next request, so nothing is lost when a response is dropped.
  - Queues are garbage-collected after 10 minutes idle; then the client "should just restart ... Since clients have to implement their startup process anyway, this approach adds minimal technical complexity".
  - Correctness of `apply_events` is tested by comparing "stale state + events" with "fresh state" for every action.
  - Pages promise `found_newest` / `found_oldest`.
- **WhatsApp multi-device** (https://engineering.fb.com/2021/07/14/security/whatsapp-multi-device/, via WebFetch summary): the phone was "the source of truth" and companions "frequently get disconnected". The new design fans out per device from the sending client, bundles recent history as an encrypted blob for a new companion, and keeps an encrypted app-state copy on the server.
- **Signal linked devices** (https://signal.org/blog/a-synchronized-start-for-linked-devices/): optional one-time archive transfer ("all message history ... single transferable archive", last 45 days of media); attachments fetched on demand by pointer. How messages that arrive during the transfer are merged is not stated (UNRESOLVED).

## 8. Family-level answers

### Ideas that most apply to the brief (with sources)
1. **Gaps are data, not errors.** Matrix returns `limited` + `prev_batch` and the Rust SDK stores gap rows beside event runs (OBSERVED schema). Telegram tracks gap-free ID ranges. MAM and IRCv3 mark the end of history (`complete`, `chathistory-end`). Zulip promises `found_newest`/`found_oldest`. For us: the held copy of a session is runs of events with named holes, and every page answer says whether it reaches the newest and the oldest end. One "complete up to here" mark at the tail is not enough once pages are loaded around an anchor.
2. **The answer must sit on the stream's positions, and the reader must subscribe before it reads.** Zulip's register → fetch → replay-queued-events; Telegram's own-send confirmation (`updateMessageID`) delivered on the positioned stream; Discord's `RESUMED` marker. Counter-examples: XMPP MAM and IRCv3, which admit duplicates or race windows because history is "detached from normal routing".
3. **Demand names things and the top of a server-ordered list; the background fills the rest in priority order.** Sliding sync survived as "subscriptions + growing range, server remembers what it sent". Its server-maintained sorted window with index ops was removed as "incorrect by nature". Element X, Slack (DMs → mentions → unreads by frecency) and Telegram (3 screens ahead) all prefetch ahead of the user instead of waiting for the scroll, because round trips on mobile show as placeholders. Discord's active/passive split: everything for what is open, periodic deltas (not snapshots) for the rest.
4. **The live edge is disposable state superseded by a record.** Telegram live drafts: full-text, unsequenced, TTL'd, replaced by the real message, a few updates per second. MQTT retained is newest-value-per-topic. Centrifugo `cache` recovery mode delivers only the latest publication. Ably's `vcdiff` deltas show the cost of the other choice: one bad base forces a re-attach (RTL18).
5. **Position = (epoch, offset), and recovery answers yes or no per stream, never partly.** Centrifugo: "A changed epoch is Centrifugo's way of saying "this is not the stream you were reading"" and "never delivers a *partial* recovery". Ably: per-channel `RESUMED` flag, and `untilAttach` to join a history page exactly to the live attach point. This is the brief's writer epoch plus count, with the missing pieces: a per-stream continuity flag and a rule for stitching a page to the live tail.

### Strongest design in the family for a terrible link, and its cost
INFERRED from the sources above: **Telegram's** design.
- Per-data-object sequence numbers (pts per box) shared by all of an account's devices.
- Exact gap detection with a 0.5 s reorder wait, and paged forward catch-up (`getDifference` slices).
- Lazy per-channel catch-up triggered by the server (`updateChannelTooLong`), not all at once.
- A bounded box with an explicit "too long, re-read state" fallback.
- Idempotent sends (`random_id`, kept forever) whose confirmation rides the stream.
- Gap-free range tracking for history, and a cheap `hash` → NotModified for pages already held.
- Costs: the client must keep a local database and a gap-range structure; every update type needs pts bookkeeping; the server must keep bounded per-box logs and a `random_id` table forever. Forward catch-up is complete but slow after long absence; Matrix's "jump to newest, leave a gap" is faster to usable. A good design probably needs both: forward catch-up for the session in view if it is short, else jump to newest plus a gap.

### Dead ends for us, with evidence
- **Server-maintained sorted windows with index operations** (MSC3575 ops; Discord's member list still does it): "Super complex, incorrect by nature, and costly for the server" (Enderlin 2024). Our session list is small. INFERRED: sorting and filtering belong on the client.
- **Waiting for scroll to fetch on a high-latency link**: "simply not good enough, especially on bad connectivity" (Matrix 2.0 post).
- **The client telling the server what it holds as one token** (`delta_token`): specified, "never implemented". MSC4186 instead has the server remember per connection what it sent. INFERRED: where the router can remember per client, that is simpler; where the client holds a cache across connections, a per-page hash (Telegram) is the proven small form.
- **History sync detached from the live stream** (XMPP MAM, IRCv3 timestamps with fuzz): admitted duplicates and races.
- **Per-connection replay buffers as the only resume mechanism** (XEP-0198, MQTT sessions, Discord RESUME, Zulip queues, Ably's ~120 s connection state, Centrifugo "built for short disconnects"): all expire in minutes and fall back to a full re-read. INFERRED: fine as a fast path, wrong as the record. A phone that sleeps for an hour needs a position in a durable per-session log (Telegram pts, Matrix tokens).
- **E2E history archive transfer** (Signal, WhatsApp): solves "server must not see history", a constraint we do not have; the Router already holds the record.
- **Full periodic snapshots for things not in view** (Discord passive v1): 30-35% of bandwidth for 2% of dispatches.

### What the brief or the Lead's proposal has wrong or missing
1. **Two kinds of position, and the proposal names only one.** Per-connection counters (Discord `s`, XEP-0198 `h`, MQTT packet IDs, Zulip queue IDs) are about what the link delivered. Per-data positions (Telegram pts, Matrix tokens) are about the record. The proposal's "writer epoch plus count" is per-data. That is right for many devices: Telegram shares one pts sequence across all of an account's sessions. The proposal still needs a per-link ack for in-flight datagrams and stream data, and the two must not be confused. INFERRED.
2. **Gaps in the middle are missing.** "Read from a position, ending in a complete-up-to-here mark" covers forward catch-up only. With demand paging (open at newest, or around an unread anchor), the client holds islands. Matrix and Telegram both store named holes. Without them a resumed client cannot tell "nothing happened here" from "never fetched". Evidence: §2, §3.
3. **Reconnect after long absence needs a choice and the proposal does not make it.** Forward replay (Telegram `getDifference`, Discord RESUME) or jump to newest with a gap (Matrix `limited`). Every system has a bounded window and an explicit "too far back" answer (`differenceTooLong`, `M_UNKNOWN_POS`, Invalid Session, `item-not-found`, `BAD_EVENT_QUEUE_ID`, Session Present = 0). The proposal names neither the bound nor the fallback.
4. **Own-input confirmation must ride the positioned stream.** Telegram learned this the hard way (duplicate "not sent" messages). Matrix returns `transaction_id` only to the sending device. Discord dedups with `enforce_nonce`. The brief does not say how a prompt typed on the phone and confirmed while the phone was offline is matched up later. Detail and a proposed rule set in §10: a client-chosen id saved before the first send, deduplicated by the Router for longer than any offline period, and confirmed on the session log.
5. **Demand should drive the background order, not gate the fetch.** Element X, Slack and Telegram Desktop prefetch ahead. Matrix explicitly regretted scroll-driven loading on bad links. The "speculative" tier in the proposal is right; the evidence says to make it the default for list-level metadata (all sessions' summaries) and reserve demand for heavy content.
6. **Non-viewed sessions should get deltas, not nothing and not snapshots.** Discord passive v2. The brief's catch-up of "five other sessions" should send changed summaries only.
7. **Reconnect storms.** Discord 2026 (17% of sessions at once) and Slack (Flannel built partly for this). With many clients through Central, a Central restart is a storm. Jittered first heartbeat (Discord), cache affinity at the edge (Flannel). Not in the brief.
8. **Live text cadence.** Telegram streams LLM drafts at most 20 updates per 5 s per chat, as full text, and it works on phones. The brief measures 20 ms datagrams. INFERRED: the owner should know the incumbent runs about 50x coarser. Diff-from-confirmed saves bytes; full text is idempotent and needs no ack bookkeeping. On a 256 KiB/s link a few-KB draft four times a second is affordable, so the cheaper design to build may be enough.
9. **A push notification is not part of the sync path** (§9). Apple keeps one per app, delivers background pushes "two or three per hour" at best, and gives 30 seconds. FCM demotes high-priority pushes that show no notification. The brief's "any device" includes phones that spend most of their time suspended. They will always return through the resume path, usually after the per-connection window has expired.

## 9. Handback: phone operating systems

What the phone allows a suspended app to do, and what a push notification may and may not stand in for. Quotes are from Apple's and Google's own documentation unless marked.

### iOS
- Leaving the foreground (SOURCE https://developer.apple.com/documentation/uikit/extending-your-app-s-background-execution-time): "That method has five seconds to perform any tasks and return. Shortly after that method returns, the system puts your app into the suspended state." More time is available through `beginBackgroundTask`, and "If you don’t end your tasks in a timely manner, the system terminates your app."
- Background ("silent") push (SOURCE https://developer.apple.com/documentation/usernotifications/pushing-background-updates-to-your-app):
  - "The system treats background notifications as low priority: you can use them to refresh your app’s content, but the system doesn’t guarantee their delivery."
  - "don’t try to send more than two or three per hour".
  - "When the system receives a new background notification, it discards the older notification and only holds the newest one. If something force quits or kills the app, the system discards the held notification."
  - "Your app has 30 seconds to perform any tasks and call the provided completion handler."
- Alert push with a notification service extension (SOURCE https://developer.apple.com/documentation/usernotifications/modifying-content-in-newly-delivered-notifications): the extension may "Decrypt data sent in an encrypted format" or "Update the notification’s content". It "has only about 30 seconds". It runs only if the payload has `mutable-content` 1 and an alert; "If alerts are disabled for your app ... the extension isn’t employed."
- APNs itself (SOURCE https://developer.apple.com/documentation/usernotifications/sending-notification-requests-to-apns):
  - "As a best-effort service, APNs may reorder notifications".
  - "APNs stores only one notification per bundle ID ... In most cases, the latest notification is stored."
  - Undelivered notifications are kept "for 30 days or less".
  - The payload is "limited to a maximum size of 4 KB (4096 bytes)".

### Android
- Doze (SOURCE https://developer.android.com/training/monitoring-device-state/doze-standby):
  - Restrictions: "Suspends network access. Ignores wake locks. Defers standard AlarmManager alarms".
  - "Periodically, the system exits Doze for a brief time ... During this maintenance window, the system runs all pending syncs, jobs, and alarms, and lets apps access the network." "Over time, the system schedules maintenance windows less frequently".
  - Google's advice against holding your own connection: "if your app requires messaging integration with a backend service, we strongly recommend you use FCM if possible, rather than maintaining your own persistent network connection."
  - FCM in Doze: "the system delivers the message and gives the app temporary access to network services and partial wakelocks, then returns the device or app to the idle state."
- FCM priority (SOURCE https://firebase.google.com/docs/cloud-messaging/android-message-priority):
  - Normal priority "may be delayed to conserve battery until the device exits doze".
  - High priority may "wake a sleeping device ... and to run some limited processing (including very limited network access)". It "generally should result in user interaction".
  - Processing time is "several seconds", and "only expected to be long enough to immediately render a notification". Longer work goes to WorkManager.
  - Deprioritization: "If FCM detects a pattern in which messages don't result in user-facing notifications, your messages may be deprioritized to normal priority". FCM judges this on "7 days of message behavior ... independently for every instance of your application".
  - Doze page: "Don't use RemoteNotification ... When a notification definitely won't be shown" or "For immediate delivery of messages that only update app state". Use `BackgroundSync` messages, which "are intentionally low priority and may be delayed or throttled".

### Browsers
SOURCE (https://developer.chrome.com/docs/web-platform/page-lifecycle-api):
- Frozen: "the browser suspends execution of freezable tasks ... This means things like JavaScript timers and fetch callbacks don't run."
- Discarded: "unloaded by the browser in order to conserve resources. No tasks, event callbacks, or JavaScript of any kind can run in this state". The tab "is usually visible to the user even though the page is gone". A reloaded page can check `document.wasDiscarded`.
- The same page lists open Web Socket and IndexedDB connections among the things to close when freezing (OBSERVED in the page text, lines on "Web Socket connections" and "IndexedDB connections").

### How the chat apps learn of changes while suspended
- **Telegram** (SOURCE https://core.telegram.org/api/push-updates): the client registers a push token (`account.registerDevice`) and should repeat it "at least once every 24 hours". Payloads can be MTProto-encrypted with a key the client supplies. For the bare "Simple push" type: "upon receiving such a notification, clients should connect to the MTProto API and fetch updates", and "just treat each distinct request as a signal that a new message is waiting to be fetched via MTProto".
- **Matrix** (SOURCE https://spec.matrix.org/latest/push-gateway-api/): a pusher may ask for `"format": "event_id_only"`, where "only the event_id, room_id, counts, and devices are required". The push gateway must deduplicate by `event_id` "to avoid retries of this HTTP API causing duplicate alerts", while count updates "should be idempotent". Element X then runs a separate sliding sync connection with `conn_id` "notifications" to fetch the event (SOURCE talk slides, section 2).
- **Signal** (OBSERVED Signal-Server `push/APNSender.java` lines 41-49 and `push/FcmSender.java` lines 93-118, https://github.com/signalapp/Signal-Server):
  - The urgent iOS push is a placeholder alert, `.setMutableContent(true).setLocalizedAlertMessage("APN_Message")`, so the service extension can fetch, decrypt and replace it.
  - The non-urgent one is `.setContentAvailable(true)` with nothing else.
  - On Android the data key is `newMessageAlert` with no message data; urgent uses `AndroidConfig.Priority.HIGH`, otherwise `NORMAL`.
  - Signal's TTL is 30 days, matching APNs storage.

### What a push may and may not stand in for (INFERRED from the above)
- A push is a doorbell, not a delivery. Apple keeps one per app and may drop or reorder it. FCM demotes high-priority pushes that do not show a notification. Both give seconds to tens of seconds of run time.
- So a push can mean "something changed, come and look", and can carry enough to show one notification. Telegram and Matrix send identifiers and counts, which are idempotent.
- A push cannot carry the record, keep order, or count as a position. Every system above treats the stream (getDifference, sync, websocket fetch) as the truth after a wake.
- For us, a phone needs a durable position to resume from after hours asleep; a per-connection buffer that lasts minutes will have expired. A push for "agent needs your input" could carry a session id and a position so the 30-second window is spent on one targeted fetch.
- Silent background refresh on iOS is limited to "two or three per hour". It cannot keep a phone's copy of a busy session current; the catch-up must be fast when the app opens.

## 10. Handback: the person's own input

How a sent message is shown before confirmation, matched to its confirmed form, and retried without duplicates when the acknowledgement is lost.

| | Matrix | Telegram | Discord | Ably (for comparison) |
|---|---|---|---|---|
| Client id for a send | `txnId` in the PUT path | `random_id` (64-bit) on the method | `nonce` (≤ 25 chars) | `msgSerial` per connection; message `id` for REST |
| Dedup scope and lifetime | "a single device, and a single HTTP endpoint"; same `txnId` after a token refresh "will be assumed to be a duplicate". No stated expiry | Per peer, per account, any session, forever: "used random_ids stored by the server do not expire" | Same author, "the past few minutes", only if `enforce_nonce` | Server ignores duplicate resends after a drop |
| Retry result | "the same HTTP response code and content as the original request", i.e. the original `event_id` | Returns the earlier message; `RANDOM_ID_DUPLICATE` if the first is still in flight | Returns the existing message | ACK for the original |
| How the confirmed form is matched | `unsigned.transaction_id` on the event, "if the client being given the event is the same one which sent it" | `updateMessageID(id, random_id)` on the update stream, re-delivered by `getDifference` | `nonce` echoed in MESSAGE_CREATE | ACK counts by `msgSerial` |
| Shown before confirmation | Spec: "Messages SHOULD appear immediately ... This is referred to as “local echo”" | Client-side pending message (TDLib), not specified in the API doc | Client-side, not specified | n/a |

Sources:
- Matrix: https://spec.matrix.org/latest/client-server-api/ ("Transaction identifiers", "Local echo", `transaction_id` field).
- Telegram: https://core.telegram.org/api/updates ("updateMessageID updates").
- Discord: https://github.com/discord/discord-api-docs/blob/main/developers/resources/message.mdx.
- Ably: features.md RTN7b, RTN19a, RSL1k.

### Details that matter
- **Matrix, the remote-echo race.** SOURCE spec: "Clients unable to make use of the transaction ID are likely to experience flickering when the remote echo arrives on the event stream before the request to send the message completes. In that case the event arrives before the client has obtained an event ID, making it impossible to identify it as a remote echo." The live stream can beat the reply, so matching must use a client-chosen id, not a server one.
- **Matrix, Element X send queue.**
  - OBSERVED (`crates/matrix-sdk-sqlite/migrations/state_store/003_send_queue.sql`): `send_queue_events` keyed by `("room_id", "transaction_id")` with `content` and `wedged`. The id is fixed and saved before sending, so a retry after an app restart reuses it.
  - OBSERVED (`crates/matrix-sdk-ui/src/timeline/event_item/local.rs`): `EventSendState` is `NotSentYet { progress }`, `SendingFailed { error, is_recoverable }`, `Sent { event_id }`.
  - SOURCE (DeepWiki, not line-verified): the timeline swaps the local item for the remote one when the remote event's `transaction_id` matches. A failed request that cannot be retried is "wedged" and blocks later sends in that room, to keep order.
- **Telegram, why the confirmation rides the stream.** SOURCE: if a session is lost "in the lapse of time between a method call and the emission of a method response, the method call response is lost and cannot be recovered". The client would then "(wrongly) mark the message as not sent ... leading to two copies of the same message appearing in the chat". `updateMessageID` "is delivered as a normal update, and even if the method response that generated it gets lost, it will eventually be re-delivered ... by updates.getDifference".
- **Discord.** SOURCE: `nonce`: "Can be used to verify a message was sent ... Value will appear in the Message Create event". `enforce_nonce`: "If another message was created by the same author with the same nonce, that message will be returned and no new message will be created." The dedup window is minutes, so a retry after a long outage can duplicate (INFERRED).
- **XMPP** for contrast: "resending them might result in duplicates; there is no way to prevent such a result in this protocol". The stanza `id` only helps the recipient weed them out.
- **MQTT** for contrast: an ack means ownership moved to the next hop, not that the application processed it (section 7).

### INFERRED, for us
1. The client chooses the id for a prompt or a permission answer, and saves it with the text before the first send. A phone can die mid-send.
2. The Router stores the id with the event it creates and refuses a second event for the same id. The dedup window must outlast the longest possible offline period; Telegram keeps it forever. Scope it to the session plus the sending device, as Matrix does.
3. The confirmation ("your input became event P in session S") travels on the durable session log, carrying the client id. It is not only a reply on the request stream. A device that lost the reply still learns the result when it resumes.
4. The client shows the input at once, marked pending; replaces it in place when the logged event with its id arrives; and offers retry or discard when the send fails for good (Element X's three states).
5. With several devices on one session, only the sending device gets the id back, as Matrix does, so other devices simply see a new event.

## 11. Queries run (verbatim) and null results

Fetches (curl or WebFetch, primary sources):
- raw.githubusercontent.com/matrix-org/matrix-spec-proposals/kegan/sync-v3/proposals/3575-sync.md: read in full sections 1-360, 583-780, 1118-1200, 1412-1475.
- raw.githubusercontent.com/matrix-org/matrix-spec-proposals/erikj/sss/proposals/4186-simplified-sliding-sync.md: read 1-250, 440-500, 580-720.
- spec.matrix.org/latest/client-server-api/: Syncing section, Local echo, `transaction_id`.
- core.telegram.org/api/updates, /api/offsets, /api/bots/ai, /mtproto/description, /mtproto/service_messages_about_messages.
- raw.githubusercontent.com/tdlib/td/master/td/generate/scheme/td_api.tl (getChatHistory, openChat, viewMessages, updatePendingMessage).
- raw.githubusercontent.com/telegramdesktop/tdesktop/dev/Telegram/SourceFiles/history/history_widget.cpp (constants verified).
- raw.githubusercontent.com/discord/discord-api-docs/main/developers/events/gateway.mdx, .../resources/message.mdx.
- discord.com/blog/how-discord-reduced-websocket-traffic-by-40-percent (WebFetch summary with quotes).
- raw.githubusercontent.com/xsf/xeps/master/xep-0198.xml, xep-0313.xml.
- docs.oasis-open.org/mqtt/mqtt/v5.0/os/mqtt-v5.0-os.html.
- raw.githubusercontent.com/ircv3/ircv3-specifications/master/extensions/chathistory.md, labeled-response.md.
- raw.githubusercontent.com/zulip/zulip/main/docs/subsystems/events-system.md, zerver/openapi/zulip.yaml.
- engineering.fb.com/2021/07/14/security/whatsapp-multi-device/ (WebFetch summary).
- signal.org/blog/a-synchronized-start-for-linked-devices/ (WebFetch summary).
- slack.engineering/real-time-messaging/ (WebFetch summary).
- Matrix Conference 2024 slides PDF (pdftotext).
- matrix-rust-sdk: crates/matrix-sdk-base/src/event_cache/mod.rs; crates/matrix-sdk-sqlite/migrations/event_cache_store/{001_init,002_lease_locks,003_events,006_events}.sql.

- Second pass (challenger additions):
  - raw.githubusercontent.com/ably/specification/main/specifications/features.md (RTN7, RTN14e, RTN15, RTN16, RTN19, RTL2f, RTL4c1, RTL10b, RTL12, RTL15, RTL18, DF1a).
  - raw.githubusercontent.com/centrifugal/centrifugal.dev/main/docs/server/history_and_recovery.md.
  - developer.apple.com/tutorials/data/documentation/{usernotifications/pushing-background-updates-to-your-app, usernotifications/modifying-content-in-newly-delivered-notifications, usernotifications/sending-notification-requests-to-apns, uikit/extending-your-app-s-background-execution-time}.json (Apple's documentation JSON; text extracted by a script).
  - developer.android.com/training/monitoring-device-state/doze-standby; firebase.google.com/docs/cloud-messaging/android-message-priority; developer.chrome.com/docs/web-platform/page-lifecycle-api.
  - core.telegram.org/api/push-updates; spec.matrix.org/latest/push-gateway-api/.
  - Signal-Server: service/src/main/java/org/whispersystems/textsecuregcm/push/APNSender.java, FcmSender.java.
  - matrix-rust-sdk: crates/matrix-sdk-ui/src/timeline/event_item/local.rs; crates/matrix-sdk-sqlite/migrations/state_store/003_send_queue.sql.
  - Matrix spec "Transaction identifiers" section (from the downloaded client-server page).
  - MQTT 5 §3.1.2.11.2 Session Expiry Interval and §4.3.2 QoS 1 ownership.

Searches:
- perplexity_search "simplified sliding sync why MSC3575 list operations INSERT DELETE removed Element X sync proxy"
- perplexity_search "Discord engineering blog passive sessions websocket traffic reduced 40% zstandard" (domain discord.com)
- perplexity_search "Maxjourney Discord million online users single server guild member list lazy passive sessions"
- perplexity_search "slack.engineering Flannel application-level edge cache lazy loading rtm.start; Making Slack faster by being lazy"
- perplexity_search "Signal blog linked devices message history transfer synchronized start desktop" (domain signal.org)
- perplexity_search "discord userdoccers gateway "Update Guild Subscriptions" member list channels ranges lazy guilds"
- perplexity_search "Telegram Desktop or Telegram Android preload chat history when scrolling how many messages getHistory limit preload source code"
- DeepWiki matrix-org/matrix-rust-sdk: "How does the event cache represent a room timeline with gaps? ..."

- perplexity_search "Signal-Server push notification payload empty wake up client fetches messages websocket APNs FCM no message content" (only secondary sources; replaced by reading Signal-Server code)
- DeepWiki matrix-org/matrix-rust-sdk: "How does the send queue work: is the transaction id generated once and persisted before sending ..."

Null results:
- Matrix spec page via WebFetch: truncated at 100k characters, did not reach Syncing. Re-done with curl and grep.
- discord-api-docs path `docs/events/gateway.mdx`: 404; the right path is `developers/events/gateway.mdx`.
- Slack "Real-time Messaging" post: "doesn't describe reconnection behavior or how missed events are handled" and no sequence numbers. Slack client resume semantics: UNRESOLVED.
- Signal post: does not say how messages arriving during an archive transfer are merged. UNRESOLVED.
- WhatsApp post: no mechanics of app-state sync (no snapshots or mutation details).
- Discord RESUME buffer length: only "timeout after a few minutes" in official docs.
- Discord user-client lazy guild protocol: only community reverse-engineered docs; Discord does not document it.

- Apple BGAppRefreshTask and UNNotificationServiceExtension class pages: the JSON held almost no prose (384 and 2,846 characters); the guide pages above were used instead.
- Discord: no official rule for joining a REST history page to the gateway stream. Searched the gateway and message docs for "nonce", "before", "after" and resume text; nothing on stitching.
- Ably's prose docs (ably.com/docs/connect/states) were not fetched; the client library specification was used, which is normative but terse.

## 12. What I did not get to
- WhatsApp security whitepaper's app-state sync mechanism (mutations, snapshots, integrity hashes).
- Synapse's storage of sliding sync per-connection state (to confirm it survives restart).
- Zulip web client's handling of a `GET /messages` racing live events (the register path is covered; the message-list fetch path is not).
- Mattermost, Rocket.Chat, Rocket/Apple iMessage: not covered; low expected value against the above.
- Telegram Android preload numbers (only Desktop checked).
- XMPP XEP-0386 Bind 2 and XEP-0484 FAST, which claim to fix the MAM/live race on connect.
- Ably's server-side behaviour behind `RESUMED` false (what continuity it can and cannot keep, and why), beyond what the client spec states.
- Centrifugo's Postgres broker durability across restarts (whether the epoch survives).
- iOS PushKit/VoIP pushes and Live Activities (ActivityKit push updates), which may suit "agent is working" status better than notifications; not read.
- UnifiedPush and web push on iOS Safari limits.
