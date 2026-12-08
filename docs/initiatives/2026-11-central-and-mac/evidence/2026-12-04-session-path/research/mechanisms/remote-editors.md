# Remote editors: how Zed Remote, VS Code Remote and Eternal Terminal make a far computer feel near

Lane: mechanisms / remote-editors. Research helper, evidence only, no design recommendation.
Date: 2026-12-04. Time-boxed to about 45 minutes.

Sources read:
- Zed source, shallow sparse clone of `zed-industries/zed` at commit `445c08aa996f` (2026-12-04). Paths below are relative to `crates/`. Docs from `docs/src/remote-development.md` in the same commit, and zed.dev.
- VS Code source, shallow sparse clone of `microsoft/vscode` at commit `9c908493eef7` (2026-12-04). Paths below are relative to `src/vs/`. Note: the Remote-SSH *extension* is closed source. The VS Code Server, IPC protocol, pty host and terminal code are in the open repo and are what I read.
- Eternal Terminal source, shallow clone of `MisterTea/EternalTerminal` at commit `dadf54dc4f13` (2026-12-03). Paths relative to the repo root. Site page eternalterminal.dev/howitworks.
- Clones live in `/private/tmp/claude-501/research-2026-12-04/mechanisms/remote-editors/{zed,vscode,et}` (scratch, reboot may wipe).

Labels: OBSERVED = I read the code (file:line). SOURCE = primary doc or builder write-up, with quote. INFERRED = my reasoning from named evidence. UNRESOLVED = not established.

---

## Headline findings (conclusions first)

1. **Zed and VS Code put the same thing under the app: a reliable message layer that buffers every sent message until the peer acks it, and replays the unacked tail after a reconnect.** Zed: every buffered envelope carries `ack_id = max_received`; the sender keeps a `VecDeque<Envelope>` and drops entries with `id <= ack_id`; on reconnect the client sends `FlushBufferedMessages` and both sides resend what is unacked (OBSERVED `remote/src/remote_client.rs:1716-1744, 1905-1923, 2031-2038`). VS Code: `PersistentProtocol` keeps `_outgoingUnackMsg`, sends acks at most 2 s late, and has a `ReplayRequest` message (OBSERVED `base/parts/ipc/common/ipc.net.ts:289-313, 821-833, 1045-1052, 1097-1121`). ET does the same thing one level lower: a byte-stream of encrypted packets with sequence numbers and a 64 MiB backup ring (OBSERVED `src/base/BackedWriter.hpp:32-34`, `BackedWriter.cpp:92-120`).
2. **Because the replay layer is below the app, Zed's project layer does nothing on reconnect.** `RemoteClientEvent::Reconnected => {}` (OBSERVED `project/src/project.rs:3995`). Buffers, worktree and LSP state are not resynced; the only resync is the message replay. The app only reacts when reconnect is *exhausted* (3 attempts) or the server is gone: then every buffer becomes read-only (OBSERVED `project/src/project.rs:3983-3993`, `project/src/buffer_store.rs:1142-1160`, `remote/src/remote_client.rs:171, 985-993`).
3. **The far side is a daemon that outlives the link.** Zed's server listens on three Unix sockets and waits 10 minutes for a new connection before exiting; each SSH connection runs a thin proxy that bridges stdio to those sockets (OBSERVED `remote_server/src/server.rs:532-583`; SOURCE docs "This mode will start the daemon if it is not running, and reconnect to it if it is"). VS Code's server keeps a session for 3 hours by default (`ReconnectionGraceTime`), overridable by `--reconnection-grace-time` (OBSERVED `ipc.net.ts:304`, `server/node/serverEnvironmentService.ts:112, 279`). ET's `etterminal` keeps the PTY alive and by default never times out a disconnected session (SOURCE `docs/protocol.md`, "`0`, the default, leaves the session up").
4. **Terminals are where the three differ most.**
   - **Zed**: the terminal is *not* carried by the Zed protocol. Zed spawns a local PTY that runs `ssh -t <host> <shell>` over the shared ControlMaster; raw terminal bytes cross inside a separate SSH channel; the terminal emulator (alacritty) is local (OBSERVED `project/src/terminals.rs:640-674`, `remote/src/transport/ssh.rs:2200-2238`, `terminal/src/alacritty.rs:184-188`; SOURCE docs "multiplex SSH connections for the Zed protocol itself, any terminals you open and tasks you run"). I found no reconnect logic in `terminal` or `terminal_view` (grep for "reconnect", case-insensitive, returned nothing), so a dropped link should end the terminal (INFERRED).
   - **VS Code**: the PTY runs on the server inside a pty host process. Output is coalesced for 5 ms, sent as data events over the same persistent RPC connection, and flow-controlled by character acks (pause above 100,000 unacked chars, resume below 5,000, client acks every 5,000). The server also feeds output into a headless xterm and, on reattach, sends a *serialized screen plus scrollback* (default 100 lines) as a replay event (OBSERVED `platform/terminal/common/terminalDataBuffering.ts:28-38`, `platform/terminal/common/terminal.ts:915-936`, `platform/terminal/node/ptyService.ts:841-845, 1063-1112`, `server/node/serverServices.ts:239-246`).
   - **ET**: raw PTY bytes in packets of at most 16 KiB, each with a sequence number; on reconnect each side sends the last sequence number it received and the other replays the missing packets from its backup (OBSERVED `src/terminal/TerminalServer.cpp:17, 100-108`, `src/base/BackedWriter.cpp:92-120`).
5. **Only VS Code shows the user's own terminal keystrokes before the far side echoes them**: an optional type-ahead addon predicts, draws predictions in a style (default dim), and rolls them back when the server output disagrees. Default `localEchoEnabled` is `off` (experiment `auto`), latency threshold 30 ms (OBSERVED `workbench/contrib/terminalContrib/typeAhead/common/terminalTypeAheadConfiguration.ts:27-46`, rollback in `.../browser/terminalTypeAheadAddon.ts:1186, 1232-1236`). Zed edits text locally on a CRDT replica, so the editor is local-first; ET has no local echo.

---

## 1. Zed remote development (deep)

### Q1. Where is the cut; what crosses
- **Application RPC messages, length-prefixed protobuf `Envelope`s, over the stdio of an SSH child process.** OBSERVED `remote/src/protocol.rs:37-51` (`write_message`: u32 little-endian length, then encoded envelope). SOURCE zed.dev/blog/dev-containers: "These two servers communicate over standard IO: Zed local spawns Zed remote in the remote destination, and sends it information via the subprocess's Stdin."
- **Buffer operations** (CRDT edits, undos, selections, diagnostics, completion triggers, line ending) cross as `UpdateBuffer { operations }`. In SSH mode each local operation is sent as its own message immediately: OBSERVED `project/src/project.rs:4137-4153` (`operations: vec![operation.clone()]`). Diagnostics are buffer operations too: OBSERVED `language/src/proto.rs:74-78` (`Operation::UpdateDiagnostics`).
- **File contents cross only when a buffer is opened**: `CreateBufferForPeer` first sends `Variant::State` (buffer state incl. base text), then the op history in chunks of 100 ops. OBSERVED `project/src/buffer_store.rs:1645-1672`, `language/src/proto.rs:143-166` (`CHUNK_SIZE: usize = 100`).
- **Worktree metadata (paths, kinds, ids, git status), not contents**, crosses as `UpdateWorktree` messages. OBSERVED `proto/src/proto.rs:968-1040`.
- **Terminal bytes do not cross the Zed protocol**; they cross in a separate SSH session (see headline 4).
- SOURCE docs/remote-development: "On your local machine, Zed runs its UI, talks to language models, uses Tree-sitter to parse and syntax-highlight code, and stores unsaved changes and recent projects. The source code, language servers, tasks, and the terminal all run on the remote server."

### Q2. What is kept on the near side
- A full **CRDT replica of each open buffer** in memory (`text::Buffer` with Lamport clock and version vector). OBSERVED `text/src/text.rs:62-64, 864-876` (local `edit` ticks the Lamport clock and returns an operation).
- A **replica of the worktree snapshot** (entries only) in memory, fed by `UpdateWorktree` (`Worktree::Remote`). OBSERVED `worktree/src/worktree.rs:904-913`; remote worktrees cannot load files themselves: "remote worktrees can't yet load files" (OBSERVED `worktree/src/worktree.rs:944-950`).
- The **unacked outgoing message queue** (`ChannelClient.buffer: Mutex<VecDeque<Envelope>>`), in memory, until acked. No size cap in `send_buffered` (OBSERVED `remote/src/remote_client.rs:1628, 2031-2038`).
- **Unsaved changes on local disk.** SOURCE docs: "unsaved changes are by default persisted locally, so that you do not lose work. You can always reconnect to the project at a later date and Zed will restore unsaved changes." SOURCE blog: "We also back up any unsaved changes locally, so you never lose your work." The storage code is in crates I did not read (UNRESOLVED: exact format and cadence).
- Tree-sitter parsing and highlighting are local (SOURCE docs quote above).

### Q3. How live state travels; coalescing and rate limits (numbers)
- **Buffer edits (SSH path)**: one `UpdateBuffer` message per local operation, no batching (OBSERVED `project.rs:4143-4152`). The 128-op batching (`MAX_BATCH_SIZE: usize = 128`, `ready_chunks`) applies to the *collab* path through `collab_client` (OBSERVED `project.rs:3616, 3629, 3647`).
- **Worktree updates**: each snapshot diff is split into messages of at most 256 updated entries and 256 removed entries (`MAX_WORKTREE_UPDATE_MAX_CHUNK_SIZE: usize = 256`, test value 2). OBSERVED `proto/src/proto.rs:967-1040`. During a scan, progress updates are emitted on a timer of `FS_WATCH_LATENCY = 100 ms`, which is also the file-watch debounce (OBSERVED `worktree/src/worktree.rs:84, 1391, 5448-5481, 6499-6510`). Sending waits for each callback to succeed and pauses (`waiting to resume updates`) until resumed (OBSERVED `worktree.rs:2239-2248`).
- **LSP**: progress throttled at `SERVER_PROGRESS_THROTTLE_TIMEOUT = 100 ms`; disk-based diagnostics debounced 1 s; pull-diagnostic cross-buffer delay 100 ms; workspace repull 2 s. OBSERVED `project/src/lsp_store.rs:176-181, 11907`.
- **Git diff recalculation** debounced at least 50 ms (`MIN_DELAY: u64 = 50`). OBSERVED `project.rs:4209-4216`.
- **Buffer open**: history ops in 100-op chunks (above).
- **Heartbeat**: ping every 5 s with 5 s timeout; 5 missed heartbeats trigger reconnect. OBSERVED `remote_client.rs:162-164, 830-921`.

### Q4. Showing own input before the far side confirms; correcting wrong guesses
- **Text editing is local-first by construction.** The local buffer applies the edit at once and produces a CRDT operation; the server replica applies it when causally ready. Remote ops whose dependencies are missing are deferred (`deferred_ops`, `apply_ops` → `flush_deferred_ops`). OBSERVED `text/src/text.rs:62, 903-915`. There is no "wrong guess" to roll back: concurrent edits converge by CRDT rules (INFERRED from the CRDT design; Zed's own write-up on its CRDT was not re-read in this lane).
- **Save is version-gated**: the server's `handle_save_buffer` waits until its replica has seen the version the client asked to save (`wait_for_version`). OBSERVED `project/src/buffer_store.rs:1463-1467`.
- **Terminal input is not predicted** (plain SSH PTY, INFERRED from headline 4).

### Q5. First open fast
- Worktree arrives as metadata only, streamed in 256-entry chunks as the server scans, with 100 ms progress ticks (above).
- **Ignored directories and directories beyond the scan depth outside a repo are not scanned** until expanded (`should_scan_directory`; `EntryKind::UnloadedDir`; client asks `ExpandProjectEntry`). OBSERVED `worktree/src/worktree.rs:6516-6533, 1112-1138`.
- File content is fetched on open only (Q1).
- SOURCE docs states a limit: "Zed does not currently handle opening very large directories (for example, `/` or `~` that may have >100,000 files) very well."
- Server binary download/upload is a one-time cost per version (SOURCE docs "Initializing the remote server").

### Q6. Dropped link and return
- **Detection**: heartbeat (5 × 5 s), or the proxy/IO task dying. OBSERVED `remote_client.rs:914-921, 929-965`.
- **Reconnect**: kill old SSH child, reconnect through the connection pool, start the proxy with the same `ConnectionIdentifier` (names the server's socket directory, so it re-joins the same daemon), handshake (15 s timeout), then resync (15 s timeout); up to `MAX_RECONNECT_ATTEMPTS = 3`. OBSERVED `remote_client.rs:165-171, 353-385, 678-760`.
- **Resume, not resync**: client queues `FlushBufferedMessages` *before* the handshake ("or its ack_id could cause the server to discard messages we missed while disconnected"), the server resends its unacked buffer, then the client resends its own. OBSERVED `remote_client.rs:1716-1744, 1905-1923`. The server runs the same `ChannelClient` (`proto_client_from_channels`), so both directions are buffered (OBSERVED `remote_server/src/server.rs:666`).
- **Far side keeps everything**: daemon persists; language servers stay initialized. SOURCE blog: "we initialize it as a daemon, so that when connections do drop the remote server continues running and on reconnect your language servers are still fully initialized." Daemon exits after `IDLE_TIMEOUT = 10 min` with no connection (OBSERVED `server.rs:539, 572-581`).
- **Project layer on reconnect: nothing** (`Reconnected => {}`). On exhaustion: buffers set read-only, waiters released (headline 2).
- **Contrast, collab path** (zed.dev server, not SSH): uses version-vector resync `SynchronizeBuffers`, where each side sends ops the other's version lacks (OBSERVED `project.rs:6534-6594`, `buffer_store.rs:1280-1340`); `Peer` keepalive 1 s, write timeout 2 s, receive timeout 10 s; client reconnect backoff 500 ms to 30 s (OBSERVED `rpc/src/peer.rs:92-94`, `client/src/client.rs:83-85`). So Zed has *both* mechanisms: message replay for SSH, state-diff resync for collab.
- **Terminal on drop**: separate `ssh -t` process; no reconnect code found (grep `-i reconnect` in `crates/terminal`, `crates/terminal_view`: no hits). Terminal session survival UNRESOLVED by test; INFERRED lost. The ControlMaster is started with `ControlPersist=no` (OBSERVED `ssh.rs:315-321`).

### Q7. Published numbers
- SOURCE blog (zed.dev/blog/remote-development, 2024-10-30): "The UI runs fully locally to give you 120 frames per second". Advertised; no measurement method given.
- SOURCE docs: >100,000-file directories handled poorly (qualitative).
- No published latency or bandwidth measurements for remote found (searched zed.dev for "Zed blog remote development SSH headless server architecture").

---

## 2. VS Code Remote (SSH / VS Code Server), briefer

### Q1. Cut
- Split by **extension kind**: UI and renderer local; "Workspace Extensions" run in a Remote Extension Host inside the VS Code Server. SOURCE code.visualstudio.com/api/advanced-topics/remote-extensions: "Workspace Extensions will run in a **Remote Extension Host** that sits in a small **VS Code Server**". Crossing traffic is RPC over the server connection; SOURCE docs/remote/faq: "All other communication between the server and the VS Code client is accomplished through ... SSH: An authenticated, secure SSH tunnel."
- **Text documents**: the text model lives in the local renderer; when a document is added the full text is sent (`lines: model.getLinesContent()`), later edits as change events (`$acceptModelChanged`). OBSERVED `workbench/api/browser/mainThreadDocumentsAndEditors.ts:418`, `mainThreadDocuments.ts:115`.
- **Terminal**: PTY on the server; data events cross the RPC connection (Q3). SOURCE docs/remote/ssh: "any terminal window you open in VS Code ... will automatically run on the remote host rather than locally."

### Q2. Near side
- Text models and editor state in renderer memory (OBSERVED above). Unacked outgoing messages in `_outgoingUnackMsg` (OBSERVED `ipc.net.ts:821, 1079-1081`). Local xterm.js terminal state (INFERRED from the renderer owning the terminal UI). Disk persistence of dirty files via hot exit is a general VS Code feature; not checked for remote (UNRESOLVED).

### Q3. Live state, coalescing (numbers)
- **Terminal output**: coalesced per terminal for 5 ms (`throttleBy: number = 5`) on the server before firing one data event. OBSERVED `platform/terminal/common/terminalDataBuffering.ts:28-38`, used at `platform/terminal/node/ptyService.ts:841-843` ("Data buffering to reduce the amount of messages going to the renderer").
- **Terminal flow control**: `HighWatermarkChars = 100000` pause, `LowWatermarkChars = 5000` resume, client acks every `CharCountAckSize = 5000`. The comment says why: "not flooding the connection is the important thing as it's shared with other core functionality." OBSERVED `platform/terminal/common/terminal.ts:915-936`, `platform/terminal/node/terminalProcess.ts:336-337, 615-616`.
- **Protocol acks** at most 2 s late; timeout when unacked > 20 s with no incoming data; keepalive every 5 s. OBSERVED `ipc.net.ts:289-313`.
- **Document changes**: per change event (OBSERVED `mainThreadDocuments.ts:115`). Batching for diagnostics from remote extensions: UNRESOLVED (not read).

### Q4. Own input first
- **Editor**: edits apply to the local model at once; extension hosts see them after. Conflicts between extension edits and user edits are handled by document version ids (INFERRED; the version check code was not read in this lane, UNRESOLVED).
- **Terminal type-ahead**: predictions drawn locally in a style, `localEchoLatencyThreshold` default 30 ms ("Length of network delay, in milliseconds, where local edits will be echoed on the terminal without waiting for server acknowledgement"), `localEchoEnabled` default `off`, `auto` = "Enabled only for remote terminals"; excluded programs by title; mispredictions rolled back by writing undo sequences (`_rollbackPredictions`). OBSERVED `typeAhead/common/terminalTypeAheadConfiguration.ts:27-46`, `typeAhead/browser/terminalTypeAheadAddon.ts:1181-1236`.

### Q5. First open
- Files read on demand through the remote filesystem provider (INFERRED from the extension-kind split and filesystem-provider routing quoted in the remote-extensions doc: "`vscode.workspace.fs` Routes by resource URI and filesystem provider"). I did not read the remote file service code (UNRESOLVED for any chunking or prefetch).
- Terminal reattach uses a bounded replay: `persistentSessionScrollback` default 100 lines ("Increasing this will restore more lines of scrollback at the cost of more memory and increase the time it takes to connect to terminals on start up"). OBSERVED `platform/terminal/common/terminalPlatformConfiguration.ts:403-405`, `server/node/serverServices.ts:244`.

### Q6. Drop and return
- Client retry waits `[0, 5, 5, 10, 10, 10, 10, 10, 30]` seconds, then 30 s repeatedly, until the grace time; then permanent failure event. OBSERVED `platform/remote/common/remoteAgentConnection.ts:660-705`.
- Server holds the session `ReconnectionGraceTime = 3 h` (default 10800 s, CLI-overridable), `ReconnectionShortGraceTime = 5 min` after a reconnect cycle. OBSERVED `ipc.net.ts:304-308`, `serverEnvironmentService.ts:112, 279`.
- On reconnect, `endAcceptReconnection` sends an ack and re-sends all unacked messages; either side can also send `ReplayRequest` (rate-limited to once per 10 s) when it sees a gap. OBSERVED `ipc.net.ts:952-1052`.
- **Terminal**: the server-side pty survives (grace time from server config); on reattach the client gets a replay event generated by serializing a headless xterm (`generateReplayEvent`, screen + scrollback). OBSERVED `ptyService.ts:1063-1112`. So VS Code sends *screen state* on reattach and *raw bytes* while live.

### Q7. Numbers
- Only the constants above. No published latency measurements found (searched code.visualstudio.com for "VS Code Remote Development architecture remote extension host terminal runs on remote").

---

## 3. Eternal Terminal, brief-to-medium

### Q1. Cut
- **Raw terminal bytes**, inside encrypted, sequence-numbered packets over one TCP connection; no terminal emulation on the server. SOURCE eternalterminal.dev/howitworks: "ET simply creates a pseudo-terminal on the server side and connect this pseudo-terminal to the client's terminal." Packet payload capped at `BUF_SIZE (16 * 1024)` per `TERMINAL_BUFFER`. OBSERVED `src/terminal/TerminalServer.cpp:17, 100-108`. Port forwarding shares the same connection (SOURCE `docs/protocol.md`, "Port Forwarding").

### Q2. Near side
- A `BackedWriter` backup of sent packets (encrypted) and a `BackedReader` sequence counter, in memory, on both ends. Cap: `MAX_BACKUP_BYTES = 64 MiB` while connected, plus up to `DISCONNECT_BUFFER_BYTES = 64 MiB` written while disconnected; when disconnected nothing is dropped and the writer returns `SKIPPED` once the disconnect cap is hit (caller waits). OBSERVED `src/base/BackedWriter.hpp:32-34`, `BackedWriter.cpp:20-50`.
- Newer code also has a server-side `SessionScrollback`: "A bounded, non-destructive, multi-reader ring of raw terminal output bytes" with absolute byte cursors and a `truncated` flag when a reader fell behind. OBSERVED `src/terminal/SessionScrollback.hpp:11-38`. (Used by an ET "control session"; how far it is used for reattach UNRESOLVED.)

### Q3. Live state
- Stream; output read from the PTY and sent in ≤16 KiB packets; when disconnected the server stops pulling once the writer cannot buffer `2 * BUF_SIZE` more (backpressure into the PTY). OBSERVED `TerminalServer.cpp:100-120`. No coalescing timer found.
- Keepalive: client sends every `keepaliveDuration` (default and max 5 s), kills the socket and reconnects if one is missed; server keepalive 11 s. OBSERVED `src/base/Headers.hpp:225-228`, `src/terminal/TerminalClient.cpp:699-709`, `TerminalClientMain.cpp:1156-1160`.

### Q4. Own input first
- None. Keystrokes are echoed by the far shell (INFERRED from raw PTY forwarding; third-party comparisons say the same, e.g. bigiron.cc "No local echo. Typing on a high-latency link feels like SSH." — a lead, not an anchor).

### Q5. First open
- SSH bootstraps and hands over a session key, then ET connects to `etserver` (SOURCE howitworks). No partial-sync concept; it is a stream.

### Q6. Drop and return
- Client retries every 1 s (OBSERVED `src/base/ClientConnection.cpp:278-281`). On reconnect: `RETURNING_CLIENT`, both sides exchange `SequenceHeader` (last received sequence number), then swap `CatchupBuffer`s of the missing encrypted packets. SOURCE `docs/protocol.md` lines 131-133. OBSERVED `src/base/Connection.cpp:119-209`.
- **Unit is packets, not bytes**, in the code: `messagesToRecover = sequenceNumber - lastValidSequenceNumber`; if the backup does not reach back far enough: "Client is too far behind server." (exception). OBSERVED `BackedWriter.cpp:92-120`. The howitworks page says "re-sends the last *M* bytes" — a doc/code difference.
- If one side lost history (new client process, `--attach`), a **reset recovery** starts both at sequence 0 under a new key; after an `etserver` restart the surviving `etterminal` re-registers and the shell is resumed. SOURCE `docs/protocol.md` lines 137-141.
- Session lifetime: unlimited by default; `--disconnect-timeout MINUTES` closes it. SOURCE `docs/protocol.md` line 127.

### Q7. Numbers
- 64 MiB + 64 MiB buffers, 16 KiB packets, 5 s / 11 s keepalives, 1 s retry (all constants above). No builder-published latency measurements found (searched "Eternal Terminal ET vs mosh latency reconnect scrollback comparison"; results were third-party comparisons only).

---

## Evidence table

| # | Claim | Label | Anchor |
|---|---|---|---|
| Z1 | Envelope framing: u32 LE length + protobuf | OBSERVED | zed `remote/src/protocol.rs:37-51` |
| Z2 | Sender buffers envelopes, piggybacks `ack_id = max_received` | OBSERVED | zed `remote/src/remote_client.rs:2031-2038` |
| Z3 | Ack trims buffer; `FlushBufferedMessages` resends unacked | OBSERVED | zed `remote_client.rs:1716-1744` |
| Z4 | Resync queues flush before handshake, timeout 15 s | OBSERVED | zed `remote_client.rs:169, 1905-1923` |
| Z5 | Heartbeat 5 s / 5 s timeout / 5 missed; 3 reconnect attempts | OBSERVED | zed `remote_client.rs:162-171` |
| Z6 | Project ignores `Reconnected`; read-only on `Disconnected` | OBSERVED | zed `project/src/project.rs:3975-3996`, `buffer_store.rs:1142-1160` |
| Z7 | Server daemon on Unix sockets, 10 min idle exit | OBSERVED | zed `remote_server/src/server.rs:532-583` |
| Z8 | One `UpdateBuffer` per local op over SSH | OBSERVED | zed `project.rs:4137-4153` |
| Z9 | Buffer open: state then 100-op chunks | OBSERVED | zed `buffer_store.rs:1645-1672`, `language/src/proto.rs:143-166` |
| Z10 | Worktree updates ≤256 entries per message | OBSERVED | zed `proto/src/proto.rs:967-1040` |
| Z11 | Scan progress/FS watch 100 ms | OBSERVED | zed `worktree/src/worktree.rs:84, 6499-6510` |
| Z12 | Ignored / deep dirs unscanned until expanded | OBSERVED | zed `worktree.rs:6516-6533` |
| Z13 | LSP throttles 100 ms / 1 s / 2 s | OBSERVED | zed `project/src/lsp_store.rs:176-181, 11907` |
| Z14 | Terminal = local PTY running `ssh -t` | OBSERVED | zed `project/src/terminals.rs:640-674`, `remote/src/transport/ssh.rs:2200-2238` |
| Z15 | Terminals multiplexed on ControlMaster | SOURCE | zed.dev/docs/remote-development "multiplex SSH connections for the Zed protocol itself, any terminals you open and tasks you run" |
| Z16 | No terminal reconnect code | OBSERVED (absence) | grep `-i reconnect` in `crates/terminal`, `crates/terminal_view`: 0 hits |
| Z17 | Unsaved changes persisted locally | SOURCE | docs "unsaved changes are by default persisted locally" |
| Z18 | 120 fps UI | SOURCE (advertised) | zed.dev/blog/remote-development |
| Z19 | Collab path uses version-vector `SynchronizeBuffers` | OBSERVED | zed `project.rs:6534-6594` |
| V1 | PersistentProtocol constants 2 s / 20 s / 3 h / 5 min / 5 s | OBSERVED | vscode `base/parts/ipc/common/ipc.net.ts:289-313` |
| V2 | Replay of unacked on reconnect and on `ReplayRequest` | OBSERVED | vscode `ipc.net.ts:952-1052` |
| V3 | Client retry schedule 0,5,5,10…30 s | OBSERVED | vscode `platform/remote/common/remoteAgentConnection.ts:660` |
| V4 | Terminal output coalesced 5 ms | OBSERVED | vscode `platform/terminal/common/terminalDataBuffering.ts:28-38` |
| V5 | Terminal flow control 100k / 5k / 5k chars | OBSERVED | vscode `platform/terminal/common/terminal.ts:915-936` |
| V6 | Reattach replay = serialized headless xterm, 100 lines default | OBSERVED | vscode `ptyService.ts:1063-1112`, `terminalPlatformConfiguration.ts:403-405` |
| V7 | Full text sent on doc open, then change events | OBSERVED | vscode `mainThreadDocumentsAndEditors.ts:418`, `mainThreadDocuments.ts:115` |
| V8 | Terminal type-ahead with rollback, 30 ms threshold, default off | OBSERVED | vscode `terminalTypeAheadConfiguration.ts:27-46`, `terminalTypeAheadAddon.ts:1232-1236` |
| E1 | 64 MiB backup + 64 MiB disconnect buffer | OBSERVED | et `src/base/BackedWriter.hpp:32-34` |
| E2 | Recovery by packet count; fail if too far behind | OBSERVED | et `BackedWriter.cpp:92-120` |
| E3 | Sequence header + catchup buffer swap | SOURCE + OBSERVED | et `docs/protocol.md:131-133`, `Connection.cpp:119-209` |
| E4 | 16 KiB packets; disconnected backpressure | OBSERVED | et `TerminalServer.cpp:17, 100-120` |
| E5 | Keepalive 5 s client / 11 s server; 1 s retry | OBSERVED | et `Headers.hpp:225-228`, `ClientConnection.cpp:278-281` |
| E6 | Session never times out by default | SOURCE | et `docs/protocol.md:127` |

## Searches that found nothing useful
- Perplexity, domain zed.dev: "Zed blog remote development SSH headless server architecture" — found the launch blog and docs, no measurements.
- Perplexity, domain code.visualstudio.com: "VS Code Remote Development architecture remote extension host terminal runs on remote" — docs only, no latency numbers.
- Perplexity: "Eternal Terminal ET vs mosh latency reconnect scrollback comparison" — only third-party comparisons, no builder measurements.
- Code grep `-i reconnect` in Zed `crates/terminal`, `crates/terminal_view`: no hits.

## What I could not establish
- Whether a Zed remote terminal survives a short drop. Code shows it is a separate `ssh -t` process with no reconnect logic; I did not run it.
- Zed's local unsaved-change persistence format and write cadence (in workspace/editor crates I did not read).
- Any upper bound on Zed's unacked-message buffer while disconnected (none seen in `send_buffered`; the server's outgoing channel is also unbounded).
- VS Code: diagnostics batching from remote extension host, version-id conflict handling for extension edits, remote file read chunking, and what the closed-source Remote-SSH extension adds (port forwarding, server install).
- ET: whether `SessionScrollback` is used for normal reattach or only for control sessions.
- No builder-published latency or bandwidth measurements exist for any of the three that I could find.
