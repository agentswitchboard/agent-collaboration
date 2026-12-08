# How remote feels local, by mechanism (4 December 2026)

Lane: mechanisms. Evidence only; no design is ranked or recommended.

Files in this folder:
- `REPORT.md` (this file): conclusions per question, then per-system evidence for mosh, Rex, Zero/Replicache, Electric with TanStack DB, then the comparison table, shared mechanisms, and gaps.
- `remote-editors.md`: full evidence for Zed remote, VS Code Remote, Eternal Terminal (helper-written; constants spot-checked by me, see "Verification of helper files").
- `sync-engines-b.md`: full evidence for LiveStore, Linear, PowerSync (helper-written; constants spot-checked).

Labels: OBSERVED (read source or ran it; `file:line`), SOURCE (primary doc, paper, or the builders' own words; URL plus short quote), LEAD (third-party write-up; not an anchor), INFERRED (my reasoning, from named evidence), UNRESOLVED.
Nothing was run except `git clone` (shallow, sparse) into scratch and reading. No benchmarks.

Scratch: `/private/tmp/claude-501/research-2026-12-04/mechanisms/` (reboot may wipe it).

| Clone | Commit | Date |
|---|---|---|
| mosh (mobile-shell/mosh) | `decd9b705eb8` | 2026-03-22 |
| mono (rocicorp/mono: Zero, Replicache), sparse | `db371f647864` | 2026-12-04 |
| electric (electric-sql/electric), sparse | `3f9809fb0bd8` | 2026-10-06 |
| zed, vscode, EternalTerminal, livestore, powersync-js/-service, reverse-linear-sync-engine | see the two helper files | |

Mosh paper text: `mosh-paper.txt` in scratch, from https://mosh.org/mosh-paper.pdf (USENIX ATC 2012) via `pdftotext -layout`.
Rex builder video transcript note: `rex-video-transcript-note.txt` in scratch.

---

## Conclusions per question (across systems)

**Q1. Where is the cut.** Four distinct cuts appear in the sources.
- Screen state diffs: mosh only. "for screen states, it is only the minimal message that transforms the client's frame to the current one" (SOURCE, paper s2.3). Client-to-server is the opposite: "for user inputs, the diff contains every intervening keystroke".
- Raw PTY bytes plus a one-time screen snapshot: Rex (SOURCE, builder video: "we take the PTY bytes, we tee them off to all the clients, and we send them raw, like SSH"), Eternal Terminal (raw bytes, no snapshot), VS Code terminal while live (raw data events coalesced 5 ms; on reattach a serialized screen plus scrollback). Zed does not carry terminals in its protocol at all; a remote terminal is a local PTY running `ssh -t`.
- Application operations/messages: Zed (protobuf envelopes; CRDT buffer operations; worktree metadata), VS Code (RPC; document text on open, then change events), LiveStore (named events), Linear down-link (sync actions carrying full model rows) and up-link (mutations).
- Data rows with a server-side position: Zero (row patches inside "pokes" with a version cookie), Replicache (patch plus cookie), Electric (shape log entries with an offset), PowerSync (per-bucket row ops plus checkpoints).

**Q2. Near side.** Ranges from nothing durable (mosh: in-memory current screen plus up to 1024 received states; ET: in-memory backup ring) through a window (Rex: current screen plus scrollback streamed in behind; VS Code terminal: 100 lines replayed by default) to a full on-disk replica (LiveStore OPFS SQLite eventlog plus state DB, kept indefinitely; Linear IndexedDB; PowerSync SQLite; Zero IndexedDB/SQLite with a query TTL of 5 min default, 10 min max; Replicache IndexedDB "< 64MB per cache" typical). Electric's own TS client keeps rows in memory only and leans on the browser HTTP cache (`max-age=604800` on the `offset=-1` response); TanStack DB adds optional SQLite/IndexedDB persistence and an outbox package.

**Q3. Live state, coalescing, rate limits.** Two families:
- Latest-state with frame pacing (drops intermediate states): mosh only, and only for the screen. Frame interval = SRTT/2 clamped to 20..250 ms; 8 ms collection after the first write; delayed ack 100 ms; server-side "echo ack" 50 ms (OBSERVED `src/network/transportsender.h:49-52`, `transportsender-impl.h:58-70, 94`; SOURCE paper). Rex's builder says it can "prioritize network traffic for the focused terminal in poor network conditions" (SOURCE, X post) but publishes no mechanism or numbers.
- Ordered, reliable, with batching by size or a short timer: VS Code terminal 5 ms coalescing plus character-count flow control 100,000 / 5,000 / 5,000; Zero poke parts flushed at 1 MiB or 100 patches, client applies merged pokes once per `setTimeout(0)`; Electric long-poll 20 s hold, SSE alternative, 10 MiB chunk cap; PowerSync 1000 ms upload throttle, 10 ms server yield, newer checkpoint interrupts lower-priority streaming; LiveStore no timers, batching by one-in-flight with 10/50/100 event caps; Zed one message per buffer op over SSH, worktree updates of up to 256 entries, FS watch 100 ms; ET 16 KiB packets, no timer.
- Only mosh and PowerSync skip work under pressure: mosh skips screen states; PowerSync skips to a newer checkpoint mid-stream. Everything else replays every message in order.

**Q4. Own input before confirmation.**
- Terminal prediction: mosh (epochs, underline above 80 ms SRTT, server echo-ack at 50 ms, wrong guesses removed within an RTT; 0.9% of keystrokes showed an erroneous prediction in the paper's traces). VS Code has an opt-in type-ahead (default `off`, 30 ms threshold, rollback by undo sequences). Rex, ET and Zed terminals do not predict (Rex: LEAD-grade third-party reports say prediction is planned, nothing from the builders).
- Local-first editing: Zed (CRDT replica; nothing to roll back, concurrent edits converge).
- Optimistic write plus rebase: Replicache/Zero (rewind to last server state, apply patch, replay pending mutations with id > lastMutationID, reveal atomically; server result wins), LiveStore (git-style rebase of pending events on a new upstream head), Linear (LEAD: rebase pending transaction onto server delta, rollback on rejection), TanStack DB (optimistic layer over synced rows, dropped when the handler resolves; with Electric the handler awaits the Postgres txid in the stream, default timeout 15 s; rollback on handler error).
- Freeze instead of rebase: PowerSync does not advance to a new server checkpoint while its upload queue is non-empty.

**Q5. First open.**
- Snapshot of the visible state first, history behind it: Rex (pause PTY, binary snapshot "just enough ... to start rendering", "ready frame", then raw bytes, scrollback "newest to oldest ... chunk by chunk"). Mosh's first frame is a diff from the blank state; there is no history at all ("Mosh synchronizes only the visible state of the terminal", SOURCE mosh.org FAQ).
- Lazy by need: Zed (worktree metadata in 256-entry chunks, file contents on open, ignored dirs unscanned until expanded), Zero (query-driven: client answers from local store at once with `unknown`/`cached`, server result `complete` later; `preload()` for larger sets), Linear (partial bootstrap and lazy models; full bootstrap served from cached snapshots), PowerSync (priorities 0..3; on-demand streams), TanStack DB (eager, on-demand, progressive modes).
- Cacheable initial log: Electric (`offset=-1` response cacheable by browser and CDN).
- Local warm start from disk: LiveStore (state DB read from OPFS), Replicache ("Start from disk: First 100KB in < 150ms"), Zero 1.11 (cold start ~7x faster after hydrating each query once).
- Cold LiveStore client replays the whole eventlog (no compaction, no partial sync).

**Q6. Dropped link and return.** Four patterns:
- Resume by acked state diff, no replay cache: mosh (sender diffs from the state it assumes the receiver has; roaming by "higher sequence number" source address; no retransmission of stale states).
- Resume by replaying an unacked tail: Zed SSH (`FlushBufferedMessages`, unbounded buffer), VS Code (`PersistentProtocol`, unacked queue, `ReplayRequest`, 3 h server grace), ET (sequence numbers plus 64 MiB backup ring; "Client is too far behind server" if exceeded).
- Resume from a position in a server log: Electric (offset + handle), Zero (baseCookie, server CVR diff), Replicache (cookie), LiveStore (persisted backend head), Linear (lastSyncId), PowerSync (per-bucket op id).
- Restart the handshake: Rex ("if a client is ever sort of out of sync for any reason, uh it could just restart this process", SOURCE video). Whether a short drop resumes the byte stream or re-handshakes is UNRESOLVED from primary sources; server keeps a dropped client "for up to 60 seconds, with connection_state set to lost" (SOURCE API reference).
- Every log-position system has a named "too far, start over" path: Electric `must-refetch`/409, Zero `ClientNotFound`/invalid baseCookie (default action reloads the page), LiveStore `backendId` mismatch, Linear full bootstrap, PowerSync per-bucket checksum mismatch re-download, ET "too far behind", VS Code grace expiry.

**Q7. Published numbers.** Measured: mosh paper (median keystroke response < 5 ms vs 503 ms SSH on EV-DO, ~70% of keystrokes predicted, 0.9% erroneous; LTE with a concurrent download 5.36 s SSH median vs < 0.005 s mosh; 50% round-trip loss 0.416 s vs 0.222 s median, mosh without prediction). Electric internal benchmark (6 ms write-to-client, "3ms for PostgreSQL ... and 3ms for Electric"; 0.17-0.27 ms per change). TanStack DB (~0.7 ms to update one row in a sorted 100,000-item collection on an M1 Pro). Replicache (scan 650 MB/s; reactive loop 3 ms p50 / 7 ms p95 with 16 MB cache). Zero (Gigabugs 1.2M rows "loads in less than 2 seconds"; relative release-note speedups on M5 Pro). Linear (CDC replication ~1 s p50; relative startup gains). Rex: none from the builders; a third-party tester measured `rex -S host ls` at 0.07-0.09 s five times on a wired LAN (LEAD). No builder numbers for Zed remote, VS Code Remote, ET, LiveStore (external dashboard not opened), PowerSync method.

---

## 1. mosh (deep)

### Q1 cut
- SOURCE (paper s2.3): sender sends "an Instruction: a self-contained message listing the source and target states and the binary 'diff' between them. This 'diff' is a logical one, calculated by the object implementation." Screen direction: "only the minimal message that transforms the client's frame to the current one". Input direction: "the diff contains every intervening keystroke".
- SOURCE (paper s3): "The client sends all keystrokes to the server, which applies them and maintains the authoritative state of the terminal, which it in turn synchronizes back to the client."
- OBSERVED: wire instruction carries `old_num`, `new_num`, `ack_num`, `throwaway_num`, diff (`src/network/transportsender-impl.h:311-314`); UDP, protocol version 2 "bumped for echo-ack" (`src/network/network.h:53`).

### Q2 near side
- OBSERVED: receiver keeps a list of received states; "limit on state queue" 1024 (`src/network/networktransport-impl.h:118`); sender keeps up to 32 sent states and erases from the middle beyond that (`transportsender-impl.h:212-222`). In memory only.
- SOURCE (mosh.org FAQ): "Mosh synchronizes only the **visible** state of the terminal." Workaround named there: run screen or tmux on the remote side.
- SOURCE (paper s6/related work, prior file): accurate scrollback during `cat` of a large file is a known weakness.

### Q3 live state
- OBSERVED `src/network/transportsender.h:49-54`: `SEND_INTERVAL_MIN = 20` ms, `SEND_INTERVAL_MAX = 250` ms, `ACK_INTERVAL = 3000`, `ACK_DELAY = 100`, `ACTIVE_RETRY_TIMEOUT = 10000`.
- OBSERVED `transportsender-impl.h:58-70`: "Try to send roughly two frames per RTT": interval = ceil(SRTT/2) clamped to [20, 250] ms.
- OBSERVED `transportsender-impl.h:55, 94`: `SEND_MINDELAY(8)` collection interval; next send = max(first-change + 8 ms, last send + interval). Client sets `set_send_delay(1)` "minimal delay on outgoing keystrokes" (`src/frontend/stmclient.cc:265`).
- SOURCE (paper): "when a process goes haywire and floods the terminal, network buffers do not fill up and increase latency, so unlike in prior work, Control-C and other interrupt sequences continue to work." 8 ms chosen as "the minimum of the curve" from traces (initial guess 15 ms). Cap 50 Hz "roughly the limit of human perception".
- OBSERVED `src/network/network.h:139-140`: `MIN_RTO = 50`, `MAX_RTO = 1000` ms. Paper: SSH/TCP "generally cannot detect a dropped keystroke in less than a second".
- INFERRED: intermediate screen states are never sent if a newer one exists at send time, because the diff is computed from `assumed_receiver_state` to `current_state` at send time (`transportsender-impl.h:154`).

### Q4 own input first
- SOURCE (paper s3.2): predictions in "epochs ... either all of the predictions in an epoch will be correct, or none will. An epoch begins tentatively, making predictions only in the background." Hard-to-predict keys (arrows, control characters) increment the epoch. "Occasional mistakes can be removed within an RTT and do not cause lasting effect."
- SOURCE: correction signal is server-side: "a server-side timeout of 50 ms ... an 'echo ack' field, representing the latest keystroke that has been presented to the application for at least 50 ms ... The client has no timeouts of its own". Cost named: "the server often sends an extra datagram 50 ms after a keystroke".
- OBSERVED `src/frontend/terminaloverlay.h:215-225`: show predictions when SRTT > 30 ms (cured at <= 20); underline when > 80 ms (cured at <= 50); prediction outstanding 250 ms is a glitch; 5000 ms forces underline; 10 quick confirmations with >= 150 ms spacing cure the glitch trigger. Modes `Always, Never, Adaptive, Experimental` (`:271-274`), default Adaptive (`:311`).
- OBSERVED `src/frontend/terminaloverlay.cc` `cull` (~lines 428-530): `IncorrectOrExpired` tentative prediction kills its epoch; a confirmed wrong one resets all predictions; `Correct` advances `confirmed_epoch`.

### Q5 first open
- INFERRED from Q1/Q2 source: the first server frame is a diff from the initial blank state to the current screen; size bounded by one screen. No history is sent.

### Q6 drop and return
- SOURCE (mosh.org): "Every time the server receives an authentic packet from the client with a sequence number higher than any it has previously received, the IP source address of that packet becomes the server's new target". Heartbeat at least every 3 s.
- SOURCE (paper): "SSP does not need to maintain a replay cache" (prior file).
- OBSERVED `transportsender-impl.h:256-275`: the sender gives "benefit of the doubt" to unacknowledged states sent within timeout + ACK_DELAY; older ones fall back to the last acknowledged state, so after an outage the next diff is from the last acked screen to now (one screen, not a backlog).
- OBSERVED `src/network/network.h:145-146`: `SERVER_ASSOCIATION_TIMEOUT = 40000` ms, `PORT_HOP_INTERVAL = 10000` ms (client changes source port if no round trip succeeds). Server without any client gives up after 60 s only if it never heard from one (`src/frontend/mosh-server.cc:717, 943`); otherwise unlimited unless `MOSH_SERVER_NETWORK_TMOUT` is set (`:394-404`).

### Q7 numbers (SOURCE, paper s4; traces from six users, ~40 h, 9,986 keystrokes, replayed)
- Sprint EV-DO (avg RTT ~0.5 s): median keystroke response mosh < 5 ms (draft paper: 4.8 ms), SSH 503 ms; mean 173 ms vs 515 ms. ~70% of keystrokes displayed instantly; 0.9% erroneous predictions, mostly word-wrap.
- Verizon LTE with concurrent TCP download: SSH median 5.36 s, mean 5.03 s; mosh median < 0.005 s, mean 1.70 s.
- MIT to Singapore EC2: SSH median 273 ms; mosh < 5 ms median, mean 86 ms, sigma 132 ms.
- netem 100 ms RTT, 29% loss each way (50% round trip), no prediction: SSH median 0.416 s, mean 16.8 s; mosh 0.222 s, mean 0.329 s.
- Caveat stated in the paper: the algorithm was "unfrozen" afterwards (collection interval moved to 8 ms, echo ack added).

---

## 2. Rex by Superlogical (deep; closed source)

Primary anchors used: Superlogical docs and updates pages (fetched live 2026-12-04), Mitchell Hashimoto's architecture video (YouTube `Y6nFMmUPzXM`, 2026-09-02, transcript is auto-captions so wording is approximate), his X post of 2026-12-02 (text seen through a search index, not opened directly). Everything else is LEAD.

### Q1 cut
- SOURCE (video ts 203-257): after the handshake "we take the PTY bytes, we tee them off to all the clients, and we send them raw, like SSH ... we assume that everybody is running a compliant, performant, uh correct terminal emulator ... There is no internal parsing. If the server actually starts parsing slower, the client is still parsing at full speed."
- SOURCE (video ts 263-295): input goes the other way and is serialized: "there's still sort of one writer, there's multiple readers ... distributed system of synchronized finite state machines". A client that mis-parses only shows wrong data; "the central server still always going to be correct".
- SOURCE (X post, 2026-12-02): "merge terminal/transport/multiplexer ... and ship the full pty stream to the clients and expect the clients to run full terminal emulators."
- SOURCE (API reference https://www.superlogical.com/rex/docs/reference/api, `data.connect`): "A data connection streams a block's content as it changes, such as a terminal's output." Obtained with a one-time ticket, then "open a WebSocket to `/api/data` on the server and send the ticket in the HELLO message"; example subprotocol `rex.data.terminal.v1`.
- SOURCE (video ts 449-462): each split "has its own connection to this binary protocol".
- SOURCE (remote access docs): transports are SSH (runs your system `ssh`), built-in Tailscale (HTTPS), Tailscale Serve, tailnet address (plain HTTP over Tailscale), plain HTTP with `--allow-anonymous`.
- INFERRED: transport is TCP-based (WebSocket over HTTP(S) or SSH). LEAD (community doc github.com/Parsifa1/rexdr `docs/rex-server.md`): "1 control WS + N data WS (one per visible block)", "no QUIC or mosh-style local echo".

### Q2 near side
- SOURCE (video ts 330-354): each client runs a full libghostty terminal; "the client fully owns the viewport state", so clients scroll independently.
- SOURCE (what-is-rex docs): the server "keeps each terminal's screen and history and keeps running when no app is connected." Server persists sessions/layout in `servers/<id>/snapshot` on disk (session-restore docs).
- UNRESOLVED: whether the client caches anything on disk between launches; how much scrollback the server holds; whether scrollback survives a server restart (docs say restart "brings back every session, tab and pane"; programs resume only via the resume protocol).

### Q3 live state
- SOURCE: raw ordered bytes; no published coalescing interval or rate limit.
- SOURCE (X post): "Rex has full visibility into what you're doing across terminals, so we can do things like prioritize network traffic for the focused terminal in poor network conditions." No mechanism or numbers given.
- SOURCE (marketing, https://www.superlogical.com/rex): protocol "Designed for multiplexing: low latency and high throughput, so every keystroke stays responsive however much is streaming." Advertised, not measured.
- UNRESOLVED: flow control for a slow client (whether bytes are dropped, buffered, or the client is re-handshaken).

### Q4 own input first
- No prediction published by the builders. LEAD: alteroid.com (2026-11-28) "it doesn't yet offer Mosh's predictive text. Early reports say the team plans something along those lines." LEAD: rexdr community doc reports Rex ≈ SSH ≈ 263-265 ms keystroke-to-echo at +250 ms RTT (community measurement, method not given).

### Q5 first open
- SOURCE (video ts 117-196): on client connect the server "pauses processing ... of the current PTY bytes", sends "a custom hand-designed bit by bit binary protocol" with "just enough terminal state, screen state ... dimensions, mouse cursor state", "We defer for later things like scrollback history." Then "a frame type called a ready frame. When the client reaches the ready frame, they're able to immediately show the terminal, and the user could start doing selection, could start typing ... could start scrolling". Then the server "unpauses".
- SOURCE (video ts 299-330): scrollback streams in the background "newest to oldest ... chunk by chunk"; scrolling beyond what has arrived shows "blank with sort of a loading state".
- INFERRED: the pause makes the snapshot correspond to an exact byte position in the stream, so the first live byte sent follows the snapshot exactly (the same "snapshot labelled with a position" pattern as CME and k8s in the prior file). The builder does not state this reason.
- LEAD: rexdr doc lists cold start and reconnect as the same ~6 serial RPCs plus one ticket and WebSocket per visible pane, "~1.5 s+" on a 250 ms link (community observation of server logs).

### Q6 drop and return
- SOURCE (video ts 359-365): "if a client is ever sort of out of sync for any reason, uh it could just restart this process, you know, start from the beginning, reset the the terminal frames."
- SOURCE (API reference): "If a client's connection drops without closing, the client stays in the list for up to 60 seconds, with `connection_state` set to `lost`, so it can reconnect." "An owner whose connection drops gets each of its blocks back when it reconnects".
- SOURCE (privacy docs): Rex for Mac "stays connected to them, and reconnects at launch, until you remove them."
- LEAD (sulat.com 2026-11-18): `rex forward` reconnects and keeps its blocks but open TCP connections are reset.
- UNRESOLVED: whether a reconnecting client resumes the byte stream from an offset or always re-runs the snapshot handshake. No primary source says.

### Q7 numbers
- None from the builders on latency or size. "over 100,000 daily active testers" (X post) is a usage figure. LEAD: 0.07-0.09 s per `rex -S mini ls`, five runs, wired LAN (dev.classmethod.jp 2026-10-31). LEAD: 10,000 sessions in 3.8 GB (adityainamdar substack; not traced to the builders).

---

## 3. Zero and Replicache (Rocicorp, deep)

### Q1 cut
- SOURCE (Replicache how-it-works): pull returns "a new cookie, a patch, and lastMutationIDChanges"; push sends mutations = "the name of the mutator invoked, and its arguments" with sequential mutation ids. In classic Replicache the poke is "a contentless hint ... that they should pull."
- OBSERVED (Zero): the poke carries the data. `pokeStart{pokeID, baseCookie}`, `pokePart{rowsPatch, lastMutationIDChanges, desiredQueriesPatches, gotQueriesPatch, mutationsPatch}`, `pokeEnd{cookie, cancel?}`. Parts flush at `POKE_PART_FLUSH_THRESHOLD_CHARS = 1024 * 1024` or `PART_COUNT_FLUSH_THRESHOLD = 100` (`packages/zero-cache/src/services/view-syncer/client-handler.ts:184-185, 432-433`). DeepWiki also reports binary poke chunks from protocol version 52 (not checked in source; label INFERRED-from-DeepWiki).
- SOURCE (Zero queries docs): only query names and arguments go up for reads; "Zero-cache then runs this ZQL against the server-side data ... sends row changes back to the client".

### Q2 near side
- SOURCE (Zero queries docs): "the data it stores on the client (IndexedDB in the browser, SQLite on React Native)"; queries have a TTL, default 5 min, max 10 min, and "The TTL clock only ticks while Zero is running". Zero "syncs the *union* of all active queries' results".
- SOURCE (Replicache performance): "Total data size < 64MB per cache"; "You can store hundreds of MB in a Replicache Client View" (how-it-works).
- SOURCE (zero-cache-config, prior file): server keeps a CVR per client group "to determine the diff to send on reconnect".

### Q3 live state
- OBSERVED `packages/zero-client/src/client/zero-poke-handler.ts:53-60`: the client "debounces pokes, only poking Replicache with a merged poke at most once per scheduled callback (using setTimeout). This debouncing avoids wastefully computing separate diffs and IVM updates for intermediate states. setTimeout is used instead of requestAnimationFrame to ensure pokes are delivered even when the tab is in the background". `mergePokes` throws on "unexpected cookie gap" (`:305-320`).
- SOURCE (zero-cache-config): yield threshold 10 ms default in IVM; slow-hydrate log at 100 ms.
- INFERRED: coalescing is of already-received complete pokes; nothing is dropped. Every poke is applied, merged.

### Q4 own input first
- SOURCE (Zero mutators docs): "When a mutator is invoked, it initially runs on the client ... Any changes are immediately applied to open queries"; then on the server; "Any pending mutations which have been applied to the server have their local effects rolled back." Client run "almost always < 1 frame".
- SOURCE (Replicache how-it-works): "it *rewinds* the state of the Client View to the last version it got from the server, applies the patch ..., and then replays any pending mutations on top. It then atomically reveals this new state". "the server is authoritative".
- OBSERVED `packages/replicache/src/sync/pull.ts:353-394`: pending = local commits with `mutationID > syncHead.getMutationID(clientID)`, replayed lowest-first on the sync head.

### Q5 first open
- SOURCE (Zero queries docs): a query "initially runs on the client ... Any matching data is returned immediately"; result types `unknown`, `cached` ("the server confirmed during a previous session"), `complete`. `preload()` exists because "preload queries are often much larger than a screenful of UI". Ordering caveat: local results are a prefix of server results only if the same sort was preloaded; otherwise "the user will probably see the results shuffle around."
- SOURCE (Replicache performance): "Start from disk: First 100KB in < 150ms".
- SOURCE (Zero 1.11 notes): "With 13 queries and about 30,000 local rows, startup is about 7x faster" (M5 Pro).

### Q6 drop and return
- OBSERVED `client-handler.ts`: server parses the client's `baseCookie` from the connection URL; a malformed one is reported as `InvalidConnectionRequestBaseCookie` "which makes it reset its local state" (`:635-650`).
- OBSERVED `packages/zero-client/src/client/zero.ts:339-345, 778-790`: on `ClientNotFound` ("Server could not find state needed to synchronize this client") the default is `reloadWithReason` unless the app supplies `onClientStateNotFound`.
- SOURCE (zero-cache-config, prior file): "Purging a CVR forces the next connection from that client group to sync from scratch."
- OBSERVED `packages/zero-client/src/client/reconnect-backoff.ts:8,16`: `FAST_RECONNECT_INITIAL_MS = 500`, doubling; `STABLE_CONNECTION_MS = 5_000`.
- SOURCE (zero-cache-config): "View Syncer Hydration Budget" caps re-hydrating a reconnecting client's inactive queries (off by default).

### Q7 numbers
- SOURCE (zero.rocicorp.dev): "Our Gigabugs demo has 1.2 million rows, instant interactions, and loads in less than 2 seconds" (advertised; method not stated).
- SOURCE (Replicache performance): read 1 value < 1 ms; scan 650 MB/s; reactive loop with 16 MB cache 3 ms p50 / 7 ms p95, 64 MB 3.5 ms / 7 ms; "Average push-pull round trip latency: 100's of ms" (expected workload). Device not stated in the extract.

---

## 4. ElectricSQL with TanStack DB (deep)

### Q1 cut
- SOURCE (Electric HTTP API docs): `GET /v1/shape` returns shape log entries (row operations) with `offset` and `handle`; control messages `up-to-date` ("the client has all the data that the server was aware of when fulfilling the request") and `must-refetch` ("throw away their local shape data and re-sync from scratch").
- Writes do not go through Electric. SOURCE (TanStack electric-collection docs): "Handlers persist mutations to the backend and wait for Electric to sync the changes back."

### Q2 near side
- OBSERVED: the Electric TS client keeps no row data on disk; only an expired-shapes list and an up-to-date cursor in `localStorage` (`packages/typescript-client/src/expired-shapes-cache.ts:40-56`, `up-to-date-tracker.ts:9-14`, "localStorage writes are throttled to once per 60 seconds").
- OBSERVED `packages/sync-service/lib/electric/shapes/api/response.ex:318-328`: the `offset=-1` response is `public, max-age=604800, s-maxage=3600, stale-while-revalidate=2629746`, so the browser HTTP cache can hold the initial log for a week.
- SOURCE (TanStack DB overview): "SQLite persistence — retain Collection rows across restarts and save sync metadata for supported adapters"; the optimistic layer is separate from synced data. SOURCE (DeepWiki summary of TanStack/db, not source-checked): `@tanstack/offline-transactions` keeps an outbox in IndexedDB with localStorage fallback.

### Q3 live state
- OBSERVED `packages/sync-service/lib/electric/config.ex:64`: `long_poll_timeout: 20_000`. SOURCE docs: server "holds open the request until either a timeout ... or when new data is available".
- OBSERVED `packages/sync-service/lib/electric/shapes/api.ex:56`: `sse_timeout: 60_000`; SSE live responses cached for `sse_timeout/1000 - 1` s "to enable request collapsing" (`response.ex:331-342`). Long-poll live responses `max-age=5, stale-while-revalidate=5` (`:345-350`).
- OBSERVED `packages/sync-service/lib/electric/shape_cache/log_chunker.ex:4`: 10 MiB chunk threshold.
- SOURCE (HTTP docs): client "falls back to long polling after 3 consecutive quick-close attempts" when a proxy buffers SSE.
- SOURCE (TanStack DB overview): live queries via d2ts differential dataflow update "incrementally (rather than by re-running the whole query)".

### Q4 own input first
- SOURCE (TanStack DB overview): "The collection maintains optimistic state separately from synced data. When live queries read from the collection, they see a local view that overlays the optimistic mutations on top of the immutable synced data. The optimistic state is held until the handler resolves".
- SOURCE (electric-collection docs): handler returns Postgres txid; `awaitTxId(txid, timeout?)`, default 15 s; "TanStack DB blocks sync data until the mutation is confirmed"; "Support optimistic updates with transaction matching and automatic rollback on errors". Failure mode named: txid read outside the writing transaction never arrives, so the wait "stalls indefinitely, eventually timing out".
- SOURCE (same): "almost always the data will be synced back in under 2 seconds" (in the context of a crude timeout-based alternative; not a measurement).

### Q5 first open
- SOURCE (HTTP docs): initial request `offset=-1`, paged, ends with `up-to-date`; cacheable (Q2).
- SOURCE (TanStack DB overview): sync modes Eager (default), On-demand ("Loads only what queries request"), Progressive ("Loads query subset immediately, syncs full dataset in background").
- SOURCE (electric-collection docs): persisted resumes must verify the cached rows; otherwise "Electric starts a fresh snapshot instead of using the saved offset and handle."

### Q6 drop and return
- SOURCE (HTTP docs): live requests need `offset` + `handle`; `must-refetch` forces re-sync from `offset=-1`. OBSERVED (`response.ex:299-307`): 409 responses cached `max-age=60` with a handle, `1` without, "to avoid surges of traffic hitting the server whenever a shape is invalidated".
- SOURCE (electric-collection docs): "With the default backoff, five failed attempts take from under a second to about 15 seconds"; a short outage after the first up-to-date "leaves the health tree unchanged, so a blip does not flap it".

### Q7 numbers
- SOURCE (Electric benchmarks page, internal runs, hardware not in extract): many independent shapes with optimised where clauses, write-to-client latency "flat at 6ms ... 3ms for PostgreSQL to process the write operation and 3ms for Electric to propagate it"; non-optimised `ILIKE` "a tenth of a second for 10,000 shapes"; write processing "0.17-0.27 milliseconds per change (4000 - 6000 row changes per second)"; Cloud: 100k to 1M concurrent users at 960 transactions/min (graph only).
- SOURCE (TanStack DB overview): "Updating one row in a sorted 100,000-item collection completes in ~0.7ms on an M1 Pro MacBook".

---

## 5. Others (summaries; full evidence in the helper files)

- Zed remote: protobuf envelopes over SSH stdio; CRDT buffer replica local; worktree metadata streamed in 256-entry chunks; reliable layer buffers unacked envelopes and replays on reconnect (`FlushBufferedMessages`); project layer does nothing on `Reconnected`; daemon stays 10 min without a client; terminals are local PTYs running `ssh -t`, no reconnect logic found. Advertised "120 frames per second" UI. See `remote-editors.md` s1.
- VS Code Remote: PTY on server; output coalesced 5 ms; flow control 100,000/5,000/5,000 chars; `PersistentProtocol` replays unacked messages; server grace 3 h; reattach sends a serialized headless-xterm screen plus 100 lines default; opt-in type-ahead with rollback. See s2.
- Eternal Terminal: raw PTY bytes in ≤16 KiB encrypted packets with sequence numbers; 64 MiB backup plus 64 MiB disconnected buffer; on reconnect each side sends last received sequence and the other replays; no local echo. See s3.
- LiveStore: events cross; OPFS SQLite eventlog plus state DB, in-memory SQLite per tab; synchronous local commit, git-style rebase; batch caps 10/50/100, no timers; cold client replays full eventlog; reset only on backend identity change. See `sync-engines-b.md` s1.
- Linear: sync actions (full rows) down, mutations up; IndexedDB plus MobX pool; bootstrap from cached snapshots, partial/lazy models; resume by lastSyncId; CDC ~1 s p50. Client mechanics are LEAD-grade (reverse engineering, CTO-endorsed). See s2.
- PowerSync: per-bucket row ops plus checksummed checkpoints down, CRUD queue up via your API; SQLite on client; client does not advance checkpoint while uploads pending; priorities 0..3; resume per-bucket op id; checksum mismatch re-downloads a bucket. See s3.

### Verification of helper files
I re-read these constants in the helpers' clones: Zed `RemoteClientEvent::Reconnected => {}` (`crates/project/src/project.rs:3995`); VS Code `throttleBy: number = 5` (`terminalDataBuffering.ts:28`) and 100000/5000/5000 (`platform/terminal/common/terminal.ts:920-935`); ET `MAX_BACKUP_BYTES`/`DISCONNECT_BUFFER_BYTES` 64 MiB (`src/base/BackedWriter.hpp:32-34`); LiveStore batch 10/50 (`LeaderSyncProcessor.ts:148-149`); PowerSync `retryDelayMs 5000`, `crudUploadThrottleMs 1000` (`options.ts:26-27`). All matched. I did not re-check their SOURCE quotes.

---

## Comparison table

Labels in cells: O = OBSERVED, S = SOURCE, L = LEAD, I = INFERRED, U = UNRESOLVED.

| System | Q1 cut | Q2 near side | Q3 live state / coalescing | Q4 own input first | Q5 first open | Q6 drop and return | Q7 published numbers |
|---|---|---|---|---|---|---|---|
| mosh | Screen-state diffs down, every keystroke up, UDP (S, O) | Current screen in memory; ≤1024 recv states; no scrollback (O, S) | Latest state; frame = SRTT/2 in 20..250 ms, 8 ms collect, skips states (O, S) | Epoch prediction, underline >80 ms, 50 ms server echo-ack, fixed within RTT (S, O) | Diff from blank to current screen (I) | Roam by higher seq; diff from last acked state; no replay cache (S, O) | <5 ms vs 503 ms median on 3G; 70% predicted; 0.9% wrong (S, measured traces) |
| Rex | Snapshot then raw PTY bytes per block over WebSocket; input serialized up (S) | Full libghostty emulator per client; server holds screen and history (S); client disk cache U | Raw ordered bytes; focused-terminal priority claimed, no numbers (S); flow control U | No prediction from builders (S by absence); planned per reports (L) | Pause PTY, minimal binary snapshot, ready frame, scrollback newest-first in chunks (S) | Out of sync: restart handshake (S); 60 s `lost` grace (S); byte resume U | None from builders; 0.07-0.09 s CLI call on LAN (L) |
| Zed remote | Protobuf envelopes: CRDT ops, worktree metadata; terminals via separate `ssh -t` (O, S) | CRDT buffer replicas, worktree snapshot in memory; unsaved edits on local disk (O, S) | One msg per op; worktree ≤256 entries/msg; FS 100 ms; LSP 100 ms/1 s (O) | Local CRDT edit; converges, nothing to roll back (O, I) | Metadata first, contents on open, unscanned dirs lazy (O) | Replay unacked envelopes; app ignores reconnect; 3 tries then read-only (O) | "120 frames per second" UI, advertised (S) |
| VS Code Remote | RPC; doc text on open then changes; terminal data events (O, S) | Text models in renderer; unacked queue (O) | Terminal 5 ms coalesce; 100k/5k char flow control (O) | Opt-in type-ahead, 30 ms, rollback; default off (O) | Files on demand (I); terminal replay 100 lines (O) | Replay unacked; 3 h grace; serialized screen on reattach (O) | None found (U) |
| Eternal Terminal | Raw PTY bytes, ≤16 KiB packets, seq numbers, TCP (O, S) | 64 MiB backup ring both ends (O) | Stream, no timer; backpressure when disconnected (O) | None (I) | SSH bootstrap then stream (S) | Exchange last seq, replay missing packets; fail if too far behind (O, S) | None found (U) |
| Zero / Replicache | Row patches in pokes with base cookie to cookie; mutations (name+args) up (O, S) | IndexedDB/SQLite; union of active queries; TTL 5 min default (S) | Parts 1 MiB/100 patches; client merges pokes per setTimeout(0) (O) | Run mutator locally; rewind, apply patch, replay pending; server wins (S, O) | Local answer at once (`unknown`/`cached`), server `complete` later; preload (S) | baseCookie + server CVR diff; ClientNotFound reloads page by default (O, S) | 1.2M rows load <2 s (S, advertised); reactive loop 3/7 ms p50/p95 (S) |
| Electric + TanStack DB | Shape log rows with offset+handle; writes via own API (S) | Electric: memory + HTTP cache; TanStack: optimistic layer, optional SQLite (O, S) | Long-poll 20 s or SSE; 10 MiB chunks; CDN collapsing (O, S) | Optimistic overlay until handler resolves; await Postgres txid, 15 s default; rollback on error (S) | `offset=-1` cacheable 1 week; eager/on-demand/progressive (O, S) | Resume offset+handle; `must-refetch`/409 resync from -1 (S, O) | 6 ms write-to-client (S, internal benchmark); 0.7 ms row update in 100k collection, M1 Pro (S) |
| LiveStore | Named events with seq numbers; never rows (S, O) | OPFS SQLite eventlog + state DB, in-memory SQLite per tab, kept forever (S) | No timers; one in flight; caps 10/50/100 events (O) | Synchronous local commit; rebase pending on new head (S, O) | Warm: state DB from OPFS; cold: replay whole log (S, I) | Persisted backend head; reset only on backendId change (S, O) | External dashboard, not read (U) |
| Linear | Sync actions with full rows down; batched GraphQL mutations up (S, L) | IndexedDB + MobX pool, lazy models (S, L) | Microtask batching of mutations (L); server coalescing U | Mutate in memory, persist txn, rebase on delta, rollback on reject (L) | Bootstrap from cached snapshots; partial and lazy (S, L) | Checkpoint lastSyncId, streamed delta; full bootstrap if missing/outdated (S, L) | CDC ~1 s p50; relative startup gains (S) |
| PowerSync | Bucket row ops + checksummed checkpoints down; CRUD queue to your API (S) | SQLite oplog, data, crud tables (S) | Upload throttle 1 s; newer checkpoint interrupts lower priority (O) | Local write applied; no checkpoint advance while queue non-empty (S) | Priorities 0..3; compacted buckets; on-demand streams (S) | Per-bucket op id; checksum mismatch re-downloads bucket (S) | 2k-20k ops/s per client, 1M rows; method not stated (S) |

---

## Mechanisms that appear in more than one system

1. **Server-authoritative state, near-side replica that renders locally.**
   Seen in: mosh (screen), Rex (full emulator per client), Zed (CRDT buffers), Zero/Replicache, LiveStore, Linear, PowerSync, TanStack DB.
   Buys: reads and scrolling never wait on the network. Rex: "the client fully owns the viewport state", so clients can "scroll on your own". Zero: "Any matching data is returned immediately".
   Costs: the client must run the full interpreter. Rex: "it does require that every connecting client be a very smart, high-functioning ... compliant client". Zero: local results may not be a prefix of server results, so "the user will probably see the results shuffle around" unless preloaded. Mosh loses scrollback.

2. **Snapshot labelled with a stream position, then live stream after it; history later or lazily.**
   Seen in: Rex (pause PTY, snapshot, ready frame, then bytes; scrollback newest-first), VS Code terminal reattach (serialized screen, then data), Electric (`offset=-1` then live from offset), Linear (cached snapshot then delta from lastSyncId), Zero (cookie), PowerSync (checkpoint).
   Buys: first paint without waiting for history. Rex: "We send out just enough so that the client can start rendering".
   Costs: scrolling past what has arrived shows a placeholder. Rex: "you're just going to see blank with sort of a loading state". Linear: a snapshot cannot be older than what the client has seen ("you can't load from a snapshot that is older than that").

3. **Resume from the last acknowledged position, with a named fallback to start over.**
   Two kinds:
   - Replay an unacked tail: Zed, VS Code, ET.
   - Server log position: Electric, Zero, Replicache, LiveStore, Linear, PowerSync.
   Buys: a short drop heals without a redraw or a refetch. Zed's project layer does literally nothing on reconnect.
   Costs: memory for the tail or log, plus a hard edge when it runs out.
   - ET caps at 64 MiB and fails with "Client is too far behind server".
   - Zed's buffer is unbounded (O).
   - VS Code holds 3 h.
   - Every log system has a reset path: `must-refetch`, `ClientNotFound` page reload, `backendId` reset, full bootstrap, bucket re-download.

4. **Latest-state transfer that skips intermediate states, paced to the link.**
   Seen in: mosh (screen); PowerSync (newer checkpoint interrupts lower-priority streaming). Partial cases: Zero merges queued pokes before applying them, and Electric/CDN collapse identical live requests. Neither of those two drops data.
   Buys: mosh says "network buffers do not fill up and increase latency, so ... Control-C and other interrupt sequences continue to work", and its loss test shows median 0.222 s vs 0.416 s for SSH.
   Costs: intermediate output is gone. The mosh paper names the "cat"ing of a large file into scrollback. The FAQ says it "synchronizes only the visible state".

5. **Bounded coalescing window on an ordered stream.**
   Seen in: VS Code 5 ms (terminal output); mosh 8 ms collection; Zero `setTimeout(0)` poke merge; Zed 100 ms for FS and LSP progress; PowerSync 1 s upload throttle; Linear microtask mutation batching (L).
   Buys: fewer messages and fewer recomputations. Zero: "avoids wastefully computing separate diffs and IVM updates for intermediate states". VS Code: "reduce the amount of messages going to the renderer".
   Costs: up to the window of added latency. Mosh picked 8 ms because "too short could cause the server to send a tiny initial datagram ... But too long would hurt the responsiveness".

6. **Flow control by consumer acknowledgement.**
   Seen in: VS Code terminal (pause at 100,000 unacked chars); Electric/Replicache/Kafka-style pull (a slow reader just asks later); ET backpressure into the PTY when disconnected.
   Buys: a flooding program cannot starve other traffic on the shared link. VS Code: "not flooding the connection is the important thing as it's shared with other core functionality".
   Costs: the producer stalls; ET stops reading the PTY. The sources do not say what the user sees during the stall (U).

7. **Optimistic local apply, then rebase or rollback when the authority answers.**
   Seen in: Replicache/Zero, LiveStore, Linear (L), TanStack DB. Mosh's epoch prediction is the terminal analogue, and VS Code type-ahead copies it.
   Buys: input shows within a frame. Zero: "almost always < 1 frame". Mosh: under 5 ms median.
   Costs:
   - Mutation logic must exist twice (client and server).
   - Wrong guesses are visible briefly. Mosh: 0.9% of keystrokes.
   - Some systems need a confirmation signal from the far side: mosh's 50 ms echo-ack datagram, Electric's txid that "must" come from the same Postgres transaction or the wait stalls.
   - PowerSync avoids rebase by freezing server updates while uploads are pending. Its priority-0 escape hatch "may cause flickering or inconsistencies".

8. **A daemon on the far side that outlives the link.**
   Seen in: Rex server, Zed remote server (10 min idle), VS Code Server (3 h grace), ET `etterminal` (no timeout by default), mosh-server (no timeout unless configured).
   Buys: language servers, shells and agents keep running. Zed: "on reconnect your language servers are still fully initialized".
   Costs: the server must be installed and running on the far machine. This is a third-party observation about Rex: "requires running its daemon on remote machines" (L). The idle-timeout policy also has to be chosen.

---

## Gaps (could not establish)

- **Rex**:
  - Whether reconnect resumes the byte stream from an offset or always re-snapshots.
  - Per-client flow control for slow readers.
  - What "prioritize network traffic for the focused terminal" does mechanically.
  - Server scrollback limits.
  - Any builder latency numbers.
  - Whether input travels on the data WebSocket or the control connection.

  Only builder video, docs and an X post were available. The protocol is closed and the Rex Discord changelog was not read (login required).
- **Mosh**: I did not find a measured cost of the scrollback loss, or measured bandwidth.
- **Zero**:
  - The exact server rule that chooses an incremental CVR diff versus forcing a reset, beyond invalid cookie, `ClientNotFound` and purge.
  - Binary poke chunking (protocol 52) is from DeepWiki only.
- **Electric**:
  - Whether the server coalesces several Postgres transactions into one live response. DeepWiki could not confirm it, and I did not read `hold_until_change` fully.
  - The device and method behind the benchmark numbers.
- **TanStack DB**: the offline-transactions storage details come from a DeepWiki summary and were not source-checked.
- **Helper lanes**: their own gap lists apply. These are listed in `remote-editors.md` ("What I could not establish") and `sync-engines-b.md` ("Gaps").

## Searches that found nothing or only leads

- Perplexity: "Rex Superlogical local echo prediction typing latency remote disconnect reconnect behaviour". It returned leads only (alteroid, the rexdr community doc), with no builder statement about prediction.
- Perplexity: "Mitchell Hashimoto Rex protocol remote latency screen state sync design". It found the builder video and X post (used), plus third-party summaries.
- Perplexity, domain-restricted to Rocicorp: "Rocicorp Zero performance numbers zbugs hydration milliseconds rows client". It returned release-note relative speedups and the Gigabugs claim only, with no absolute latency distributions.
