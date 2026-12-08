# Family: many clients and many machines meeting through a central service

Research helper ledger, 4 December 2026, revised the same evening to fold in the challenger's additions. Labels: OBSERVED (read the line or ran it), SOURCE (quoted, with URL or source number from the list at the end), INFERRED (mine), UNRESOLVED. iroh is not proposed anywhere here. "[S n]" and "[SOURCE n]" both mean source n in the numbered list near the end. "deep (n)" points to the depth sections below. In Appendix 1 the Rex row still mentions the login server under question 9; per the challenger it is an access mode and is treated only under access (question 4) in the main text.

The write-up is organised around three possible jobs for Central:
- **(A) Directory and rendezvous only.** Data goes end to end between device and machine. Best real example: Tailscale's coordination server. Rex's "home" host list on top of Tailscale is the same job at application level.
- **(B) Opaque packet relay.** Forwards encrypted packets it cannot read. Best real example: Tailscale DERP, whose server code I read. TURN and MASQUE CONNECT-UDP are the standards.
- **(C) Application relay.** Terminates connections and fans a session out. Best real examples: Centrifugo for positions and recovery, LiveKit for per-recipient scheduling, Matrix homeservers for asleep devices and federation, and Zed's collaboration server for restarts.

Rex's shared and login servers are access modes, not fan-out. They appear only under access (question 4).

```
(A)  device ──(directory, keys, introductions)── CENTRAL ──── machine
       └──────────── QUIC end to end, UDP, NAT traversal ───────┘

(B)  device ═══ one relay connection ═══ CENTRAL(opaque queue per recipient) ═══ machine 1
                                                                          ╚═══ machine 2

(C)  device ═══ one connection, terminated ═══ CENTRAL(session state, per-recipient position, priority) ═══ machines
```

## The five questions for each job

| Question | (A) Directory and rendezvous | (B) Opaque packet relay | (C) Application relay |
|---|---|---|---|
| 1. Phone behind carrier NAT, or UDP blocked | Direct often fails behind hard NAT or carrier NAT. Tailscale: "When direct connections fail (due to restrictive firewalls, CGNAT, or other network conditions), traffic falls back to DERP" [S35]. "All connections start as relayed through a DERP server, and Tailscale then tries to upgrade" [S36]. So A alone is not enough; it needs B as the fallback. | Built for this, but every UDP-blocked fallback is TCP. TURN: client-to-server over "UDP, TCP, Transport Layer Security (TLS) over TCP, or ... DTLS", always UDP to the peer [S37]. DERP "runs over HTTP" [S3]. MASQUE CONNECT-UDP over HTTP/1.1 or HTTP/2 uses "the Capsule Protocol", carrying datagrams as capsules inside a reliable stream [S38]. | Usually WebSocket or HTTPS on 443, which works through almost everything, but is TCP. LiveKit adds "TURN/TLS. Used when UDP connection isn't viable" on TCP 443 [S39]. |
| 2. Central restarts or is down | Working attachments keep running; new ones, key changes and policy updates stop [S5]. Restart without a cached map: "no address and no peers" [S4]. With netmap caching: back in 15-19 s in 11 of 12 runs, one 140 s [S4]. | Attachments relayed through it drop and must re-establish. Direct ones are unaffected [S1]. A TURN allocation is server state; the client refreshes so it is "informed if the allocation vanishes" [S37]. DERP regions run "at least three DERP servers" [S2]. | Everything through it stops. Recovery depends on how the relay rebuilds: Zed waits 15 s for clients to rejoin, then clears participants of the old server [OBSERVED, deep (2)]. Centrifugo's memory engine changes epoch, so `recovered:false` [S19]. A Durable Object resets memory on hibernation [S26]. |
| 3. One phone watches sessions on two machines: where are the shared queues, and who decides order on the phone's link | Queues sit in each machine's sender and in the phone's OS and radio. Two independent end-to-end connections share the phone's one link, and **nobody arbitrates between them**. Each machine's scheduler sees only its own traffic [INFERRED]. | One queue per recipient at the relay, shared by both machines' packets. DERP: 32 packets, and when full it drops at the head, "prioritizing fresher packets" [OBSERVED derpserver.go:90,1790-1795]. It cannot tell the viewed session from the other because content is opaque. Only its own discovery packets get a separate queue [OBSERVED :2157-2158, 2813-2818]. | The relay terminates both machines' streams and holds one connection to the phone, so **the relay decides**, using the phone's view signal: LiveKit's per-subscriber allocation [deep (3)] and MoQ's subscriber priority [S12]. |
| 4. Access revoked while connected | Tailscale: on removal "The device will immediately lose connection to all resources" [S40], but only if control is reachable. During an outage "existing users cannot have their keys revoked" [S4]. Rex login server (access mode): after editing the accounts file, "reload it. This doesn't drop any connections" [OBSERVED rex :6209], so a removed account keeps its live connections [INFERRED from that line]. | Checked at connect. DERP's `verifyClient` runs at accept [OBSERVED :1880]; I found no periodic re-check [UNRESOLVED]. TURN needs authenticated refreshes; the example server cuts the lifetime to 20 minutes [S37], so revocation bites at the next refresh [INFERRED]. | The relay can cut a live leg. Centrifugo: after `exp`, a 25 s grace to refresh, then "Centrifugo will eventually close the client connection" [S41]. Ably revocation is "near-immediate", or 30 s with `allowReauthMargin` [S42]. LiveKit revoking subscribe removes each subscribed track [deep (3)]. |
| 5. A device that slept learns which sessions on which machines changed, without a connection per machine | Not provided. Tailscale's map lists machines, not sessions. Rex's home keeps only the hosts list [OBSERVED :9244]; session events need a connection to each server (`session.attach_all` is per server [OBSERVED :10454]). | Not possible: the relay knows nothing about sessions. | This is C's strongest job. One connection to Central, one position token, and Central has already collected changes from every machine: Matrix `/sync` with `since` plus push with `event_id_only` [deep (1)]. Claude Code Remote Control lists sessions with an online dot and pushes when a task finishes or needs a decision [S32]. happy-server has `changedSince` on sessions [SOURCE DeepWiki]. |

### What only (C) has to answer (the challenger's list)

| Item | Evidence |
|---|---|
| Per-recipient positions | **Client-held:** Centrifugo epoch+offset [S19]; Ably serial and recovery key, "never shared with any other clients" [S20]. **Server-held:** Matrix per-device sync token and to-device queue [S13]; sliding sync remembers per connection what it already sent [S14]; LiveKit per-subscriber DownTrack state [deep (3)]; NATS durable consumers [S17]. |
| Catch-up bounds | Centrifugo `history_size`/`history_ttl`, at most 300 per recovery [S19]. Ably resume within about 2 min, rewind at most 1000 [S20,S22]. Socket.IO `maxDisconnectionDuration` [S25]. Matrix: no hard bound; a `limited` timeline plus back-pagination [S13]. Past the bound, every one of them says "not whole, reload from the source". |
| Who can read session content | Centrifugo, Ably, Durable Objects, LiveKit (no end-to-end encryption assumed) and Matrix unencrypted rooms: the relay reads it. happy-server stores ciphertext `{t:'encrypted'}` [OBSERVED]. MoQ: payload may be end to end, metadata "always visible to relays" [S11]. |
| What it holds, and for how long | Centrifugo: the history window, metadata for `history_meta_ttl` [S19]. Ably: history, about 2 min of connection state [S20]. Matrix: everything, permanently; to-device until delivered [S13]. Claude Code Remote Control: the transcript while connected, under its data policy [S32]. LiveKit: nothing durable for media. |
| Who checks access on each leg | Centrifugo: a connection token, plus subscription tokens per channel [S41]. Matrix federation: "ACLs MUST be applied to all PDUs on a per-PDU basis" [S43]. Zed checks each `UpdateBuffer`: selection-only ops need read access, others need write [OBSERVED rpc.rs:2557-2570]. |
| What an acknowledgement from the relay proves | Centrifugo publish returns `offset` and `epoch`: it is in the history stream. But "A temporary error does not mean nothing was done: a publication may have happened despite the error" [S44]. Matrix send returns an `event_id`: the homeserver accepted it, not that other servers received it (federation is a later transaction [S43]) [INFERRED]. Zed acks the sender only after the host accepted the forward [OBSERVED rpc.rs:2588-2592]. happy-server silently returns on a duplicate, with no reply [OBSERVED]. Ably REST publish resolves when "delivered to Ably" [SOURCE-perplexity, not opened]. |

## Depth: each of three systems answers a different question

### (1) Matrix federation answers question 5: an asleep device catching up across many servers

- The device talks only to its own homeserver. The homeserver federates with every other server that has a room the user is in. Remote servers send it "Transaction"s holding "pdus: List of persistent updates to rooms" [S43]. When it lacks history, it calls `/backfill` or `/get_missing_events` on another server [S43]. So Central (the homeserver) holds the connections to many origins on the device's behalf. The device keeps one position: its `next_batch` [S13].
- Waking: the homeserver runs push rules and calls a push gateway. With format `event_id_only`, "only the event_id, room_id, counts, and devices are required" [S45], so the push carries no content. `prio` can be `low` "to preserve battery power" [S45]. On wake, the device calls `/sync?since=` and gets every changed room. A `limited: true` timeline marks a gap, filled later with `prev_batch` [S13]. Sliding sync narrows that to a window of the room list plus a few preloaded rooms [S14].
- For us [INFERRED]: if Central keeps, per person, a feed of "session S on machine M changed; its newest position is N", a device can wake on a content-free push, read that feed from one position, and fetch only what it then looks at. That is the directory-level position that the Lead's proposal lacks. Matrix also shows the cost: the homeserver holds a copy of everything, which we would not want for session content (the Router writes). The feed would carry positions and states, not text.

### (2) Zed's collaboration server answers question 2: what a restart of Central does

- OBSERVED `crates/collab/src/rpc.rs:545-560`: on start, the server waits `CLEANUP_TIMEOUT` (15 s, :80) and then retrieves "stale rooms" and "stale channel buffers" of earlier server ids. It clears their participants unless they rejoined. Room membership lives in the database across restarts. Clients rejoin through `RejoinRoom` within their own `RECONNECT_TIMEOUT` of 30 s (:77). Buffer content is resynced from the host by version vectors, because the server never held it [SOURCE DeepWiki].
- OBSERVED :3452-3462: "If zed quits without leaving the room, and the user re-opens zed before the RECONNECT_TIMEOUT, we need to make sure that we kick the user out of the previous room they were in". A device reappearing under a new connection must displace its own ghost.
- For us [INFERRED]: a C-shaped Central that holds no session content restarts cheaply. Devices and machines redial, Central rebuilds membership and routing from what they declare plus a small table, and content positions come from the Router. Zed also shows the two timers to settle explicitly: how long a dropped participant keeps its place (30 s) and how long a restarted server waits before declaring the old world gone (15 s).

### (3) LiveKit answers question 3: one recipient, many sources, one access link

- Each subscriber gets its own `DownTrack` per subscribed track, reading from the publisher's shared receiver [SOURCE DeepWiki livekit]. The client's adaptive stream reports element size and visibility, and "the SDK automatically pauses the associated track on the server side until the element becomes visible" [S8]. `setEnabled(false)` stops data for a track without renegotiation [S8].
- `StreamAllocator` spreads available capacity across the video tracks it manages. It works upward through layers so it can "stream as many tracks as possible", and pauses lower-priority tracks when even the lowest layer does not fit [SOURCE DeepWiki]. That the allocator is scoped to one subscriber's connection across all publishers was **not confirmed** by DeepWiki [UNRESOLVED]. The ordering comparator was not shown either.
- Revoking subscribe on a connected participant calls `RemoveSubscriber` for every subscribed track [SOURCE DeepWiki, ParticipantImpl.SetPermission].
- For us [INFERRED]: this is the design for "one phone, sessions on two machines". Whoever owns the last hop to the phone keeps one allocator per phone across every session it watches. It feeds that allocator from the phone's view signal, and pauses what is out of view at the source side of that hop. Under A nobody can do this. Under B the relay cannot. Under C the relay does it. Alternatively, a single gateway on the phone's side of a direct path could do it [INFERRED, not seen in any system].

## Two devices sending input to one session

| Need | What real systems do |
|---|---|
| Stable identity per command | Matrix: `txnId` scoped "for a single device, and a single HTTP endpoint"; the homeserver treats a repeat as a retransmission [S46]. Rex: `idempotency_key` on create calls, where a repeat "by the same principal, a short time later, creates nothing and returns the earlier response" [OBSERVED rex :10546]. Centrifugo: `idempotency_key` per channel, with results cached for "5 minutes" [S44]. happy-server: `localId`, unique per session [OBSERVED]. |
| Accepted, applied, or unknown outcome | Accepted: Centrifugo returns `offset`+`epoch`; Matrix returns `event_id`. Applied: the command shows up in the stream at a position. Unknown: Centrifugo says plainly that an error does not mean nothing happened, and tells you to retry with the same key [S44]. |
| Retry after a lost acknowledgement | Same key, inside the server's dedupe window: Centrifugo 5 min [S44]; Rex "a short time later" [OBSERVED]. Retrying with a new id is the duplicate bug. happy-server's silent return on a duplicate gives a retrying device no answer at all [OBSERVED sessionUpdateHandler.ts:212-221]. |
| Each device sees the other's input | One sequencer echoes to all. happy-server skips the sender's connection [OBSERVED]; Zed broadcasts to everyone but the sender [OBSERVED rpc.rs:2575-2583]. The sender then sees its own command only through its ack. |
| Input that arrives after the session moved to another turn | Claude Code Remote Control ties answers to a forwarded prompt. Permission prompts stay open until answered; some other dialogs "close after five minutes by default, and Claude Code continues with the dialog's no-action default" [S32]. Zed ops carry causal context, so a late edit lands at its causal place (a text CRDT, not a turn) [SOURCE DeepWiki]. Matrix events carry `prev_events` and are never refused for lateness [INFERRED from the event model, not re-read]. |

INFERRED shape for us, built from the above:
- A command carries (device id, command id, the turn or prompt it answers).
- The Router, as the only sequencer, replies **accepted at count N**, **duplicate of count N**, or **stale: the session is at turn T**.
- The device shows the command as pending until it sees its own command id in the stream at a count.
- After a lost reply, the device retries with the same id.
- The Router's dedupe window must outlast the device's longest retry.
- Central forwards commands and never acknowledges them on the Router's behalf. A Central acknowledgement would prove only that Central queued the command (see "what an acknowledgement proves").

## Family-level answers (revised)

### The ideas that most apply

1. **Split Central's jobs: A always, B as the fallback for reachability, C only for what needs a single place across machines.** Tailscale runs A with B behind it. Existing paths survive a control outage, and new ones do not [S1,S5]. C is the only job that answers question 5 (the asleep device) and question 3 (one arbiter for the phone's link) [Matrix, LiveKit above]. C need not hold session content to do either: Zed's server holds no buffer history and still restarts cleanly [OBSERVED].
2. **A relay may cache the Router's record but must refuse partial recovery.** Centrifugo keys its cache by epoch+offset and answers `recovered:false` [S19]. Ably resumes within 2 min, then you reload from your own store [S20,S24]. MoQ relays cache groups [S11]. Centrifugo's `delta` publish option and Ably's append rollup [S23,S44] show live text sent as a difference by the relay.
3. **Exactly one arbiter per last hop, fed by the view.** LiveKit's per-subscriber allocation and adaptive-stream pause [S8], MoQ's subscriber priority first [S12]. DERP shows what happens without one: a 32-packet FIFO that drops the oldest packet, whichever session it belonged to [OBSERVED].

### Strongest design in the family for a terrible link

INFERRED, not measured: A + B + a thin C.
- **A** gives directory, keys and introductions, with the device caching the directory.
- **B** is a UDP relay (Tailscale's peer-relay idea, or MASQUE over HTTP/3 datagrams) used only when direct fails.
- **A thin C** near the phone holds three things: per-person change feeds (positions and states, not text); one allocator per phone across every session it watches, fed by the phone's view; and optionally a short epoch-checked tail of each viewed session, so a reconnect is served close to the phone.

The cost:
- C is a data plane for viewed sessions whenever it carries the tail or does the allocation.
- C sees positions and sizes.
- Revocation needs C to cut live legs (Centrifugo/Ably style), and that fails while C is down.
- When a direct path exists, the allocator has to sit at the machine side or in our gateway instead, and two machines still cannot be arbitrated without a common hop.

The UDP-blocked case falls back to TCP in every system I read: TURN over TCP or TLS, DERP over HTTP, MASQUE capsules, WebSocket. Live text on those links should be sent as newest-state, not as an ordered log [INFERRED from the brief's own measurements].

### Dead ends for us

- **TCP as the normal relay path for live text.** DERP over HTTP [S3], TURN over TCP or TLS [S37], MASQUE over HTTP/2 capsules [S38], Cloudflare Tunnel, ngrok, Live Share's WebSocket relay. Acceptable only as last-resort reachability. Tailscale built UDP peer relays to escape DERP's latency (a blog claims "12.5X" from India; advertised) [S9,S35].
- **An opaque relay as the place to prioritise.** It cannot see which session a packet belongs to; DERP drops by age only [OBSERVED].
- **At-most-once fan-out with no replay**: Phoenix Channels, Pusher, core NATS.
- **Central as the session's writer**: a Durable Object per session, happy-server's server-assigned order, the transcript kept by Claude Code Remote Control. This conflicts with "the Router writes". A Durable Object is placed near its first caller and does not move [S27b]. Aside: vendored OpenCode ships a Durable Object SQLite adapter [OBSERVED].
- **mosh-style UDP through an SSH jump host**: not supported; the jump host only bootstraps [S31].

### What the brief or the Lead's proposal has wrong or missing (revised)

1. **No position for the directory.** The proposal has a per-session epoch+count only. Question 5 needs a per-person feed position at Central: happy-server's per-account seq, Matrix's `next_batch`.
2. **No arbiter for the phone's link across machines.** "One scheduler on the machine" cannot order traffic from two machines to one phone. Under A nobody does; under B the relay cannot; under C the relay does (LiveKit, MoQ).
3. **Per-receiver "confirmed" state** for live text sent as a difference must live with whoever owns the last hop to that receiver.
4. **Fallback when UDP is blocked.** Every real fallback is TCP. The proposal should say what live text does on that path (newest state, coarser cadence), not assume datagrams.
5. **Revocation of a live attachment.** Under A it waits for control (impossible during an outage). Under B it is checked at connect or refresh. Under C the relay can cut a leg within seconds (Centrifugo 25 s grace; Ably near-immediate). Rex's login server does not drop connections on reload. Name which leg enforces it.
6. **What a Central acknowledgement means.** It must not be read as "the Router has it" (Matrix, Centrifugo, Zed above).
7. **Input semantics:** command id, accepted/duplicate/stale replies, a dedupe window longer than the retry window, and binding the command to a turn (section above).
8. **Display states:** device to Central down; Central to machine down; machine down; Central down while the direct path is live. Claude Code Remote Control admits it cannot tell whether work continues [S32].
9. **Grace timers:** Zed holds a dropped participant for 30 s and waits 15 s after its own restart; Phoenix detects a down node in about 30 s; Centrifugo gives 25 s to refresh credentials.

## Appendix 1: every system against the twelve questions (first pass, unchanged)

### Table A: questions 1 to 6

| System | 1 Unit | 2 Position and completeness | 3 Opening | 4 History | 5 Live under loss | 6 Drop and resume |
|---|---|---|---|---|---|---|
| Tailscale / Headscale | IP packets (WireGuard). Control plane: netmap (peers, keys, endpoints, policy) | n/a for data. Netmap is versioned by control; device keeps a copy | Device fetches netmap from control, then dials peers directly; DERP used to negotiate | n/a | Packets over UDP direct; DERP relay runs over HTTP (TCP) [SOURCE 1,3] | Existing tunnels survive control outage; restart without netmap cache = "no address and no peers" until control returns [SOURCE 4,5] |
| Rex (remote access, server modes) | Session events and views from one server | `seq` on every event, "no gaps"; snapshot then apply events with `seq` > response `seq` [OBSERVED rex-llms-full.txt:10470-10472] | `session.bootstrap`: subscribe, list, attach in one call [OBSERVED :10474-10490] | (other helpers cover) | n/a here (SSH or Tailscale transport) | Fall >8 MiB behind: "the server closes it rather than skip events. Open a new connection to get a fresh snapshot" [OBSERVED :10472, :10495] |
| Zed collab server | CRDT buffer operations, worktree metadata, follow updates | Buffer version vectors; host compares guest's vector and sends missing ops [SOURCE DeepWiki zed, handle_synchronize_buffers] | Join room/project: worktree metadata streamed; buffers opened on demand | Ops since the guest's version, from the host | Ordered reliable over one connection | `RECONNECT_TIMEOUT` 30 s then room left [OBSERVED rpc.rs:77,1363]; rejoin sends scan ids, then buffer resync by version vector |
| VS Code Remote Tunnels | Bytes of an SSH session over the dev tunnels relay | n/a (SSH) | Outbound connection from both ends to an Azure relay | n/a | TCP | Reconnect is VS Code's own; n/f |
| Live Share | SSH session (code, terminals, servers) | n/a | Service does "user authentication and session discovery"; then P2P or relay [SOURCE 7] | Host serves files on request | SSH over TLS WebSockets when relayed [SOURCE 7] | n/f |
| LiveKit (SFU) | Media packets per track; data messages | RTP sequence per downtrack | Subscribe to tracks; `autoSubscribe:false` gives manual control [SOURCE 8] | none for media | Unreliable media; per-subscriber layer choice | "Resume" = signal reconnect + ICE restart keeping the PeerConnection; else full reconnect and republish [SOURCE 10] |
| Media over QUIC (draft 23) | Objects in groups in tracks | (track, group id, object id); "A group provides a join point" [SOURCE 11] | SUBSCRIBE from latest group, or SUBSCRIBE with a fill range | FETCH: "a bounded set of pre-existing Objects" between two locations [SOURCE 11] | Streams per subgroup or datagrams; DELIVERY_TIMEOUT resets late subgroups [SOURCE 12] | Re-subscribe; relay serves cached groups |
| Matrix | Events per room; to-device messages per device | Opaque `next_batch` per device; `limited` timeline + `prev_batch` marks a gap [SOURCE 13] | `/sync` without `since`: newest events per room plus state | `/rooms/{id}/messages` from `prev_batch`, newest backwards | HTTP long poll | Next `/sync` with saved token; gaps filled on request |
| Matrix sliding sync (MSC4186) | Room list windows + room subscriptions | `pos` per connection; server remembers what it sent on that connection [SOURCE 14] | Range [0,19] of the room list; `timeline_limit` per room | Widen range as you scroll; preload top rooms with `timeline_limit: 20` [SOURCE 14] | HTTP | Resume with `pos` |
| Phoenix Channels / Presence | Channel messages; presence metas | None for messages; presence is a CRDT with snapshot then diffs | `presence_state` then `presence_diff` [SOURCE 16] | None | At most once | Rejoin, no replay of missed messages [SOURCE-perplexity, hexdocs channels; not opened] |
| NATS core / leaf / JetStream | Messages on subjects | Core: none. JetStream: stream sequence; durable consumer keeps delivered and ack floor [SOURCE-perplexity 17] | Consumer with deliver policy (all, last, by start sequence) | Stream replay from sequence | Core at most once | Leaf keeps local traffic flowing with hub down; not store-and-forward for core [SOURCE 18] |
| Centrifugo | Publications per channel | `epoch` + `offset`; epoch changes when the stream is lost (memory engine restart) [SOURCE 19] | Subscribe; optional history | Bounded window (`history_size`, `history_ttl`); max 300 per recovery by default [SOURCE 19] | WebSocket/others | Resubscribe with epoch+offset; "never delivers a partial recovery"; `recovered:false` means reload from your database [SOURCE 19] |
| Ably (pub/sub, AI Transport) | Messages with serials; AI Transport: one message per response grown by appends | Serial / timeserial per message; realtime order can differ by region, plus a canonical global order [SOURCE 21] | Attach, optional `rewind` (count, time, or serial; max 1000) [SOURCE 22] | History API; `untilAttach` | WebSocket; appends rolled up, default 40 ms window, 25 updates/s per response [SOURCE 23] | Resume within about two minutes; after that `resumed:false`, load from your database and rewind from the stored serial [SOURCE 20,24] |
| Pusher Channels | Events | n/f | Subscribe | n/f (no history found) | WebSocket | n/f; perplexity says no replay but could not cite Pusher [UNRESOLVED] |
| Socket.IO state recovery | Packets | Server-side buffered offset | n/a | Only within `maxDisconnectionDuration` (example 2 min) | WebSocket | `socket.recovered` true or false; "recovery will not always be successful" [SOURCE 25] |
| Liveblocks / PartyKit / Durable Objects | Room state (CRDT or app), messages | App-defined (Yjs state vectors in DIY builds) | Load room state from object storage | App-defined | WebSocket | Hibernation keeps sockets, resets memory; constructor/onStart rerun [SOURCE 26,27] |
| Syncthing relay + discovery | Encrypted BEP stream | n/a | Global discovery maps device ID to addresses | n/a | TCP via relay | Keeps retrying direct and leaves the relay when it can [SOURCE 28] |
| ngrok / Cloudflare Tunnel | HTTP or TCP bytes | n/a | Origin dials out to the edge [SOURCE 29] | n/a | TCP/HTTP | Connector reconnects; no app resume |
| Teleport | SSH session bytes; session recordings | n/a | Agent keeps a reverse SSH tunnel to the proxy; proxy routes users through it [SOURCE 30] | Recording kept by auth service | TCP | n/f |
| SSH jump host + mosh | Screen state (mosh) | mosh state numbers | SSH through the jump host starts mosh-server | n/a | UDP direct | mosh cannot ride ProxyJump; UDP must reach the target directly; issue open [SOURCE 31] |
| happy-server (added) | Encrypted session messages; machine and session records | Per-session `seq`, per-account update `seq`, per-sender `localId` unique per session [OBSERVED schema.prisma:116-128] | List sessions; last 150 messages newest first [SOURCE DeepWiki] | Paged by `createdAt`, `changedSince` on sessions [SOURCE DeepWiki] | WebSocket (Socket.IO) | Re-list; no replay by update seq found [SOURCE DeepWiki; UNRESOLVED in code] |
| Claude Code Remote Control (added) | Conversation transcript, messages, dialogs | n/f | Device opens session at claude.ai or app | Transcript stored by the service | HTTPS streaming; machine polls | Reconnects on its own; server mode gives up after about 10 minutes; transcript "lets the session reconnect after a network drop" [SOURCE 32] |

### Table B: questions 7 to 12

| System | 7 Priority and demand | 8 Own input | 9 Many-to-many and central | 10 Stored where | 11 Numbers | 12 Known failures |
|---|---|---|---|---|---|---|
| Tailscale / Headscale | n/a | n/a | Control plane is hub and spoke and "carries virtually no traffic"; data plane is a mesh; DERP "blindly forwards already-encrypted traffic" [SOURCE 1,2] | Keys on device only; netmap in memory, on disk with netmap caching (default from 1.104) [SOURCE 5,6] | Direct path "over 90% of the time" (estimate, advertised) [SOURCE 3] | Restarted client during outage: back on in 15-19 s in 11 of 12 runs with cache, one took 140 s; no revocation during outage [SOURCE 4]. DERP adds latency, hence UDP peer relays [SOURCE 9] |
| Rex | Not about Central; view-driven delivery covered by other helpers | Multi-client conflicts: "the block follows its owner"; take/request line; owner gets blocks back on reconnect unless changed [OBSERVED :11035-11041] | No central relay. SSH or Tailscale to each server; login server identifies caller then "hands the connection" to the account's server; account servers survive login server restarts [OBSERVED :6174-6195, 6688-6700]. A "home" keeps the hosts list every device follows; changes made while home is away are "held on this machine" and sent later [OBSERVED :9244-9246] | Per-server state dir; hosts list at home | n/f | Shared server restart ends every program; personal server socket dies at logout without linger [OBSERVED :7059-7062] |
| Zed collab | Buffers open on demand; follow is a stream of view updates | Guest ops broadcast to other guests and forwarded to host; sender acked after host accepts [OBSERVED rpc.rs:2551-2593] | Central relays ops, LSP requests and follow updates; stores rooms, participants, worktree metadata, not live buffer history [SOURCE DeepWiki; OBSERVED update_buffer has no persistence] | Host has buffers; server DB has room/project metadata | n/f | Outgoing queue is unbounded per peer; a write taking >2 s fails the connection [OBSERVED peer.rs:93,123-132,194-197] |
| VS Code Tunnels | n/a | n/a | Both ends outbound to relay; SSH inside gives end to end encryption [SOURCE 6b] | Nothing readable at relay | n/f | n/f |
| Live Share | n/a | Host is truth | P2P first, relay fallback; host key published to service; service "does not store or ever have access" to content [SOURCE 7] | Host only | n/f | n/f |
| LiveKit | Adaptive stream: SDK watches element size and visibility, picks layer, pauses hidden tracks on the server [SOURCE 8]; StreamAllocator pauses tracks when capacity runs out [SOURCE DeepWiki livekit] | n/a | One publisher, many subscribers; a DownTrack per subscriber with its own state [SOURCE DeepWiki] | Nothing durable for media | n/f | Full reconnect re-publishes everything and emits leave/join to others [SOURCE 10] |
| MoQ | Subscriber priority first, then publisher priority, then group order; relays "SHOULD NOT directly use" downstream priorities upstream [SOURCE 12] | n/a | Relays "must cache content"; payload may be end to end encrypted, metadata "always visible to relays" [SOURCE 11] | Relay cache of recent groups | n/f (draft) | Fill timeouts produce "Timed-Out gaps" [SOURCE 11] |
| Matrix | Sliding sync lists by range; room subscriptions [SOURCE 14] | `txn_id` on send (not re-read today) | Many devices per user, each with its own sync token and to-device queue | Homeserver stores all events; to-device kept "until they are successfully delivered", deleted when the next sync uses `next_batch` [SOURCE 13] | 100 to-device per sync recommended [SOURCE 13] | Classic sync on big accounts was slow, which drove sliding sync (motivation in MSC; not quoted) |
| Phoenix Presence | n/a | n/a | Every node keeps a replica; no single owner | In memory per node | Down detection default about 30 s; permdown 20 min [SOURCE 15] | Node killed: others keep its presences until `down_period` [SOURCE 15] |
| NATS | Pull consumers set their own rate | n/a | Leaf nodes dial out to a hub and bridge interest [SOURCE 18] | JetStream streams and consumer state on servers | n/f | Server closes a client that cannot drain within its write deadline [SOURCE 18b] |
| Centrifugo | n/a | n/a | One server cluster fans out; client holds epoch and offset, server holds the stream | Memory engine "gone on restart"; Redis keeps it [SOURCE 19] | 300 per recovery default | Gap on a live connection: unsubscribe 2500 or disconnect 3010 [SOURCE 19] |
| Ably | Rollup caps per-response rate | Idempotent publish exists (not re-read) | Many regions; "realtime order can differ between sites" [SOURCE 21] | Channel history; recovery key is client-held | About 2 min resume window; rewind max 1000 [SOURCE 20,22] | Duplicated responses after reconnect when the client keeps old rewind or decoder [SOURCE 24]; agent dying mid-response leaves a partial message with no end event [SOURCE 24] |
| Durable Objects | n/a | Single object serializes input | One named object per room; created "close to where the initial get() request is made" and does not move [SOURCE 27b] | Object's own SQLite (10 GB) | 16 KiB attachment per socket [SOURCE 26] | Memory reset on hibernation; DIY builders report fan-out strain above about 50 connections per room [forum, weak] |
| Syncthing | n/a | n/a | Relay knows device ID and IP and traffic volume, not content [SOURCE 28] | Nothing at relay | Relay "much lower" rate than direct [SOURCE 28] | n/f |
| Teleport | n/a | Join modes observer, peer, moderator [SOURCE 33] | Proxy routes through agents' reverse tunnels; cannot see SSH content unless recording proxy mode [SOURCE 30,34] | Recordings in auth backend | n/f | Synchronous recording: failure to record ends the session [SOURCE 34] |
| happy-server | n/f | `localId` dedupe per session; echo skips the sender's connection [OBSERVED sessionUpdateHandler.ts:186-240] | Machine and phones all connect to one server; server allocates order | Server DB: ciphertext messages, sessions, machines; activity is "ephemeral" and not in the update stream [SOURCE DeepWiki; OBSERVED emitEphemeral] | n/f | Seq is allocated before the duplicate check, so a repeated `localId` burns a session seq and leaves a hole [OBSERVED sessionUpdateHandler.ts:209-221] |
| Claude Code Remote Control | n/f | Messages from terminal, browser and phone "interchangeably" [SOURCE 32] | Machine registers and polls; "the server routes messages" [SOURCE 32] | Transcript stored by the service while connected [SOURCE 32] | Server mode gives up after about 10 min; 403 retries up to 3 min [SOURCE 32] | "Neither message tells you whether Claude or a subagent you were watching is still working on your computer" [SOURCE 32]; compaction or /resume elsewhere archives the server session [SOURCE 32] |


## Appendix 2: first-pass deep notes (Tailscale, relay caches, several devices)

### Deep section 1: Tailscale and its relatives (control plane against data plane)

- SOURCE: "The so-called 'control plane' is hub and spoke, but that doesn't matter because it carries virtually no traffic. It just exchanges a few tiny encryption keys and sets policies. The data plane is a mesh." https://tailscale.com/blog/how-tailscale-works
- SOURCE: DERP "blindly forwards already-encrypted traffic"; private keys "never leave the local device". https://tailscale.com/kb/1232/derp-servers
- SOURCE: DERP "runs over HTTP"; direct connection "over 90% of the time" is the author's estimate. https://tailscale.com/blog/how-nat-traversal-works
- SOURCE: Peer relays listen "on a specified UDP port" and exist because DERP "can introduce additional latency"; tried before DERP. https://tailscale.com/kb/1591/peer-relays
- SOURCE: "If the coordination service becomes unavailable, tailnet devices can still communicate with pre-established connections ... they won't be able to establish new connections, alter their keys, or retrieve network policy updates." https://tailscale.com/docs/concepts/control-data-planes
- SOURCE: Netmap caching (17 Nov 2026): "Established connections are not affected by coordination server gaps. Only new or changed nodes on your tailnet are." https://tailscale.com/blog/netmap-caching
- SOURCE (third-party measurement, Headscale + real clients, 1 host): restart without cache "came back with no address and no peers"; with cache, a peer reached it again in 15 to 19 s in 11 of 12 runs, one 140 s; revocation impossible during the outage. https://devops-daily.com/posts/mesh-vpn-control-plane-outage-what-keeps-working
- SOURCE: Live Share: "attempts to establish a peer-to-peer connection, and only if that isn't possible ... fall back to using a cloud relay"; the service's role "is limited to user authentication and session discovery". https://learn.microsoft.com/en-us/visualstudio/liveshare/reference/security
- SOURCE: Rex built-in Tailscale talks to "Tailscale's coordination server", "Tailscale's relay servers, and other devices"; phones pair by QR code with the server's tailnet address. rex-llms-full.txt:13483-13495, :9070-9075 (OBSERVED in the file).
- INFERRED for us: this camp gives the cleanest answer to question 7 of the brief (Central restarts while a direct path exists): nothing live breaks, only new joins, revocation and directory changes. Its cost: the device needs a cached directory and keys, and the person loses revocation during an outage. Its trap for us: the default relay is TCP. A relayed QUIC datagram carried in a TCP stream inherits head-of-line blocking, which is exactly the gap the brief measured (datagram 176/208 ms against one ordered stream 341/825 ms). Our relay must forward UDP (QUIC datagrams and packets) to keep that gain; Tailscale built UDP peer relays for the same reason.

### Deep section 2: relays that keep a recent tail and recover by epoch and offset (Centrifugo, Ably, MoQ)

- SOURCE Centrifugo: epoch is "an arbitrary string identifying this particular stream"; it changes when the stream is lost and recreated (memory engine restart, cleared broker). Recovery needs "epoch matches" and "the gap fully present in history". "Centrifugo never delivers a partial recovery. If it can't prove the client's view can be made whole, it says so with `recovered: false` ... and the application loads fresh state from its own database, exactly as it would on first load." Cap of 300 publications per recovery by default. Positioning catches a client that "stays connected but quietly falls behind". https://centrifugal.dev/docs/server/history_and_recovery
- SOURCE Ably: continuity "within a limited interval (typically around two minutes)"; after that channels attach with "the resumed flag set to false"; recovery key holds "the last message serial received" and is held by the client. https://ably.com/docs/connect/states
- SOURCE Ably AI Transport, which is our problem in someone else's product: the agent publishes one message per response and appends text to it; "Ably applies appends in order, combines those that arrive within the rollup window, and sends the result to every viewer"; "each viewer gets at most 25 updates a second for each response"; a late joiner "gets the accumulated text as one message"; after a long drop the client loads the conversation from the app's database and rewinds from the stored serial. https://ably.com/blog/backpressure-in-ai-streaming , https://ably.com/docs/ai-transport/conversation/token-streaming , https://ably.com/docs/ai-transport/conversation/reconnection-and-recovery , https://ably.com/blog/ai-transport-1-0
- SOURCE MoQ (draft-ietf-moq-transport-23): relays "must cache content"; scheduling: subscriber priority first, then publisher priority, then group order; objects older than OBJECT_DELIVERY_TIMEOUT cause the subgroup stream to be reset; payload may be encrypted end to end while metadata is "always visible to relays". https://datatracker.ietf.org/doc/draft-ietf-moq-transport/
- INFERRED for us: this camp maps directly onto the Lead's proposal if Central is a cache of the Router's record, not a second record. The Router's epoch plus count becomes the relay's epoch plus offset; Central keeps a bounded tail per session; a device that resumes inside the tail is served by Central (close to the phone); outside it, or after an epoch change, Central says "not whole" and the device goes to the Router. Ably's appends-with-rollup is the relay-side version of "live text as a difference": the relay coalesces per viewer and a joiner gets the whole text so far. MoQ shows how the device's view can steer the relay (subscriber priority) without trusting the relay with content (encrypted payload, visible positions).

### Deep section 3: one session, several devices (Zed, Rex, happy-server, Claude Code Remote Control, Matrix)

- Zed: OBSERVED `update_buffer` (crates/collab/src/rpc.rs:2551-2593) broadcasts the ops to every other guest, forwards them to the host and waits, then acks the sender. The server keeps no op history; a reconnecting guest gets missing ops from the host by version vector (SOURCE DeepWiki). OBSERVED rpc.rs:77 `RECONNECT_TIMEOUT` 30 s. OBSERVED crates/rpc/src/peer.rs:123-132: outgoing queue unbounded so "application code can always send messages without yielding", incoming bounded 256; peer.rs:93,194-197: a write that takes over 2 s errors the connection. So a slow guest is cut, not waited on; the host and other guests are not slowed.
- Rex: one server, several attached clients. OBSERVED rex-llms-full.txt:11035 "When the clients attached to a session want different things for a block, such as a terminal's size, the block follows its owner." Ownership passes to "the connected client in line that claimed it most recently" and returns to a reconnecting owner unless it changed. :10454-10472 `session.attach_all` gives a whole-server event feed (scope `session` or `all`) with a snapshot and gap-free `seq`; :10472 a connection more than 8 MiB behind is closed "rather than skip events".
- happy-server (phone app for Claude Code through a relay): OBSERVED prisma/schema.prisma:116-128 `SessionMessage { seq, localId, content }` with `@@unique([sessionId, localId])`; sessionUpdateHandler.ts:209-240 allocates a per-account update seq and a per-session message seq, checks `localId` for a repeat, stores the ciphertext envelope `{t:'encrypted', c}`, and emits to "all-interested-in-session" while skipping the sender's connection. Activity and presence go out as `emitEphemeral`, separate from the persistent update stream. The seq is allocated before the repeat check, so a retried message burns a seq (OBSERVED).
- Claude Code Remote Control: SOURCE "the conversation ... stay[s] in sync across all connected devices, so you can send messages from your terminal, browser, and phone interchangeably"; "the session transcript ... is stored on Anthropic servers. The stored transcript keeps the conversation in sync across your devices and lets the session reconnect after a network drop"; and the honest failure: a "Remote Control disconnected" message does not tell "whether Claude or a subagent you were watching is still working on your computer". https://code.claude.com/docs/en/remote-control
- Matrix: one cursor per device (`next_batch`), and per-device queues for to-device messages deleted on implicit acknowledgment by the next sync; sliding sync keeps per-connection memory of what it already sent and lets a phone ask for a window of the room list plus a few preloaded rooms. https://spec.matrix.org/v1.19/client-server-api/ , MSC4186.
- INFERRED for us: (a) ordering of two devices' input needs one sequencer per session; in our system that is the Router, so Central only forwards input and the Router's echo (with the sender's own id) is how every device, including the sender, sees the input in its final place. (b) Repeats are stopped by an id the device makes (happy's `localId`, Matrix's `txn_id`), checked by the sequencer before it assigns a count; happy shows the bug when the order is reversed. (c) View-dependent things that only one size can win (terminal size, maybe "which session is foreground") need an owner rule like Rex's. (d) Every system cuts a slow device off and makes it resync; none slows the writer.


## Sources (numbered)


1. https://tailscale.com/blog/how-tailscale-works
2. https://tailscale.com/kb/1232/derp-servers
3. https://tailscale.com/blog/how-nat-traversal-works
4. https://devops-daily.com/posts/mesh-vpn-control-plane-outage-what-keeps-working (third party, method stated: one host, Headscale, 10 and 30 min outages)
5. https://tailscale.com/blog/netmap-caching ; https://tailscale.com/docs/concepts/control-data-planes
6. https://tailscale.com/changelog (netmap caching in 1.104) ; 6b. https://code.visualstudio.com/docs/remote/tunnels
7. https://learn.microsoft.com/en-us/visualstudio/liveshare/reference/security
8. https://docs.livekit.io/home/client/tracks/subscribe/
9. https://tailscale.com/kb/1591/peer-relays
10. https://docs.livekit.io/intro/basics/connect
11. https://datatracker.ietf.org/doc/draft-ietf-moq-transport/ (draft 23, sections 1.2.4, 2, 2.1, 2.3, 3)
12. same draft, section 5.1.2 Scheduling Algorithm and OBJECT_DELIVERY_TIMEOUT
13. https://spec.matrix.org/v1.19/client-server-api/ (Syncing; send-to-device server behaviour)
14. https://github.com/matrix-org/matrix-spec-proposals/blob/main/proposals/4186-simplified-sliding-sync.md
15. https://phoenix-pubsub.hexdocs.pm/Phoenix.Tracker.html
16. https://phoenix.hexdocs.pm/1.5.2/presence.html (via perplexity; not opened)
17. https://docs.nats.io/learn/jetstream/delivery-and-acknowledgment (via perplexity; not opened)
18. https://docs.nats.io/running-a-nats-service/configuration/leafnodes ; 18b. https://docs.nats.io/running-a-nats-service/nats_admin/slow_consumers
19. https://centrifugal.dev/docs/server/history_and_recovery
20. https://ably.com/docs/connect/states
21. https://ably.com/docs/platform/architecture/message-ordering
22. https://ably.com/docs/channels/options/rewind
23. https://ably.com/docs/ai-transport/conversation/token-streaming ; https://ably.com/blog/backpressure-in-ai-streaming
24. https://ably.com/docs/ai-transport/conversation/reconnection-and-recovery ; https://ably.com/blog/ai-transport-1-0
25. https://socket.io/docs/v4/connection-state-recovery
26. https://developers.cloudflare.com/durable-objects/best-practices/websockets/ ; https://developers.cloudflare.com/durable-objects/concepts/what-are-durable-objects/
27. https://docs.partykit.io/guides/scaling-partykit-servers-with-hibernation/ ; 27b. https://developers.cloudflare.com/durable-objects/reference/data-location/
28. https://docs.syncthing.net/users/relaying.html
29. https://developers.cloudflare.com/cloudflare-one/networks/connectors/cloudflare-tunnel/
30. https://goteleport.com/docs/reference/architecture/agents/ ; https://goteleport.com/docs/reference/architecture/proxy/
31. https://github.com/mobile-shell/mosh/issues/970 ; https://news.ycombinator.com/item?id=33732962
32. https://code.claude.com/docs/en/remote-control (Connection and security; Limitations; troubleshooting)
33. https://goteleport.com/docs/zero-trust-access/authentication/joining-sessions
34. https://goteleport.com/docs/reference/architecture/session-recording
- Code read (OBSERVED): zed-industries/zed main `crates/collab/src/rpc.rs` (lines 77, 80, 1350-1375, 2551-2593, 2696-2725), `crates/rpc/src/peer.rs` (92-94, 120-132, 185-197); slopus/happy-server main `prisma/schema.prisma` (116-128), `sources/app/api/socket/sessionUpdateHandler.ts` (186-240); Rex docs file beside the brief (lines cited); vendored OpenCode `packages/core/src/database/sqlite.workerd.ts` (1-40). Downloaded copies in `$TMPDIR/agents/zedcheck/`.

35. https://tailscale.com/blog/peer-relays-international-networks
36. https://tailscale.com/docs/reference/connection-types ; https://tailscale.com/docs/reference/troubleshooting/network-configuration/hard-nat-issues
37. https://www.rfc-editor.org/rfc/rfc8656.html (TURN: transports table, Allocate/Refresh, example 20-minute lifetime)
38. https://www.rfc-editor.org/rfc/rfc9298.html (connect-udp, Capsule Protocol, Context ID)
39. https://docs.livekit.io/home/cloud/firewall ; https://docs.livekit.io/transport/self-hosting/ports-firewall
40. https://tailscale.com/kb/1260/device-remove
41. https://centrifugal.dev/docs/server/authentication
42. https://ably.com/docs/auth/revocation
43. https://spec.matrix.org/v1.19/server-server-api/ (transactions, ACLs per PDU, backfill, get_missing_events)
44. https://centrifugal.dev/docs/server/server_api (PublishResult offset/epoch, idempotency_key 5-minute window, temporary errors, delta)
45. https://spec.matrix.org/v1.19/push-gateway-api/
46. https://spec.matrix.org/v1.19/client-server-api/ (transaction identifiers)
- Code read in the revision (OBSERVED): tailscale/tailscale main `derp/derpserver/derpserver.go` (90 queue depth 32; 1768-1800 sendPkt and head drop; 1880 verifyClient; 2157-2158 two queues; 2813-2818 dequeue choice); zed `crates/collab/src/rpc.rs` (545-560 cleanup after restart; 2557-2570 capability; 2575-2592 broadcast, forward, ack; 3452-3462 ghost connection); Rex docs :6209, :10546.

## Queries run (verbatim) and null results


- Tavily extract centrifugal.dev history_and_recovery, query "offset epoch recovery history size ttl recovered false cache recovery mode"
- WebFetch centrifugal.dev (epoch, resubscribe, failure scenarios, cache mode, 3010, limits, memory vs Redis)
- Tavily extract tailscale how-tailscale-works + kb/1232, query "coordination server control plane data plane DERP relay encrypted keys direct connection"
- Tavily search "Tailscale coordination server outage existing connections keep working control plane down"
- Tavily search "tailscale.com blog control plane outage existing connections keep working netmap cache" (tailscale.com only)
- WebFetch devops-daily mesh-vpn-control-plane-outage
- DeepWiki zed-industries/zed: collab relay, storage, rejoin, reconnect timeout, follow
- WebFetch ably.com/docs/connect/states
- WebFetch developers.cloudflare.com durable-objects websockets
- DeepWiki livekit/livekit: per-subscriber DownTrack, StreamAllocator, reconnect
- WebFetch docs.livekit.io tracks/subscribe
- WebFetch + two Tavily extracts datatracker draft-ietf-moq-transport (priority, delivery timeout, relays)
- Perplexity: Matrix /sync, limited, to-device, MSC4186; Phoenix Presence and Channels replay; NATS leaf nodes, JetStream consumers, slow consumers
- Tavily extract spec.matrix.org v1.19 (to-device, limited); docs.nats.io slow_consumers + leafnodes; Phoenix.Tracker
- Tavily extract VS Code tunnels + Live Share security; Syncthing relaying + stdiscosrv; DO what-are and data-location
- Tavily search "Liveblocks room server architecture WebSocket single authoritative room storage history offline reconnect"
- Tavily search "Teleport proxy reverse tunnel nodes dial out auth server session recording multiple users join same SSH session" (goteleport.com); "Teleport moderated sessions join session multiple participants observer peer mode tsh join"
- Tavily extract Teleport proxy + agents; Cloudflare Tunnel; Tailscale peer relays + NAT traversal; Socket.IO recovery + Ably rewind
- Tavily search "mosh through SSH jump host ProxyJump UDP not supported"
- DeepWiki slopus/happy-server; then gh api tree and curl of three files
- Tavily search "Claude Code Remote Control continue local session from phone how it works outbound HTTPS no inbound ports"; WebFetch code.claude.com remote-control
- Perplexity: Ably ordering, Pusher history, LiveKit resume, Headscale DERP. NULL for Pusher, LiveKit and Headscale (no official source returned); filled LiveKit and Headscale by direct search/extract; **Pusher remains UNRESOLVED**.
- Tavily extract Ably message-ordering + AI transport reconnection; Tavily search "Ably AI Transport token streaming message per response append rollup history" (ably.com); Tavily extract Ably backpressure blog
- Tavily search "LiveKit docs reconnection resume full reconnect ICE restart signal connection Reconnecting event"
- Tavily extract headscale DERP, PartyKit hibernation, Pusher connection page (Pusher page said nothing about replay: NULL)
- Tavily extract MSC4186
- Local: `ls ~/code/opensource/*` for checkouts of these systems: NULL except y-durableobjects (not read)

- Revision queries: gh api tree of tailscale/tailscale for derp server paths, then curl `derp/derpserver/derpserver.go` (first guessed path `derp/derp_server.go` returned an empty file: NULL); grep of Zed rpc.rs for epoch, stale, CLEANUP_TIMEOUT; grep of Rex docs for "idempot|request_id|if_seq|expected_seq|already applied|exactly once|retry.*(safe|same)|dedup" (only create calls carry idempotency keys; no conditional input found: NULL for turn-bound input in Rex)
- Tavily extract RFC 9298 (two queries), RFC 8656 (two queries); Matrix client-server (transaction ids), push gateway API, server-server API
- Tavily search "Tailscale remove device from tailnet connected peers lose access immediately netmap update node key expiry" (tailscale.com)
- DeepWiki livekit/livekit: allocator scope, priority, permission revocation (scope across publishers NOT confirmed)
- Perplexity: Ably ack guarantee, Ably revocation, Centrifugo revocation and publish result (Centrifugo NULL from perplexity; filled by direct extract; Ably ack durability still UNRESOLVED; message-durability page 404)
- Tavily extract centrifugal.dev authentication + ably.com auth/revocation; centrifugal.dev server_api (twice)
- Tavily extract code.claude.com remote-control, query on push notifications and session list
- Tavily search "LiveKit firewall UDP blocked TURN/TLS port 443 embedded TURN server ICE over TCP fallback" (docs.livekit.io); "Tailscale CGNAT hard NAT mobile carrier direct connection fails falls back to DERP" (tailscale.com)

## What I did not get to


- Liveblocks primary docs on storage and offline (only a comparison page and a forum post); Liveblocks row is thin.
- Matrix receipts and presence details; `txn_id` dedupe text not re-read.
- NATS JetStream and Phoenix Channels claims rest on Perplexity summaries with doc URLs I did not open.
- How the LiveKit SFU behaves when one subscriber's write queue backs up (DeepWiki would not confirm per-subscriber pacer isolation end to end).
- Zed's channel buffers (notes), which the server does store; and Zed's newer SSH remote development path, which bypasses collab.
- No measurements of my own; the relay-near-the-phone benefit is INFERRED and untested.
- Revision gaps: whether DERP re-checks a client's authorisation during a connection; whether LiveKit's allocator spans one subscriber's tracks from all publishers; what an Ably realtime publish ACK guarantees about durability; Matrix device deletion invalidating a live access token (not quoted); MASQUE proxy behaviour under one slow recipient (RFC says nothing about queueing).
