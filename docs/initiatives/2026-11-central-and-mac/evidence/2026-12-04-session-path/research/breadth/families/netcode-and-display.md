# Family: game networking and remote display (4 December 2026)

Helper: research helper for the Lead (claude-opus-5-5). Read BRIEF.md and FRAME.md first.
Labels: OBSERVED (I read the line or ran it), SOURCE (quoted, URL given), INFERRED (mine), UNRESOLVED.
Secondary summaries of talks are marked LEAD (a third party's account; check before leaning on it).

mosh's State Synchronization Protocol is already covered in depth in
`docs/initiatives/2026-11-central-and-mac/evidence/2026-12-04-session-path/research/mechanisms/REPORT.md` (section 1).
I do not repeat it; I use it below only as the bridge between the two fields.

---

## 1. Systems against the twelve questions

Columns: Q1 unit · Q2 position/completeness · Q3 opening · Q4 history · Q5 live under loss · Q6 drop/resume · Q7 priority/demand · Q8 own input · Q9 many clients/central · Q10 stored where · Q11 numbers · Q12 failures. "—" = not found or not applicable.

| System | Q1 Unit | Q2 Position | Q3 Opening | Q4 History | Q5 Live under loss | Q6 Drop/resume | Q7 Priority/demand | Q8 Own input | Q9 Many clients | Q10 Stored | Q11 Numbers | Q12 Failures |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| **Quake 3** [q3src][sang][jfedor] | Whole game-state snapshot, sent as field diff vs a baseline (1 bit per unchanged field) | Packet sequence; client acks newest snapshot; server keeps 32 per client (`PACKET_BACKUP 32`) (O) | Gamestate (configstrings + entity baselines), then first snapshot diffed from an all-zero "dummy" = full (S) | None; only current world | Never resend; next snapshot is diffed from last *acked*, so it carries old + new changes together (S) | Ack older than 29 packets → full snapshot (O `sv_snapshot.c:136-141`); `sv_timeout` 200 s (O) | Client sets `rate` (default 3000 B/s); server *skips* a snapshot that would exceed it (S, O) | usercmds; each packet repeats cmds of the last `cl_packetdup`+1 packets (default 1, max 5) (O) | Per-client baseline ring on server; no relay | Server RAM only | 20 snapshots/s; rate 3000 B/s default (O/S) | Reliable command channel overflow (65th unacked) drops the client (O `sv_main.c`) |
| **Tribes / Torque** [tribes] | Ghost (copy of object) + per-field state mask; events; moves | Packet-level delivery notification; no per-object seq | Ghost created when object enters scope (guaranteed) | — | "Most Recent State": lost bits re-marked dirty only if no later packet carried that bit (S) | — | Scope (potentially visible) + per-object priority (distance, projected size, velocity, interest); managers fill packet in fixed order (S) | Moves "soonest possible", client predicts control object (S) | Server-per-client ghost tables | Server RAM | — | — |
| **Halo: Reach** (Tribes descendant) [halo] | State data, events, control data | — | — | — | State: "eventually the most current state will arrive"; events: no guarantee; never apply older state than held (S) | — | Flow control decides when/size; replication fills in priority order; priority = relevance × game rules; priority ramps with time unsent (S) | Control data ~20 bits/player for prediction (LEAD) | Host + 15 clients | Host RAM | 250 kbit/s host upstream for 16 players; 45 kbit/s max to one client; 10 Hz min; state ≈80% of bandwidth (LEAD/SOURCE) | Pile of far crates ramp together and "panic on the same frame" (S); statistics capped at 10% of each packet (S); position and health can arrive in different packets → brief inconsistency (S) |
| **Fiedler (Gaffer on Games)** [gss][gsc][grom] | Snapshot or per-object state updates; reliable messages | Baseline = most recent acked snapshot; steady state ≈ RTT old (S) | Flag "encoded relative to initial state", or send initial state as one block, then deltas (S) | — | State sync: send n most important objects per packet; loss costs little because objects recur (S) | Base older than ~0.5 s → absolute encoding (S) | **Priority accumulator**: add priority each frame, send top by accumulator, reset only those that fit (S) | Redundant inputs in every packet (S) | — | — | 901 cubes in 256 kbit/s; idle ~15 kbit/s of headers (S) | "pops can and will occur" after ~¼ s burst (S); objects coming to rest need priority bump until acked (S) |
| **Source (Valve)** [src][lcm] | Delta snapshot vs last acked | Ack numbers on every packet (S) | Full snapshot at start (S) | — | Interpolate 100 ms behind; extrapolate ≤0.25 s (S) | Full snapshot after "heavy packet loss for a couple of seconds"; `cl_fullupdate` (S) | Client `rate`, `cl_updaterate` (default 20) (S) | Numbered user commands; predict from last acked; replay unacked; effects only on first run (S) | — | — | 20 snapshots/s; 30 cmd packets/s (S) | Visible snap on misprediction (S) |
| **Overwatch** [reed][ford-lead] | Per-command-frame deltas (Statescript); movement state | Per-client "ghost": last acked command frame (S slides) | Range starting at 0 = "just send the current values of all objects" (S) | — | Packet carries **union of deltas since last ack**, serialized as *current values* (S) | — | — | Client runs ahead RTT/2+1 frame; resends all unacked inputs; time dilation 16→15.2 ms (LEAD) | Deltas kept until all clients ack; packets cached and reused across clients (S) | Server RAM | 16 ms command frames (LEAD) | — |
| **Rocket League** [rl] | Physics state; inputs | Client frame # | — | — | Server input buffer; client predicts everything (S) | — | — | Input recorded with frame #, server echoes frame # with state; client replays (S) | — | — | 200 ms ping at 120 Hz = 24 correction frames (S) | Downstream throttle "effective but with minor desyncs" (S) |
| **Unreal (relevancy, priority, dormancy, Replication Graph)** [ue-rel][ue-pri][ue-dorm][ue-rg] | Actor properties diffed against a per-connection shadow state | — | Actor becomes relevant → replicated | — | — | — | Relevant set per connection; priority is a ratio, rises with time since last replicated; dormant actors skipped until flushed; graph nodes share lists across connections (S) | — | Many connections, per-connection relevancy | Server RAM | — | Not-relevant dynamic actors are destroyed on the client (S) |
| **GGPO (rollback)** [ggpo] | Inputs only (deterministic sim) | Frame numbers | — | — | Predict remote input, run ahead, roll back and re-simulate on mismatch (S) | — | — | Local input applied immediately (S) | Peer to peer | — | — | — |
| **GameNetworkingSockets (Valve)** *added* [gns] | Messages on lanes, reliable and unreliable in the same packets | Per-lane reliable stream positions | — | — | Unreliable not retried; reliable *segments* (not packets) retried on NACK (S via DeepWiki) | — | **Lanes: strict priority between levels, weighted fair within a level (virtual finish time)** (S) | — | — | — | — | — |
| **RDP (GFX pipeline, RDP-UDP, BCGR)** [rdp-ack][rdp-sup][rdp-udp][rdp-prog][rdp-cache][rdp-arc] | Surfaces/tiles, codecs; progressive tiles | Frame IDs; client acks each decoded frame with queue depth (S) | — | — | RDP-UDP reliable mode or lossy mode; optional FEC block ≤255 packets (S) | Auto-reconnect cookie (no re-login); client offers its persistent bitmap cache list (S) | Client can **suppress display updates** (minimised); server throttles on client queue depth (S) | — | Cookie regenerated when a client connects, so earlier clients lose auto-reconnect (S) | Client persistent bitmap cache on disk (S) | Cookie refreshed hourly (S) | — |
| **VNC / RFB** [rfc6143][rfbproto] | Framebuffer rectangles | None; server assumes client holds what it asked for (S) | Non-incremental request = full area (S) | — | Client-paced: "server must not send unsolicited updates" (S); later ContinuousUpdates + Fence | Client re-requests non-incremental | Client names the area it wants; slower client/network → fewer updates (S) | — | Multiple viewers possible (I) | — | — | — |
| **NX** [nx1][nx2] | X11 messages, split into identity + data, cached | Message store per opcode, checksum lookup (S) | — | — | TCP (over SSH) (S) | Persistent caches saved at shutdown; cache list exchanged at next session (S) | Switches eager → lazy encoding under congestion (S) | Removes X round trips locally (nxagent) (S) | — | Both proxies, on disk (S) | 1:10–1:1000 compression; start-up <20 s (advertised) | Round trips dominate on high latency (S) |
| **Xpra** [xpra-deep][xpra-enc][xpra-net] | Window damage regions, encoded | Per-draw damage sequence, acked by client (S via DeepWiki) | New client: create + full damage per window (DeepWiki) | — | Late acks → congestion → more batch delay; lossy first, **lossless auto-refresh after 0.15 s idle** (S) | Client suspend cancels pending damage; resume requests full-quality refresh (DeepWiki) | Per-window batch delay; unfocused window floor 40 ms, others 100 ms if another is fullscreen (DeepWiki) | — | Session sharing supported (I, not checked) | Server | auto-refresh 0.15 s default (S) | "sensitive to jitter and latency"; bufferbloat (S) |
| **Parsec** [parsec] (behaviour only, §7F) | H.264 frames | — | — | — | — | — | — | — | — | — | <10 ms encode+decode; near-native under 20 ms and above 10 Mb/s (advertised) | — |
| **Sunshine / Moonlight** [moon][sun] | Video frames in Reed-Solomon FEC blocks | Frame index; client reports last good frame (S via DeepWiki) | IDR key frame | — | FEC parity = ceil(data × pct/100); unrecoverable → invalidate reference frames, else request key frame (S via DeepWiki) | Key frame on request | — | — | — | — | fec_percentage default 20 (S via DeepWiki) | — |
| **Chrome Remote Desktop** [crd] | WebRTC video | — | Key frame | — | WebRTC; pacing bucket at estimated bitrate; "top-off" frames until quality target (O source) | Client requests key frame after 3 s without frames; keep-alive frame every 2 s (O) | Scheduler can pause (O) | — | Direct P2P with relay fallback (WebRTC) (I) | — | — | — |
| **PCoIP (Teradici/HP Anyware)** [pcoip] | Pixels, audio, USB | — | Initial quality ≤ max, then build to lossless (S) | — | Retransmit by data type: USB always, audio/pixels selective "to avoid out-of-date re-transmission" (S) | Session disconnects after 30 s with no traffic either way (S) | Bandwidth from loss statistics; frames dropped if bandwidth short (S) | — | — | — | Target loss <0.1% per session (S) | VPNs mask loss and impede bandwidth management (S) |
| **mosh SSP** (bridge; read in §7B) | Screen state diffs down, every keystroke up | State numbers; `ack_num` = newest state applied; `echo_ack` = input reflected in screen (O) | Diff from blank | None ("visible state" only) | Latest state, frame every SRTT/2 (20–250 ms), diffed from an assumed base (O) | Diff from last acked; sender keeps ≤32 states, receiver ≤1024 (O) | Frame pacing by RTT | Epoch prediction, underline above 80 ms (O) | One client | RAM | See REPORT.md; cotty measured 79.3% keys at once at 940 ms | Loses scrollback; a lost fragment loses the whole diff |
| **cotty RFC 0014** *added* (§7A) | Rows, each with a version; update = rows above the confirmed base | Per-view version; confirm = applied, not drawn (S) | Answer to subscribe from held version, else base 0 (S) | `fetch` older/newer than a held line; `rows` with floor and gaps (S) | Small update in one datagram; large on its own stream, one per view, next waits for confirmation (S) | 0-RTT with versions held and unconfirmed inputs; unknown version → base 0 (S) | Standing `request` with `every`/`hold` per view (S) | Numbered inputs, all unconfirmed in each datagram; prediction at command line (S) | Per-view confirmed versions; fuzzed with 3 clients (S) | Kernel keeps highest input applied across restarts (S) | Keys 1 RTT at 10% loss over QUIC+BBR; TCP 1.76/3.86 s (S, measured, 100-byte line) | quinn default 1 MB datagram queue sent old frames first (S) |

---

## 2. Deep section A: newest state as a difference from what the receiver confirmed (Quake 3, Fiedler, Overwatch)

**The mechanism, from source.**
- OBSERVED `code/server/sv_snapshot.c:132-153` (id-Software/Quake-III-Arena master): if the client asks for retransmit or `outgoingSequence - deltaMessage >= PACKET_BACKUP - 3`, the server prints "Delta request from out of date packet" and sends with `oldframe = NULL` (a full snapshot). Otherwise it diffs against `client->frames[deltaMessage & PACKET_MASK]`. `PACKET_BACKUP` is 32 (`qcommon.h:117`).
- SOURCE (Sanglard, https://fabiensanglard.net/quake3/network.php): "Compare with the last valid acknowledged snapshot (snapshot1). As a result the message sent it partial and contains a combination of old changes and new changes". The same algorithm "Resend OLD information that were not received and NEW information in a single message."
- SOURCE (jfedor, https://www.jfedor.org/quake3/): "the server will keep track of how much data it's sending to each client and will skip a snapshot if sending it would mean going over the limit."
- SOURCE (Fiedler, https://gafferongames.com/post/snapshot_compression/): "the steady state becomes the sender encoding snapshots relative to a baseline that is roughly RTT (round trip time) in the past." At start: "send down the initial state using a non-delta encoded path, eg. as one large data block, and once that data block has been received delta encoded snapshots are sent".
- SOURCE (Fiedler, https://gafferongames.com/post/state_synchronization/): with per-object updates you must track, per object, which packet holds its base, needs "a bidirectional ack system"; "you can only buffer up a couple of seconds"; "Any base older than this ... just drop back to absolute encoding".
- SOURCE (Reed slides, https://docslib.org/doc/474379/networking-scripted-weapons-and-abilities-in-overwatch): per-client ghost holds "Command Frame last acknowledged"; the packet is "a union of all StatescriptDeltas in the ... Command Frame range", serialized as "the current values of the objects referenced by this union"; "If the Command Frame range starts at 0, then just send the current values of all objects." Deltas are "stored until all clients have acknowledged".

**What a lost packet costs.** Nothing is resent; the next packet is a little larger because its baseline is older. The repetition is built in: every packet until the ack arrives carries the change again. This is the same property mosh has (REPORT.md §1). INFERRED: it acts as free forward error correction for the live edge, paid in bytes proportional to rate × round trip.

**When the baseline is too old.** Quake: after 29 unacked packets (about 1.5 s at 20 Hz) it sends everything. Fiedler: about 0.5 s at 60 Hz. Source: full snapshot after "heavy packet loss for a couple of seconds". None of these resume a world from minutes ago by diff; they send current state whole, because the world is small. INFERRED: our "world" (a session's whole record) is not small, so after a long absence the full-state fallback must be "current visible state + the record by position", not "everything".

**Translation (1), the live edge for text.** INFERRED, built on OBSERVED facts:
- OpenCode already separates the two: `session.text.delta` is `Event.ephemeral` with only a `delta` string and the comment "Stream fragments are live-only; Text.Ended is the replayable full-value boundary" (OBSERVED `vendors/opencode/packages/schema/src/session-event.ts:419-441`; `ephemeral` sets `durability: "ephemeral"` in `schema/src/event.ts:128-150`). That is Tribes' guaranteed vs most-recent-state split, already in the source.
- The fragment carries no offset (OBSERVED, same lines). A fragment-append stream cannot survive loss or reordering. To travel as state sync it must become "part P, characters N..M, total length L" where N is what the receiver confirmed: idempotent, repeatable, and safe to apply out of order (drop if N > held length; trim overlap if N < held length).
- The ack must be the application's, not QUIC's. SOURCE (RFC 9221 §5.2, https://www.rfc-editor.org/rfc/rfc9221.html): acknowledgement of a DATAGRAM "only indicates that the transport-layer handling on the receiver processed the frame ... this signal cannot replace application-layer signals". So the shim must send back "for part P I hold length N", piggybacked like Quake's message acknowledge.
- When the gap since the confirmed length exceeds one datagram's budget, stop diffing on datagrams and hand the part to the reliable record (the stream). Quake's "too old → full" becomes "too far behind → read the record from a position".

---

## 3. Deep section B: one budget shared by many things, one in focus, none starved (Tribes, Halo, Fiedler, Unreal, GameNetworkingSockets)

**From source.**
- Tribes (SOURCE https://www.gamedevs.org/uploads/tribes-networking-model.pdf): the ghost manager "builds an update list which includes every object with a status change or non-zero State Mask. This update list is ordered first by status change, then by object priority." Priority from "distance from the scoping object, projected radius ..., relative velocity, animation state and interest modifiers". Lost packet: "State bits are only considered lost if no subsequently-sent packet contained the same state bit for that object." Managers write into the packet "in a fixed order, this order forms a fixed priority among them."
- Fiedler priority accumulator (SOURCE https://gafferongames.com/post/state_synchronization/): "each frame we add the current priority for each object to its priority accumulator value then sort ... reset the priority accumulator to zero for objects that fit but leave the priority accumulator value alone for objects that didn't. This way objects that don't fit are first in line to be included in the next packet." "The desired bandwidth can even be adjusted on the fly".
- Halo: Reach (SOURCE transcript https://gameindustrylibrary.com/documents/i-shot-you-first-networking-the-gameplay-of-halo-reach): "unreliability enables aggressive prioritization"; flow control "decides when to send a packet ... how big it should be", then "replication fills up the packet ... we write high-priority data first". Priority = relevance (pure noticeability: on screen, distance, size) mixed with game rules. Starvation guard: "our priority system ramps up the priority of objects over time". Its failure: many far objects tied at lowest priority, disturbed together, ramped together, then "all panic on the same frame". Class cap: statistics may use "10% of each packet maximum".
- Unreal (SOURCE https://dev.epicgames.com/documentation/en-us/unreal-engine/actor-priority-in-unreal-engine): "The only thing that matters with priorities is their ratio"; priority from "base NetPriority, distance to viewer, and time since last replicated". Dormancy (SOURCE actor-network-dormancy page): dormant actors are not even gathered; waking "reinitializes the actor's shadow state".
- GameNetworkingSockets (SOURCE via DeepWiki on ValveSoftware/GameNetworkingSockets, `SNP_ConfigureLanes`, `SNP_SerializePacketInternal` in `steamnetworkingsockets_snp.cpp`): lanes with priority and weight; lower priority number served strictly first; within a priority, weighted fair queueing by virtual finish time. Not opened by me in the file itself (UNRESOLVED at line level).

**Translation (2).** INFERRED:
- The brief's measured scheduler ("viewed session first, hold back what is handed to QUIC") is Halo's shape: flow control owns when and how much, replication fills by priority. The family adds two things it lacks: an accumulator (or Unreal's time-since-last-sent factor) so background sessions are guaranteed a share, and a per-class cap (Halo's 10%) so catch-up cannot crowd out the live edge.
- GameNetworkingSockets' lanes give a ready model of the owner's "demand lanes": strict levels (live edge of the viewed session; then its visible history; then everything else) and weights within a level (the five other sessions catching up share by weight).
- Halo's crate panic warns against identical ramp rates for many background sessions reconnecting together: stagger or add jitter to the accumulators.
- Tribes' state mask fits the session list (title, busy/idle, unread count, cost): per-field dirty bits, most-recent value only, re-marked on loss only if no later packet carried the field. Cheap for 50 sessions; no ordered events needed.

---

## 4. Deep section C: what the receiver tells the sender (RDP, RFB, Xpra, CRD)

**From source.**
- RFB (SOURCE RFC 6143 §7.5.3, https://www.rfc-editor.org/rfc/rfc6143.html): "The update protocol is demand-driven by the client ... The slower the client and the network are, the lower the rate of updates." "The server must not send unsolicited updates." The request names an area and `incremental`; non-incremental means "I lost it, send all". Later extension (SOURCE https://github.com/rfbproto/rfbproto/blob/master/rfbproto.rst §7.4.7–7.4.8): EnableContinuousUpdates for an area plus Fence for synchronisation, because pull costs a round trip per update.
- RDP GFX (SOURCE https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpegfx/d64cfae6-f30a-47e7-9655-d019d3d8fb0f): client acks each frame with `queueDepth`, "the number of unprocessed bytes buffered at the client"; server "SHOULD use this value to determine how far the client is lagging ... and then attempt to throttle". `SUSPEND_FRAME_ACKNOWLEDGEMENT` turns acks off.
- RDP Suppress Output (SOURCE https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpbcgr/0be71491-0b01-402c-947d-080706ccf91b): `allowDisplayUpdates` 0 = "Turn off display updates from the server."
- RDP cache import (SOURCE https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpegfx/adf5cc51-d0b1-4533-987f-16296bbe6966): on connect the client "MUST populate the cacheEntries field by enumerating the bitmaps stored in the Persistent Bitmap Cache". NX does the same with saved caches (SOURCE NX build doc: "When a new session is negotiated, a list of available cache references is sent").
- Xpra (DeepWiki on Xpra-org/xpra; `WindowSource.suspend()`/`resume()`, `damage_packet_acked()`, `may_send_delayed()`): late damage acks are treated as congestion and slow sending; suspend cancels pending damage; resume asks for a full-quality refresh. Lossy first, then "Areas sent with a lossy encoding are refreshed losslessly once they stop changing" (SOURCE https://github.com/Xpra-org/xpra/blob/master/docs/Usage/Encodings.md, default 0.15 s).
- Progressive refinement: RDP progressive codec sends a first pass then "subsequent Upgrade Progressive Passes" (SOURCE ms-rdpegfx 3.2.8.1.5); PCoIP "Static content is initially presented at a value no higher than the Maximum Initial Quality value, then increased to ... lossless" (SOURCE HP Anyware session planning guide).

**Translation (3).** INFERRED. The receiver should send, piggybacked on its acks:
1. confirmed position per part or per session (Quake's acked baseline; RDP's frame ack);
2. its backlog (RDP's `queueDepth`): if the client's renderer or OpenCode's client is behind, slow down rather than queue;
3. what is visible: an area request (RFB) becomes "session S, messages from A to B, plus the live edge"; scrolling speed lets the sender choose cheap first passes;
4. suppress (RDP) for hidden or backgrounded sessions and for a phone that sleeps;
5. on reconnect, an offer of what it already holds (RDP cache import, NX cache list): for each session, the positions it holds, so the sender sends only the gap.
"Build to lossless" maps onto OpenCode's own split: while a part streams, the live edge can be approximate (skip intermediate states, send only the tail in view); `Text.Ended` carries the exact full value as the durable record.

---

## 5. Input shown before it is confirmed (Source, Overwatch, Rocket League, GGPO)

- SOURCE (Valve, https://developer.valvesoftware.com/wiki/Latency_Compensating_Methods_in_Client/Server_In-game_Protocol_Design_and_Optimization): commands are stored; prediction starts from "the last acknowledged movement from the server"; unacked commands are re-run; "only plays effects if the user command is being run for the first time".
- LEAD (Ford talk via Edgegap and a reimplementation project): client sends every input since the last acknowledged one in each packet; server processes each frame once.
- OBSERVED Quake 3 `cl_input.c:729-742`: each packet repeats the commands of the previous `cl_packetdup` packets (default 1, `cl_main.c:2305`).
- Translation (4), INFERRED: a prompt or permission answer gets a client-made id (device id + counter); the shim shows it at once as pending; it is resent until the Router's echo with that id arrives; the Router applies each id once. Reconciliation is replacing the pending item with the confirmed one. Rollback and re-simulation (GGPO, Overwatch) do not apply: the agent's reply cannot be predicted, only the person's own input can be shown early. Terminal keystrokes are the exception, where mosh's epoch prediction applies (REPORT.md).

---

## 6. When the link returns after seconds or minutes (5)

- Under ~1–2 s: games simply diff from the old acked baseline (bigger packet) (Quake, Fiedler, Overwatch union-since-ack). (SOURCE above)
- Past a couple of seconds: full current state (Quake after 29 packets, OBSERVED; Source "couple of seconds", SOURCE). Display: key frame (Moonlight IDR, CRD after 3 s, OBSERVED/SOURCE), full refresh (Xpra resume), non-incremental request (RFB).
- Session survives a longer gap: Quake `sv_timeout` 200 s (OBSERVED `sv_init.c:597`); PCoIP disconnects after 30 s (SOURCE); RDP auto-reconnect cookie, refreshed hourly, reconnects without credentials (SOURCE).
- Reconnect by offer of held content: RDP cache import, NX cache list (SOURCE).
- Translation, INFERRED: three regimes keyed on the gap between confirmed and current: small → diff on datagrams; medium → current visible state of the viewed session first (a "key frame"), then deltas; large → client offers positions per session, sender serves gaps from the record in priority order. No system in this family replays minutes of history; they all send current state. Our need for the complete record is what the family lacks (next section).

---

## 7. The limits, and how reliable data rides beside the unreliable stream (6)

- Halo: "replication is never fully reliable"; state guarantees only the latest value; events may be dropped (SOURCE transcript). A complete record is explicitly not provided.
- Quake 3 keeps a separate reliable channel inside the same packets: every unacked server command is written into every packet (OBSERVED `sv_snapshot.c:208-217`), up to 64; the 65th unacked command drops the client: `SV_DropClient( client, "Server command overflow" )` (OBSERVED `sv_main.c`, `SV_AddServerCommand`). The coalescing of repeated configstring commands exists but is commented out ("This is ugly").
- Tribes: guaranteed events, unguaranteed events, most-recent state, each a separate manager (SOURCE).
- Fiedler reliable messages: keep including each message in packets until a packet carrying it is acked; resend no more than every 0.1 s (SOURCE https://gafferongames.com/post/reliable_ordered_messages/).
- RDP-UDP has a reliable mode and a lossy mode, FEC in both (SOURCE MS-RDPEUDP 1.3). PCoIP retransmits by data type: USB always, pixels and audio selectively (SOURCE).
- GameNetworkingSockets mixes reliable and unreliable messages in one packet, retrying reliable segments (SOURCE via DeepWiki).
- INFERRED for us: QUIC already gives us this split (streams beside datagrams under one congestion controller, RFC 9221 §5.4). The lesson from Quake is the overflow: a reliable backlog with no bound kills the session. Our record should be read by position (bounded window, resumable), not pushed as "all unacked in every packet".

---

## 7A. cotty: RFC 0014 and its two poor-link experiments (deep, added on the challenger's review)

cotty is a public terminal project whose design documents are written in the same plain style as ours. I downloaded the RFC and both experiments as Markdown (`https://nowa.im/cotty/<path>/index.md`) and read them in full: RFC 0014 (75 KB), the carriers experiment (30 KB), the remote shell experiment (18 KB), and the architecture page on state sync (19 KB). RFC status: "Accepted", created 2026-11-25. Its Implementation section says "Nothing is built."

**What RFC 0014 specifies** (SOURCE https://nowa.im/cotty/rfcs/0014-state-sync-over-a-network/)
- The unit is a row with a version. "Every row carries the version of its last change." An update is "The rows of a view whose version is above a base, with the cursor, the size and the modes, up to a version." The base is "A version of the view that the client has confirmed ... 0 means none: the update holds every row."
- Why the sender keeps no old states: "A row the update leaves out has not changed since the base, so it is the same in whatever state the client holds. A client can therefore apply any update whose base it has confirmed, without keeping older states." The sender only needs each row's version stamp. Quake needs a ring of 32 whole snapshots per client; cotty does not.
- What a confirmation proves: "Confirmation | The client's word that it has applied an update, up to its version." The architecture page adds "Receiving state never waits for drawing, nor for prediction". A confirmation proves the update was applied to the client's model. It does not prove the update was drawn on screen.
- The apply rule, Updates rule 5: "A client applies an update whose base is at or below the version it holds, and whose version is above it. It ignores any other." Worked example 6: "A client holds version 413 and receives an update with base 412 and version 420. It applies it. It ignores an update with base 415, and one with version 413." This rule is what stops a late update from undoing a newer one.
- **The large-update rule, exactly.** Proposal: "A small update goes in one datagram. If it is lost, the next update covers it. A large update goes on a stream, which QUIC repairs packet by packet. While it is in flight, a newer change waits for its confirmation, or goes in a datagram if its difference from the confirmed base fits." Updates rule 3: "An update that fits in a datagram, by the size that QUIC allows on the path, goes as a datagram. Any other goes on a new unidirectional stream, but only while no other update of the view is on a stream unconfirmed. Otherwise the kernel waits." Invariant 3: "For each view, at most one update travels on a stream at a time." The cost, under Drawbacks: "A large update waits for the confirmation of the one in flight. On a link of 940 ms, a second large change follows a round trip later."
  - What "waits for the confirmation of the one in flight" means: at most one large update per view is on a stream. A newer change whose difference from the *confirmed* base still does not fit a datagram is not sent at all until the client confirms the stream's update. At that point the base moves up, the next difference is smaller, and it is made from the newest state. Nothing older is queued behind anything.
  - **When the difference does not fit one datagram:** it goes whole on its own QUIC stream, and QUIC repairs only the lost packets. cotty rejected cutting an update into datagram pieces, mosh's way: "One lost piece loses the whole update. At 10 percent loss, an update of 20 pieces arrives whole 12 percent of the time. A stream repairs only what was lost." (0.9^20 = 0.12, checked.)
  - How often it happens: replaying ten recordings over the kernel's socket, "11 of the 1,363 updates ... at 60 Hz were over 1,200 bytes". Open question 2: "99% of the updates fit a datagram of 1,200 bytes as they are", and with zstd "each of the eleven such updates fit a datagram once compressed".
- The sender's queue: "The queue of datagrams is set to about one datagram, so that congestion control holds back only the newest state." Updates rule 4: "A kernel keeps at most about one datagram unsent. When a newer update is made, the older unsent one is dropped."
- Demand: "The request stands." A view sends `request` with `every` (the shortest time between updates) and `hold` (the longest a change may be held). It is not re-sent for every frame, "which would cost a round trip each time." This is RFB's pull without RFB's round trip per update.
- Input: "Each input has a number, counted for each device and session, and the kernel applies each number once." "Every input not yet confirmed travels in each datagram of input." Resent "after the larger of 1.25 times the smoothed round trip and 100 ms". "A paste larger than a datagram goes on a stream of its own. Input after it waits for it, by number."
- Return: in 0-RTT data the client sends "its hello; the versions it holds for each view; every input not yet confirmed." "The kernel keeps the highest number applied for each device and session in its checkpoints, so this holds across a restart of the kernel." Rule 7: for "a version the kernel no longer knows, for example after a restart that lost it, the kernel answers with base 0."
- History is outside state sync. Lines of history are fetched with `fetch` (older or newer than a line the client holds); `rows` marks a `floor` and a gap of `count` lines. When history lines are pulled back onto the screen, the update lists them in "lines out". If the kernel cannot list them all, "it lists the identity 0 alone, which stands for every line, and the client drops all the history it holds of the session."
- Things that must not be lost travel on the control stream: calls with exactly "one result", the clipboard messages (added 2026-11-27), and the answer to an agent's request ("A request is answered once. The first answer ends it, from whichever client it came"). The RFC also says: "No order holds between an event and an update of a view, or between the result of a call and the event of what it did."
- Many clients: the architecture page's property test is "an update made from any confirmed base, applied to any later state of the client, gives the kernel's screen", run by a fuzzer "with three clients that are sent updates at different times".

**Experiment 1: a remote shell on a poor link** (SOURCE https://nowa.im/cotty/research/experiments/2026-11-a-poor-link/). The link was emulated with netem: 940 ms round trip, 2 Mbit/s, 0/2/10% independent loss. A pty of 100 by 30. The typing step was `echo ` plus 25 letters, one key every 180 ms. The flood was `seq 1 999999999`, then Ctrl+C after 5 s. 27 runs.
- mosh showed 79.3% of keys within 0.1 s at every loss, and confirmed them in 1.07 to 1.12 s at the median ("without the underline").
- Ctrl+C in a flood took 1.10 s with mosh, against 6 to 11 s for ssh and 6.6 to 18.5 s for ssh with tmux. ssh first delivered "the 1.0 to 1.7 MB of output already on its way". mosh sent 4 kB in the 5 s of flood.
- Conclusion: "Sending only the newest state matters more than the transport. The gain for Ctrl+C comes from having nothing queued, and the gain for typing from showing a guess."

**Experiment 2: carriers on a poor link** (SOURCE https://nowa.im/cotty/research/experiments/2026-11-carriers-on-a-poor-link/). Same link. Four carriers: QUIC with Cubic, QUIC with BBR, an own protocol over UDP with a Noise handshake, and TLS over TCP.
- **Size of what was tested:** "It applies keys in order and keeps a line of up to 100 bytes." While flooding, "its state changes every 50 ms, and each frame carries 900 bytes that change." A frame carries "the session's id and version, the number of the last input applied, the mode, and the line".
- These were whole-state frames, not differences. The server "sends a frame of the newest state when the state has changed, at most every 50 ms. It sends the frame again when no acknowledgment has come within the larger of 1.25 round trips and 100 ms." So **the experiment never tested the RFC's large-update path** (a stream, waiting for confirmation) nor difference encoding. Every frame fit one datagram. INFERRED from the method; the RFC's Verification section lists "The carriers experiment, again, with the real codec" as still to do.
- Results: keys took one round trip over UDP at every loss (0.94/1.12 s median/p90 at 10% with BBR). TLS over TCP at 10% took 1.76/3.86 s. The flood delivered 71 frames in 5 s with BBR and 25 with Cubic at 10% loss. Ctrl+C took 0.97 s with BBR and 1.65 s with Cubic. Returning to a session took one round trip over UDP.
- Failure worth copying, What went wrong #3: "By default quinn keeps up to 1 MB of datagrams that congestion control holds back, and sends them in order. So old frames went out before the newest state". Fixed by giving quinn "room for about one datagram, 1,500 bytes, so that quinn drops the oldest".
- Failure #1: inputs on one ordered QUIC stream at 10% loss arrived "10.2 to 14.6 s after each was typed".
- Limits they state: independent (not bursty) loss; one machine; five runs per cell; the address changed while the link stayed up.

**What cotty gives us, and where it stops.** INFERRED:
- Its row versions are the cleanest answer to "difference from what the receiver confirmed" for several receivers: no window of old states, any confirmed base works. For our text, a part that only grows can use its length as the version. Edits, compaction and removal need cotty's "lines out" escape: "base 0 for this part".
- Its large-update rule bounds what is in flight on the stream path, at the cost of one round trip per large change: about 300 ms on our phone-grade link, 940 ms on theirs. A message part that streams thousands of characters a second can outgrow a datagram's difference within one round trip. If it does, the live edge falls back to one stream update per round trip. That is still newest-state, but in steps of one round trip.
- Its evidence for terminals is a 100-byte line and a 900-byte frame. It says nothing measured about updates of 20 to 100 KB, which is our page size.

## 7B. mosh, one substantive reading (reused across this ledger)

I read mosh's transport source myself (mobile-shell/mosh master, downloaded to scratch), not only REPORT.md.
- **What the sender diffs from is not always the confirmed state.** OBSERVED `src/network/transportsender-impl.h:256-275`, `update_assumed_receiver_state`: "start from what is known and give benefit of the doubt to unacknowledged states transmitted recently enough ago". The sender diffs from the newest sent state still within `timeout() + ACK_DELAY`. That pipelines several diffs per round trip, each small.
- **Fallback to the confirmed state.** OBSERVED `transportsender-impl.h:398-418`, `attempt_prospective_resend_optimization`: the sender diffs from the acked state instead if that diff is no longer, or "would lengthen it by no more than 100 bytes and still be less than 1000 bytes".
- **What happens if the assumed base was lost.** OBSERVED `src/network/networktransport-impl.h:94-108`: the receiver looks for `old_num` among its states. If it is not there, it ignores the packet: "this is security-sensitive and part of how we enforce idempotency". Later packets diffed from the same lost base are dropped too, until the sender's timeout returns it to the acked base.
- **Retained windows.** The sender keeps at most 32 sent states and erases from the middle (OBSERVED `transportsender-impl.h:215-220`). The receiver keeps at most 1024 and refuses new ones rather than "ACK a state and then discard it later" (OBSERVED `networktransport-impl.h:110-131`). The sender's `throwaway_num` tells the receiver which old states it may drop (`:177-191`).
- **What mosh's ack proves.** `ack_num` is the newest state number in the receiver's list (OBSERVED `networktransport-impl.h:168`): applied to its copy, not drawn. Separately, the server's screen state carries `echo_ack`, the newest client input number whose echo the screen reflects, set after `ECHO_TIMEOUT = 50` ms (OBSERVED `src/statesync/completeterminal.h:59-74`). So mosh has three levels: packet received, state applied, input reflected in the far side's screen.
- **Large changes.** A diff larger than one datagram is cut into fragments (`transportfragment.cc`). Losing one fragment loses the whole instruction, which is the cost cotty cites.
- **Prediction.** OBSERVED `src/frontend/terminaloverlay.h:215-225`: predictions are shown when SRTT > 30 ms and underlined when SRTT > 80 ms. A prediction outstanding 250 ms is a "glitch", and one outstanding 5000 ms is underlined. Predictions belong to epochs and stay tentative until an epoch is confirmed (`tentative_until_epoch > confirmed_epoch`, `:73`). A wrong prediction kills its epoch (`kill_epoch`, `terminaloverlay.cc:367`).

## 7C. The limits of sending a difference from a confirmed baseline, exactly

| Limit | Quake 3 | Fiedler | mosh | Overwatch (Reed) | cotty RFC 0014 | Translation for us (INFERRED) |
|---|---|---|---|---|---|---|
| **Sends that overlap one confirmation round trip** | Every snapshot (20/s) until an ack returns, each diffed from the same last-acked one, so each repeats all changes since it. At 300 ms that is about 6. (O `sv_snapshot.c`; S jfedor) | One per tick at 60 Hz, baseline about RTT old (S) | About RTT/(SRTT/2), so about 2 frames per RTT (frame interval SRTT/2, clamped 20–250 ms), diffed from an *assumed* base, not the acked one (O) | Every packet carries the union since the last acked command frame (S) | Datagrams: as often as `every` and congestion allow, each from the confirmed base. Stream: one per view, the next waits for confirmation (S) | Live text every 20 ms over a 300 ms link is about 15 datagrams per round trip. Each repeats everything since the confirmed length: about 15× redundancy, bytes ≈ rate × RTT per datagram. Fits 1,200 bytes while the part grows by less than about 1.2 KB per round trip |
| **Baseline older than the sender's retained window** | Ack older than 29 packets → full snapshot from the all-zero state (O `:136-141`) | Base > ~0.5 s old → absolute encoding (S) | Assumed base outside the 32 kept → can't diff; acked base always kept (front of list) (O) | Range starting at 0 → current values of all objects (S) | No window needed: row versions. Unknown version (kernel lost it) → base 0 (S rule 7) | Append-only parts need no window: the length is the version. A part rewritten, compacted or removed since the confirmed version → send it whole, or "base 0" for that part. A session whose confirmed position predates what the Router holds in memory → read the record from the position |
| **Two receivers confirmed different versions** | Each client has its own ring of 32 and its own baseline (O `server.h:155`) | — | One client per server (I) | Per-client ghost. Deltas kept "until all clients have acknowledged". Packets for the same range reused across clients (S) | Per-view confirmed version. Updates differ per view. Fuzzed with three clients at different times (S) | The diff maker keeps a confirmed position per device per session, and produces per-device updates. With Overwatch-style retention, the slowest device pins memory; length-as-version (cotty) avoids that |
| **What an acknowledgement proves** | Client netchan received and parsed packet N (`messageAcknowledge`) (I from source names) | "most recent snapshot I have received" (S) | `ack_num`: state applied to the receiver's copy. `echo_ack`: input reflected in the far screen (O) | Client "Send acknowledgement" on receipt; "Ignore packet if redundant" (S) | "applied an update", not drawn (S) | Three levels, kept apart: QUIC acked (transport only, RFC 9221 §5.2); shim applied to its model (the position to confirm); OpenCode's client drew it (only an OpenCode plugin could report it). Do not use the third as the baseline |
| **What it never proves** | That the player saw it | — | That the person saw it | — | That it was drawn | That the person read it, or that the agent received a prompt |

Display protocols for comparison:
- RDP's frame ack means "successfully decoded" and carries the client's backlog (`queueDepth`) (S).
- RFB has no ack. "The server assumes that the client keeps a copy of all parts of the framebuffer in which it is interested" (S RFC 6143), and the client recovers with a non-incremental request.

## 7D. Things that must not be lost or reordered, beside unreliable state; and how late state is kept from undoing a newer fact

| System | What must not be lost | How it travels beside the unreliable state | How stale state is kept from overriding a newer fact |
|---|---|---|---|
| Quake 3 | Server commands: configstrings, chat, prints (a kill is announced this way: INFERRED, not checked in game code) | Every unacked command in every packet, sequenced, up to 64; overflow drops the client (O). `SV_AddServerCommand`'s comment: "guaranteed to not have future snapshot_t executed before it is executed" (O `sv_main.c`) | Snapshots are numbered. A reliable command is ordered before every later snapshot, so state can never precede the fact it depends on (O comment) |
| Tribes | Ghost creation/deletion; guaranteed events | Separate managers in the same packet. Guaranteed events "delivered to the client in the order it was sent" (S) | State is per-field, most-recent only. A lost bit is re-marked only "if no subsequently-sent packet contained the same state bit" (S) |
| Halo: Reach | The truth is state data (a death is state, a dead flag). Events carry only "why" and may be dropped (S) | — (events unreliable by design) | "we will never apply old state data updates about an object ... we will notice that the other one is older for that entity and we will discard it" (S transcript) |
| Overwatch | Ability state transitions (Statescript deltas) | Union since the last ack, applied in command-frame order. "Ignore packet if redundant" (S); the client drops a packet that would skip an unapplied frame (LEAD) | Command-frame numbers |
| GameNetworkingSockets | Reliable messages on a lane | Reliable and unreliable segments share packets; reliable segments retried (S via DeepWiki) | Ordering only within a lane's reliable stream (S via DeepWiki) |
| RDP | Clipboard and file copy: "CLIPRDR", a static virtual channel on the main connection; `CLIPRDR_FILECONTENTS_REQUEST/RESPONSE` for files (S MS-RDPECLIP 2.1) | Main connection (reliable). Selected dynamic channels move to reliable or lossy UDP (S MS-RDPEMT 1.3.2) | Soft-Sync: no dynamic-channel data on the UDP tunnels until a request/response handshake completes, so a channel is never split across two transports (S MS-RDPEDYC 3.1.5.3) |
| PCoIP | "guarantees the delivery of all USB information"; pixels and audio retransmitted selectively "to avoid out-of-date re-transmission" (S) | Same UDP session, by data type (S) | — |
| Moonlight | Key-frame requests and reference invalidation: reliable, urgent control messages. FEC status: unsequenced (S via DeepWiki) | Control channel beside the video | A key frame resets the decoder's references |
| RFB | Everything (TCP). Fence orders stream-changing messages: "anything preceding the fence response must not be affected by the message" (S rfbproto) | — | Fence |
| mosh | Every keystroke (client to server: "the diff contains every intervening keystroke", S paper) | Same datagrams, cumulative until acked | State numbers. A receiver ignores a diff whose base it lacks, or whose new number it already has (O) |
| cotty | Calls ("one result"), clipboard, request answers ("answered once"), pastes (own stream; later input waits by number) | Control stream and per-message streams beside datagrams (S) | Apply rule: base ≤ held < version. But no order between an event and an update of a view (S) |

Purchases: not found in any source read here (query: none specific). UNRESOLVED. INFERRED: games keep them off the game's netcode, on a separate service.

**Translation (INFERRED).** For a session, the things that must not be lost are: the person's prompt; a permission answer; a cancel; a tool call starting or finishing (it may have changed files); a message ending; compaction; and a file or clipboard transfer. They travel on QUIC streams in the session's record order. The live edge (text still streaming, tokens, busy indicator) travels as state. To stop a late live datagram from undoing a newer durable fact:
1. Give both one per-session counter. A durable event carries its record position. A live datagram names the position it extends, Quake-style "after command N".
2. The shim drops any live datagram whose position is at or below a durable fact it already holds for that part. Example: after `Text.Ended` for part P at position 812, a late live tail for P is ignored (Halo's rule).
3. A live datagram that names a durable position the shim does not yet hold is held or dropped. It must not be shown ahead of the fact (Quake's "not executed before").

## 7E. Input shown before it is confirmed: what the person sees, and what it does not prove

| System | What the prediction shows | What it does not prove about the far side |
|---|---|---|
| mosh | The echo of typed characters and cursor moves, underlined while unconfirmed on a slow link. Shown only after an epoch is confirmed (O `terminaloverlay.h`). In cotty's experiment, 79.3% of keys appeared within 0.1 s (S) | That the far program echoes at all (a password, an editor). That it accepted the key. A wrong guess is erased when the echo-acked screen differs (O `kill_epoch`). In the paper's traces 0.9% of keystrokes showed a wrong prediction (REPORT.md) |
| cotty (RFC 0014) | Echo at a command line from the first key, using the shell's marks rather than mosh's wait for one confirmed echo per line. Underlined until `applied` ≥ the input number (S architecture page) | Same as mosh. And it predicts nothing with echo off or on the alternate screen (S) |
| Source | The local player's own movement and weapon effects, run on the same code as the server, from the last acknowledged state plus unacked commands (S) | That the server accepted the commands. "the server has final authority" and corrections "can cause a very perceptible shift" (S). It does not predict other players |
| Overwatch / Rocket League | The local hero's movement and abilities (Overwatch). Every vehicle and the ball (Rocket League) (S/LEAD) | Server authority. Mispredictions roll back and replay (LEAD); Rocket League at 200 ms ping replays 24 frames (S) |
| GGPO | The whole game, using a *predicted remote input* (usually the last one seen) (S) | Anything about the other player. The shown frames are speculative and are "rolled back" when real input differs (S). Only the local input is certain |

**Translation (4) (INFERRED).** Our person's own input (a prompt, a permission answer, a cancel) can be shown at once with certainty about what the person did. That is the GGPO split: local input is certain. It cannot show what follows; an agent's reply cannot be predicted. The shim should show the input as three distinct facts, each from its own acknowledgement:
1. sent;
2. saved at the Router, under a number the Router applies once (cotty's `applied`, Source's acknowledged command);
3. received by the agent.

A cancel must be applied by number like any input, but marked so that it is never held behind a large paste on a stream. cotty's rule that "Input after it waits for it, by number" would otherwise delay a cancel behind a paste. This is a conflict to design for, INFERRED.

## 7F. Parsec, as a behaviour comparison only

No primary source on Parsec's loss handling or pacing was found. The blog read (https://parsec.app/blog/description-of-parsec-technology-b2738dcc3842) covers hardware H.264 and frame timing only. Query run: "Description of Parsec technology" (read). No further mechanism search beyond that page; UNRESOLVED. Treat Parsec's "near-native under 20 ms and above 10 Mb/s" as an advertised behaviour, not a mechanism to copy.


---

## 8. Family-level answers

**The ideas that most apply.**
1. *Diff against what the receiver confirmed; never resend; fall back to whole state when the baseline is too old* (Quake 3 `sv_snapshot.c:132-153`; Fiedler snapshot compression; Overwatch union-since-ack). For text: offset-addressed tails acked by the application.
2. *One packet filler that owns the budget and fills it by an accumulated priority, with per-class caps and strict levels above weighted sharing* (Fiedler accumulator; Halo flow control + 10% cap + time ramp; GameNetworkingSockets lanes; Unreal time-since-last-sent).
3. *The receiver drives: names what it wants (area), reports what it holds (ack, cache offer), reports its backlog (queue depth), and can switch updates off (suppress)* (RFB, RDP GFX/BCGR, Xpra).

**Strongest design in the family for a terrible link.** Halo/Tribes-style semi-reliable replication with its own flow control: datagrams sized by its own congestion estimate, filled by priority, state as most-recent-value with dirty bits, input repeated until acked, guaranteed data in a bounded side channel. Cost: per-client shadow state on the sender (Quake keeps 32 snapshots per client; Overwatch keeps deltas until all clients ack), more complexity ("we've sold our souls in terms of complexity", Halo transcript), intermediate states are lost by design, and brief inconsistency across fields sent in different packets.

**Dead ends for us.**
- Rollback, lag compensation, time dilation, input buffers, interpolation delay (GGPO, Overwatch, Rocket League, Source): they assume a deterministic fixed-tick simulation both sides can run; an agent's output cannot be simulated on the client. Interpolation adds 100 ms on purpose (Source `cl_interp 0.1`, SOURCE).
- Video codecs and pixel FEC (Parsec, Sunshine, CRD): wrong unit. FEC itself is not offered by QUIC; state sync's repetition is our substitute (INFERRED).
- Pure client pull per update (classic RFB): one round trip per update on a 300 ms link; RFB itself added continuous updates.
- Pushing all unacked reliable data in every packet (Quake reliable commands): bounded at 64 and fatal on overflow.

**What the brief or the Lead's proposal has wrong or missing.**
1. "Live text as a difference from the confirmed position" needs an offset the source does not have: OpenCode's `session.text.delta` carries only `delta` (OBSERVED). The shim or Router must add part id + start offset + total length; otherwise one lost datagram corrupts text silently.
2. The confirmed position must be an application ack (RFC 9221 §5.2). QUIC's datagram ack is not enough. Not stated in the proposal.
3. No bound on baseline age is named. Every system here has one (29 packets, ~0.5 s, "a couple of seconds"); past it they switch representation. The proposal should name the switch point from datagram diff to reading the record.
4. Starvation is not addressed: "viewed first" without an accumulator or time-since-sent factor starves the rest under sustained load; and simultaneous reconnect of many sessions risks Halo's synchronized panic.
5. Missing receiver signals: backlog (RDP `queueDepth`) and suppress (RDP Suppress Output, Xpra suspend). A phone backgrounding the app should stop the live edge, not let it queue.
6. Many clients: games keep per-client baselines on the sender and share encoded packets across clients covering the same range (Overwatch). The proposal has not placed per-client confirmed positions (Router? Central?). INFERRED: they belong where the diff is made.
7. OpenCode already embodies the split the proposal wants (ephemeral fragments vs durable `Text.Ended` full value). The proposal can lean on it rather than invent it.
8. (Added) The proposal treats "live text as a difference" as if every update fits a datagram. cotty, the closest design to ours, names the case where it does not: a large update goes whole on its own stream, at most one per view, and the next large change waits a round trip for confirmation (§7A). Our parts are far larger than cotty's tested 100-byte line, so this case is the common one during fast streaming. Its cost (one step per round trip) is unmeasured for text.
9. (Added) cotty's experiment and ours share a trap: quinn's default datagram send buffer (about 1 MB, per cotty's What went wrong #3) sends held-back old frames before the newest. OBSERVED: the 4 December experiments never set it. `grep datagram_send_buffer` finds nothing in `evidence/2026-12-04-session-path/experiments/{carriage,priority}/code/src`; they set only the congestion controller (`common.rs:139`). Our own QUIC report already records the default: "datagram_send_buffer_size default 1,048,576" and "drops the oldest queued datagrams only when that byte budget is exceeded; there is no age limit" (`research/quic/REPORT.md:21,37`). So the brief's live-text numbers (176/208 ms) were measured with a 1 MiB queue of old datagrams allowed. Whether the queue filled in those runs is UNRESOLVED. cotty's fix is about one datagram.
10. (Added) The proposal has no rule stopping a late live datagram from undoing a durable fact (a part ended, a message compacted). Every game here has one: Halo discards older state per object; Quake orders a reliable command before every later snapshot; cotty applies only "base ≤ held < version" (§7D).
11. (Added) "Confirmed" needs a definition. cotty and mosh both mean "applied to the receiver's model", never "drawn". The prompt path needs three separate acknowledgements: sent, saved and numbered at the Router, received by the agent (§7E).

---

## 9. Queries (verbatim) and null results

- perplexity_context highlights on fabiensanglard.net/quake3/network.php, jfedor.org/quake3, gafferongames state_synchronization, snapshot_compression: "delta compression against last acknowledged snapshot; what happens when baseline too old or lost; priority accumulator; bandwidth budget per packet; full snapshot".
- perplexity_context on tribes-networking-model.pdf, Valve Source_Multiplayer_Networking, Latency_Compensating_Methods: "ghost scope priority guaranteed unguaranteed most recent state data; ...".
- perplexity_context on gafferongames reliable_ordered_messages, Unreal replication-graph, actor-relevancy, GGPO doc README.
- perplexity_search: "Overwatch Gameplay Architecture and Netcode GDC 2017 Tim Ford command frame input redundancy packet loss" → only secondary summaries (LEAD); no transcript of Ford's talk found.
- perplexity_search: "Rocket League \"It IS Rocket Science\" GDC Jared Cone networking physics input buffer" → slides PDF and transcript.
- perplexity_context on RFC 6143, MS-RDPBCGR suppress output, MS-RDPEUDP (one URL 404, null), MS-RDPEGFX landing page.
- perplexity_search (learn.microsoft.com): "MS-RDPEGFX RDPGFX_FRAME_ACKNOWLEDGE_PDU queueDepth SUSPEND_FRAME_ACKNOWLEDGEMENT"; "MS-RDPEUDP forward error correction FEC lossy reliable mode RDP UDP transport"; "RemoteFX progressive codec RFX_PROGRESSIVE tile quality refinement upgrade passes"; "MS-RDPEGFX RDPGFX_CACHE_IMPORT_OFFER_PDU persistent bitmap cache entries reconnect"; "MS-RDPBCGR automatic reconnection auto-reconnect cookie ARC_SC_PRIVATE_PACKET".
- perplexity_context on Xpra docs Network/README.md, Usage/Encodings.md, Parsec blog; Xpra docs/Features/Window-Refresh.md → 404 (null).
- DeepWiki Xpra-org/xpra: batch delay, damage-sequence acks, minimized windows, reconnect (reconnect handler not shown: UNRESOLVED); second question on suspend/resume/iconify.
- DeepWiki moonlight-stream/moonlight-common-c: FEC, IDR vs reference invalidation.
- DeepWiki LizardByte/Sunshine: fec_percentage default.
- DeepWiki ValveSoftware/GameNetworkingSockets: SNP lanes.
- DeepWiki id-Software/Quake-III-Arena: null (context lacked server files) → downloaded raw sources from raw.githubusercontent.com (sv_snapshot.c, sv_main.c, sv_client.c, sv_init.c, qcommon.h, cl_input.c, cl_main.c, server.h) into scratch and grepped.
- perplexity_search: "PCoIP build to lossless protocol adapts packet loss UDP Teradici how it works"; "NoMachine NX protocol how it works X11 compression caching round trips differential"; "Halo Reach networking GDC 2011 \"I Shot You First\" Aldridge priority ..."; "Chrome Remote Desktop WebRTC protocol frame scheduler acknowledgement adaptive bitrate chromium remoting"; "\"Networking Scripted Weapons and Abilities in Overwatch\" Dan Reed transcript deltas ghost acknowledged frame union" → Reed slide text on docslib.
- perplexity_context on Unreal actor-priority and actor-network-dormancy pages; rfbproto.rst; RFC 9221.
- Local: grep of `vendors/opencode/packages/schema/src/session-event.ts` and `schema/src/event.ts`.
- (Round 2) Tavily extract https://nowa.im/cotty/rfcs/0014-state-sync-over-a-network/ (lists lost in extraction) → curl of `https://nowa.im/cotty/{rfcs/0014-state-sync-over-a-network,research/experiments/2026-11-carriers-on-a-poor-link,research/experiments/2026-11-a-poor-link,architecture/state-sync}/index.md` (all 200), read in full.
- (Round 2) perplexity_search (nowa.im): "cotty experiments poor link state sync QUIC datagram".
- (Round 2) curl raw mosh sources (mobile-shell/mosh master): src/network/transportsender-impl.h, transportsender.h, networktransport-impl.h, transportstate.h, transportfragment.cc, src/frontend/terminaloverlay.{h,cc}, src/statesync/completeterminal.{h,cc}; grep for assumed_receiver_state, old_num, throwaway, echo_ack, SRTT_TRIGGER.
- (Round 2) perplexity_search (learn.microsoft.com): "MS-RDPECLIP clipboard virtual channel extension overview static virtual channel CLIPRDR file contents"; "MS-RDPEMT multitransport UDP reliable lossy which channels dynamic virtual channels graphics over UDP lossy"; "MS-RDPEDYC Soft-Sync dynamic virtual channel switch transport TCP to UDP data ordering".
- (Round 2) Null: no primary source on Parsec's loss handling; no source on how games carry purchases.

## 10. Not done

- cotty: RFC 0014 is accepted but "Nothing is built"; its large-update path and difference encoding are untested by its own experiments (whole-state frames, 100-byte line, 900-byte flood frame). Its "Updates over the kernel's socket" experiment (11 of 1,363 updates over 1,200 bytes) was cited from the RFC, not opened.
- Whether the datagram send queue actually filled in the 4 December runs (their logs not read).

- Torque Network Library source (ghost priority code) not opened; Tribes paper used instead.
- Ford's Overwatch talk: only secondary summaries (LEAD). Numbers 16 ms and 15.2 ms not verified against the video.
- Halo numbers (250 kbit/s etc.) come from networkedgraphics.org and Edgegap summaries; the transcript I read confirms the mechanisms and failures, not the numbers table.
- GameNetworkingSockets: DeepWiki answer only; I did not open `steamnetworkingsockets_snp.cpp` lines.
- Unreal Iris (newer replication system) prioritization not covered.
- Citrix HDX (EDT, adaptive transport) not covered.
- No experiment run. A useful one: offset-addressed text tails on datagrams with app-level acks vs the current per-fragment datagrams, on the brief's phone-grade relay, measuring corrupt/missing text and p99 latency.

## Sources

[q3src] https://github.com/id-Software/Quake-III-Arena (master): code/server/sv_snapshot.c, sv_main.c, sv_client.c, sv_init.c, code/qcommon/qcommon.h, code/client/cl_input.c, cl_main.c
[sang] https://fabiensanglard.net/quake3/network.php
[jfedor] https://www.jfedor.org/quake3/
[tribes] https://www.gamedevs.org/uploads/tribes-networking-model.pdf
[halo] https://gameindustrylibrary.com/documents/i-shot-you-first-networking-the-gameplay-of-halo-reach ; numbers LEAD: https://networkedgraphics.org/2011/05/13/halo-reach/index.html
[gss] https://gafferongames.com/post/state_synchronization/
[gsc] https://gafferongames.com/post/snapshot_compression/
[grom] https://gafferongames.com/post/reliable_ordered_messages/
[src] https://developer.valvesoftware.com/wiki/Source_Multiplayer_Networking
[lcm] https://developer.valvesoftware.com/wiki/Latency_Compensating_Methods_in_Client/Server_In-game_Protocol_Design_and_Optimization
[reed] https://docslib.org/doc/474379/networking-scripted-weapons-and-abilities-in-overwatch
[ford-lead] https://edgegap.com/blog/game-backend-deep-dive-overwatch-2016-netcode-architecture-rollback (secondary)
[rl] https://ubm-twvideo01.s3.amazonaws.com/o1/vault/gdc2018/presentations/Cone_Jared_It_Is_Rocket.pdf
[ue-rel] https://dev.epicgames.com/documentation/en-us/unreal-engine/actor-relevancy-in-unreal-engine
[ue-pri] https://dev.epicgames.com/documentation/en-us/unreal-engine/actor-priority-in-unreal-engine
[ue-dorm] https://dev.epicgames.com/documentation/en-us/unreal-engine/actor-network-dormancy-in-unreal-engine
[ue-rg] https://dev.epicgames.com/documentation/en-us/unreal-engine/replication-graph-in-unreal-engine
[ggpo] https://github.com/pond3r/ggpo/blob/master/doc/README.md
[gns] DeepWiki on ValveSoftware/GameNetworkingSockets: https://deepwiki.com/search/bd7ecf29-8e9a-483e-8947-aaef7b4a4e0f
[rdp-ack] https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpegfx/d64cfae6-f30a-47e7-9655-d019d3d8fb0f
[rdp-sup] https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpbcgr/0be71491-0b01-402c-947d-080706ccf91b
[rdp-udp] https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpeudp/fe211d97-92dd-47e6-8fa3-b23f2c1a5af9 and .../d6dc8925-ca52-4045-8451-95a0f58a870e
[rdp-prog] https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpegfx/31187128-2bdd-442b-9145-f44622e1198a
[rdp-cache] https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpegfx/adf5cc51-d0b1-4533-987f-16296bbe6966
[rdp-arc] https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpbcgr/e729948a-3f4e-4568-9aef-d355e30b5389
[rfc6143] https://www.rfc-editor.org/rfc/rfc6143.html
[rfbproto] https://github.com/rfbproto/rfbproto/blob/master/rfbproto.rst
[nx1] https://download.etersoft.ru/pub/Etersoft/OFFICE@Etersoft/9.06/Tools/NoMachine%20NX/doc/getting-started.pdf
[nx2] https://download.etersoft.ru/pub/Etersoft/OFFICE@Etersoft/9.07/Tools/NoMachine%20NX/doc/building-components-3.x.pdf
[xpra-deep] DeepWiki on Xpra-org/xpra: https://deepwiki.com/search/4f3af103-d978-4c93-bbd8-54023251294a and https://deepwiki.com/search/575eccc2-0a9c-4588-ad7a-0a669d502cfc
[xpra-enc] https://github.com/Xpra-org/xpra/blob/master/docs/Usage/Encodings.md
[xpra-net] https://github.com/Xpra-org/xpra/blob/master/docs/Network/README.md
[parsec] https://parsec.app/blog/description-of-parsec-technology-b2738dcc3842
[moon] DeepWiki on moonlight-stream/moonlight-common-c: https://deepwiki.com/search/ed063788-5ba3-49a1-8f97-00a40c845d3b
[sun] DeepWiki on LizardByte/Sunshine: https://deepwiki.com/search/eda9b2c3-4643-459e-b4b0-303d3c6fac3b
[crd] https://chromium.googlesource.com/chromium/src/+/3e64a8a06daa346ccdd75dac3befaa16cee24def/remoting/protocol/webrtc_frame_scheduler_simple.cc
[pcoip] https://anyware.hp.com/web-help/TER1105004/Sess-Plan_Admn-Gd.pdf ; https://anyware.hp.com/web-help/pcoip/session_planning_guide/2024.07/pdf/hp-anyware-session-planning-guide-24.07.pdf
[rfc9221] https://www.rfc-editor.org/rfc/rfc9221.html
