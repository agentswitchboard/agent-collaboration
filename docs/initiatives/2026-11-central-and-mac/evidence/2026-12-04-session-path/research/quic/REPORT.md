# QUIC lane: what in QUIC and quinn 0.11.12 decides how fast and how steadily small live updates arrive

Date: 2026-12-04. Read-only research; nothing was run against the network except fetching public standards documents. No experiment was run in this lane.

## How to read this

- `$REG` = `~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f`. quinn 0.11.12 depends on `quinn-proto >= 0.11.18` (`$REG/quinn-0.11.12/Cargo.toml`, `[dependencies.proto] version = "0.11.18"`); the earlier transport run resolved **quinn-proto 0.11.19**, which is what I read. `diff -rq` of 0.11.18 vs 0.11.19 shows changes only in `config/transport.rs` (doc text of `min_mtu`), `connection/mod.rs`, `packet_builder.rs`, `streams/state.rs`, `endpoint.rs` and tests; every default below is identical in both (OBSERVED, `diff` output).
- "Source" = I read the Rust source at that path and line. "Docs" = the doc comment in the same source, which is the text docs.rs renders (spot-checked: `https://docs.rs/quinn/0.11.12/quinn/struct.TransportConfig.html` returns 200 and contains "Defaults to 30 seconds"; the quinn-proto 0.11.19 `Bbr` page contains "Experimental! Use at your own risk").
- Standards texts were fetched to `/private/tmp/claude-501/research-2026-12-04/quic/rfc/` (RFC 9000, 9001, 9002, 9221, 9308; draft-ietf-quic-ack-frequency-11; draft-ietf-moq-transport-23; draft-ietf-webtrans-http3-17; W3C WebTransport CR 30 July 2026; draft-michel-ssh3-00; the Mosh paper). Latest revisions checked on the IETF datatracker API on 2026-12-04: ack-frequency is at **-14** (2026-08-09; I read -11, quinn implements **-04**), moq-transport **-23**, webtrans-http3 **-17**.
- Labels per COMMON.md: OBSERVED / SOURCE / INFERRED / UNRESOLVED.
- I do not repeat the measurements in `evidence/2026-12-03-stream-experiments/transport/NOTES.md`; where source explains a number measured there I say so.

---

## 1. Unreliable datagrams (RFC 9221) and quinn's datagram API

**Conclusions**

1. A QUIC datagram is congestion-controlled, ack-eliciting, never retransmitted, not flow-controlled, and limited to what fits in one packet. (SOURCE, RFC 9221 §5.2-5.4.)
2. In quinn, datagram frames are written into each packet **before** any stream frame. Within the congestion window, queued datagrams therefore always go ahead of stream data, including stream retransmissions. There is no API to change that order. (OBSERVED, `$REG/quinn-proto-0.11.19/src/connection/mod.rs:3350-3365` DATAGRAM block, then `:3406-3411` STREAM block, inside `populate_packet`.)
3. When the congestion window is full, datagrams wait in a FIFO send queue of **1 MiB** by default (`datagram_send_buffer_size`). `send_datagram` drops the **oldest** queued datagrams only when that byte budget is exceeded; there is no age limit. So under congestion a datagram can be as stale as 1 MiB of queued datagrams takes to drain. (OBSERVED, `transport.rs:396`, `datagrams.rs:28-56,154-161`; staleness bound is INFERRED.)
4. Maximum payload with quinn defaults (8-byte connection IDs): **path MTU − 38 bytes**, i.e. 1162 bytes at the starting MTU of 1200 and 1414 bytes once MTU discovery reaches its default ceiling of 1452. It shrinks if MTU drops (black-hole detection), and queued datagrams that no longer fit are discarded. (INFERRED arithmetic from source: `datagrams.rs:82-96`, `mod.rs:3763-3776` overhead = 1 flag + 8 CID + 4 packet-number upper bound + 16 tag, `frame.rs:902` `Datagram::SIZE_BOUND = 1 + 8`, `cid_generator.rs:167-168` 8-byte CID; `datagrams.rs:58-71,182-198` drop on shrink.) Live updates of 5 to 30 bytes are far below this.
5. quinn tells the application nothing about whether a datagram was acknowledged or lost. Events are only `DatagramReceived` and `DatagramsUnblocked` (OBSERVED, `mod.rs:4042-4045`). RFC 9221 says implementations MAY notify; quinn does not. The application learns loss only from its own sequence numbers.

**Evidence**

| claim | label | anchor |
|---|---|---|
| "DATAGRAM frames employ the QUIC connection's congestion controller ... The sender MUST either delay sending the frame until the controller allows it or drop the frame without sending it" | SOURCE | RFC 9221 §5.4, https://www.rfc-editor.org/rfc/rfc9221#section-5.4 |
| "Implementations can optionally support allowing the application to specify a sending expiration time beyond which a congestion-controlled DATAGRAM frame ought to be dropped without transmission." quinn has no such option. | SOURCE + OBSERVED absence | RFC 9221 §5.4; no expiry field in `datagrams.rs` or `TransportConfig` |
| "Although DATAGRAM frames are not retransmitted upon loss detection, they are ack-eliciting" | SOURCE | RFC 9221 §5.2 |
| "DATAGRAM frames do not provide any explicit flow control signaling" | SOURCE | RFC 9221 §5.3 |
| "QUIC implementations SHOULD present an API to applications to assign relative priorities to DATAGRAM frames with respect to each other and to QUIC streams." quinn has no such API; order is fixed: datagrams first. | SOURCE + OBSERVED | RFC 9221 §5.1; `mod.rs:3350,3406` |
| RFC recommends advertising `max_datagram_frame_size` 65535; quinn advertises `min(datagram_receive_buffer_size, 65535)` = 65535 by default | SOURCE + OBSERVED | RFC 9221 §3; `transport_parameters.rs:170-172` |
| `Connection::send_datagram(data)` never returns `Blocked`; it calls proto `send(data, drop=true)`, which evicts oldest queued datagrams to make space | OBSERVED | `$REG/quinn-0.11.12/src/connection.rs:448-469`; `datagrams.rs:42-45,154-161` |
| `send_datagram_wait` "will wait for buffer space during congestion conditions, which effectively prioritizes old datagrams over new datagrams" | Docs | `quinn-0.11.12/src/connection.rs:471-482` |
| `datagram_send_buffer_size` default 1,048,576; `datagram_receive_buffer_size` default `Some(1,250,000)` (`None` disables datagrams and makes `send` return `Disabled`) | Source | `transport.rs:395-396`; `datagrams.rs:29-31` |
| Receiver side: when unread incoming datagrams exceed the receive buffer, "old datagrams are dropped until it is no longer exceeded" | Docs + Source | `transport.rs:286-297`; `datagrams.rs:145-148` |
| `max_datagram_size()` "may change over the lifetime of a connection according to variation in the path MTU estimate ... guaranteed to be a little over a kilobyte at minimum" | Docs | `quinn-0.11.12/src/connection.rs:485-501` |
| A queued datagram that does not fit the rest of the current packet is put back and sent in a later packet ("Future work: we could be more clever about cramming small datagrams") | OBSERVED | `datagrams.rs:204-220` |
| Datagrams count as ack-eliciting and in-flight bytes, so they use and are limited by the same congestion window and pacer as streams | OBSERVED | `mod.rs:3726` (`can_send_1rtt` includes datagrams), congestion/pacing gate `mod.rs:604-640` |
| RFC 9308 §15: "applications that use the QUIC datagram service do not need to implement their own congestion control ... QUIC datagrams are not flow controlled, and as such data chunks may be dropped if the receiver is overloaded." | SOURCE | https://www.rfc-editor.org/rfc/rfc9308#section-15 |

INFERRED consequence for small live updates: a datagram skips stream head-of-line blocking (a lost datagram does not hold the next one), but it does not skip the congestion window, the pacer or a bottleneck queue in the network. On the capped link in the earlier T2 run, where the live median was set by a 250 ms router queue that Cubic kept full, nothing in the datagram path changes that queue.

---

## 2. Loss and the slow tail on a reliable stream

**Conclusions**

1. A lost packet on a stream is detected only when an ACK arrives for a **later** packet (packet threshold 3, or time threshold 9/8 × max(smoothed RTT, latest RTT)), or else when the probe timeout fires. Everything later on that stream waits for the retransmission. (SOURCE RFC 9002 §6.1-6.2; OBSERVED `mod.rs:1692-1760`.)
2. On a thin live stream, a later packet exists only when the next update is sent. So the delay added by one loss ≈ **the gap until the next update + one RTT**, when another update follows soon. This explains the worst values measured in T1 at 1% loss: one-way + 20 ms gap + RTT = 95 ms at RTT 50 (measured worsts 97.0, 97.1 ms) and 245 ms at RTT 150 (measured 245.8, 246.7, 248.3 ms). (INFERRED: source rule applied to the T1 numbers in NOTES.md.)
3. If the lost packet is the last one for a while (end of a burst, a keystroke echo with nothing after it), only the PTO recovers it: **PTO = smoothed_rtt + max(4·rttvar, 1 ms) + peer max_ack_delay (25 ms)**, doubling on each consecutive expiry up to 2^16. At a steady RTT of 50 ms with little variance this is roughly 80 to 90 ms before the first probe, then one more one-way trip. (SOURCE RFC 9002 §6.2.1; OBSERVED `paths.rs:331-333`, `mod.rs:1831-1865,1920-1926,4053`; the ms figure is INFERRED.)
4. Before the first RTT sample (a new connection, or a migration to a new IP), the timers are built on `initial_rtt` = 333 ms with rttvar = 166 ms, so the first PTO is about 1 s. That is the "one lost handshake packet costs about 1 s" seen in T4b. (SOURCE RFC 9002 §6.2.2; OBSERVED `transport.rs:384`, `paths.rs:303-309`.)
5. The receiver's ACK policy matters for thin traffic. quinn by default ACKs after **2** ack-eliciting packets, or immediately on a gap (out-of-order), otherwise within its 25 ms `max_ack_delay`. A lone packet is acknowledged up to 25 ms late, and that 25 ms is built into the sender's PTO. (OBSERVED `spaces.rs:645-652,698-771`; `transport_parameters.rs:60`.)
6. quinn implements the ACK-frequency extension (draft -04). Both quinn ends advertise `min_ack_delay` = 1 ms, so between two quinn endpoints the sender can ask the receiver to ACK every packet and to use a smaller `max_ack_delay`, and quinn's PTO probes already carry IMMEDIATE_ACK. quinn has no setter for its own advertised `max_ack_delay` (fixed at 25 ms); the only way to lower it is to have the **peer** request it through `AckFrequencyConfig`. (OBSERVED, see table.)
7. Pacing: quinn paces every congestion-controlled packet with a token bucket refilled at 1.25 × cwnd / smoothed_rtt; a burst may be up to cwnd × 2 ms / RTT, clamped to 10 to 256 packets. A single small update never waits for the pacer, because the bucket holds at least 10 full packets. (OBSERVED `pacing.rs:1-151`; "never waits" is INFERRED from the minimum bucket size.)

**Evidence**

| claim | label | anchor |
|---|---|---|
| "The RECOMMENDED initial value for the packet reordering threshold (kPacketThreshold) is 3" and "SHOULD NOT use a packet threshold less than 3" | SOURCE | RFC 9002 §6.1.1 |
| Time threshold "max(kTimeThreshold * max(smoothed_rtt, latest_rtt), kGranularity)"; "The RECOMMENDED time threshold (kTimeThreshold) ... is 9/8. The RECOMMENDED value of the timer granularity (kGranularity) is 1 millisecond." "Smaller thresholds reduce reordering resilience and increase spurious retransmissions, and larger thresholds increase loss detection delay." | SOURCE | RFC 9002 §6.1.2 |
| "PTO = smoothed_rtt + max(4*rttvar, kGranularity) + max_ack_delay"; "When a PTO timer expires, the PTO backoff MUST be increased, resulting in the PTO period being set to twice its current value." | SOURCE | RFC 9002 §6.2.1 |
| "When no previous RTT is available, the initial RTT SHOULD be set to 333 milliseconds. This results in handshakes starting with a PTO of 1 second"; "Resumed connections over the same network MAY use the previous connection's final smoothed RTT value as the resumed connection's initial RTT." | SOURCE | RFC 9002 §6.2.2 |
| quinn defaults `packet_threshold: 3`, `time_threshold: 9.0 / 8.0`, `initial_rtt: 333 ms` ("per spec"), `persistent_congestion_threshold: 3`; `TIMER_GRANULARITY` 1 ms | Source | `transport.rs:382-384,391`; `lib.rs:334` |
| `loss_delay = max(rtt.conservative() * time_threshold, TIMER_GRANULARITY)`; packet lost if `packet_too_old \|\| largest_acked >= packet + packet_threshold` | OBSERVED | `mod.rs:1696-1697,1724-1725` |
| `pto_base = srtt + max(4*var, 1ms)`; Data space adds `max_ack_delay_for_pto() * backoff`; `backoff = 2^min(pto_count,16)` | OBSERVED | `paths.rs:331-333`; `mod.rs:1831-1856,4053` |
| On PTO quinn sends 2 probe packets carrying new data if any, else retransmits the oldest in-flight packet's frames | OBSERVED | `mod.rs:1679-1688`; `spaces.rs:115-151` |
| Probes request IMMEDIATE_ACK when the peer supports ACK frequency | OBSERVED | `mod.rs:484-489`, `spaces.rs:124-128` |
| quinn advertises `min_ack_delay` = 1 ms always (marks support) and `max_ack_delay` default 25 ms (not set from config) | OBSERVED | `transport_parameters.rs:60,174-176,143-170` |
| Receiver ACK policy: `ack_eliciting_threshold: 1` (ACK when more than 1 unacked, i.e. every second packet), `reordering_threshold: 1` (immediate ACK on gap per RFC 9000 §13.2.1), else MaxAckDelay timer | OBSERVED | `spaces.rs:645-652,718-731,742-749` |
| RFC 9000: "A receiver SHOULD send an ACK frame after receiving at least two ack-eliciting packets"; "an endpoint SHOULD generate and send an ACK frame without delay when it receives an ack-eliciting packet ... [with] missing packets between that packet and this packet"; max_ack_delay default "25 milliseconds" | SOURCE | RFC 9000 §13.2.1, §13.2.2, §18.2 |
| `AckFrequencyConfig` defaults: `ack_eliciting_threshold` 1, `max_ack_delay` None (use peer's), `reordering_threshold` 2; "The defaults produce behavior slightly different than the behavior without this extension, because they change the way reordered packets are handled"; config ignored if peer lacks support | Docs + Source | `transport.rs:475-551`, `TransportConfig::ack_frequency_config` doc `transport.rs:240-251` |
| Requested max_ack_delay = `max(min(configured or peer's, max(rtt, 25 ms)), peer min_ack_delay)`; once the peer ACKs the frame, the sender's PTO uses the new value | OBSERVED | `ack_frequency.rs:37-55,105-113,160` |
| Draft: "When sending PTO packets, one can include an IMMEDIATE_ACK frame to elicit an immediate acknowledgment ... allowing the sender to exclude the peer's max_ack_delay from subsequent PTO calculations." quinn sends IMMEDIATE_ACK but does **not** drop max_ack_delay from the PTO | SOURCE + OBSERVED | draft-ietf-quic-ack-frequency-11 §7; `mod.rs:1855,1920-1926` |
| Pacer: "The bucket refills at a rate slightly faster than one congestion window per RTT"; `BURST_INTERVAL_NANOS = 2 ms`, `MIN_BURST_SIZE = 10`, `MAX_BURST_SIZE = 256` packets; tail-loss probes not congestion-blocked but are paced | OBSERVED | `pacing.rs:7-14,90-110,145-151`; `mod.rs:604-640` |
| RFC 9002 §7.7: "A sender SHOULD pace sending of all in-flight packets"; "packets containing only ACK frames SHOULD therefore not be paced" | SOURCE | RFC 9002 §7.7 |
| Within one stream, retransmitted ranges are sent before new data | OBSERVED | `send_buffer.rs:93-115` |
| Receiver hands out new per-stream credit (MAX_STREAM_DATA) once the application has read 1/8 of `stream_receive_window` | OBSERVED | `streams/recv.rs:123`; connection-level `state.rs:995` |
| `RecvStream::read_chunk(max, ordered=false)` yields out-of-order segments: "Unordered reads are less prone to head-of-line blocking within a stream, but require the application to manage reassembling" | Docs | `quinn-0.11.12/src/recv_stream.rs:159-172` |

---

## 3. Congestion control in quinn-proto 0.11.19

**Conclusions**

1. Three controllers ship: **Cubic (default)**, **NewReno**, **BBR (marked "Experimental! Use at your own risk.")**. Choose one with `TransportConfig::congestion_controller_factory(Arc::new(congestion::NewRenoConfig::default()))` (or `CubicConfig`, `BbrConfig`); each side picks its own, since it governs only what that side sends. (OBSERVED `congestion.rs:8-14`; `transport.rs:322-339,400`; `bbr/mod.rs:19-24`.)
2. None of the three says anything about low-rate interactive traffic in its docs. What the source shows:
   - Cubic and NewReno do not grow the window while the connection is app-limited (`on_ack` returns early), and neither has any idle restart. A connection that only carries small live updates stays near its initial window of **12,000 bytes** (14,720 clamped to 10 × 1200). That is enough for small updates; it matters when a 100 KB page follows a quiet period: the page starts at the initial window, not at the link's rate. (OBSERVED `cubic.rs:102-108,263-268`; grep for "idle"/"restart" in `cubic.rs` and `new_reno.rs`: none. Effect on a page is INFERRED.)
   - Cubic reduces its window by β = 0.7 on loss, NewReno by `loss_reduction_factor` 0.5; on persistent congestion (3 PTOs) both drop to 2 × MTU. (OBSERVED `cubic.rs:185-216`; `new_reno.rs:160-166`.)
   - quinn's BBR barely reacts to loss: `on_congestion_event` only adds to a lost-byte counter, which puts it in a "conservation" recovery mode. BBR computes its own `pacing_rate`, but quinn's connection never uses it; the pacer is the shared cwnd/RTT token bucket. The value only reaches qlog metrics. A BBR whose pacing rate is unused paces by window, not by measured bandwidth, which fits T2's observation that BBR filled the capped relay queue and dropped thousands of packets. (OBSERVED: `bbr/mod.rs:468-476`; `pacing_rate` referenced only in `paths.rs:191-204` qlog metrics and inside `bbr/mod.rs`; link to the T2 result is INFERRED.) BBR's initial window is 200 × 1200 = 240,000 bytes (`bbr/mod.rs:531-537,648`).
3. On a rate-capped link with a deep queue, loss-based Cubic and NewReno fill the queue before they back off. That is the mechanism behind T2's 237 ms live median on the capped link. Standards and builders say the same. (SOURCE below; T2 link INFERRED.)

**Evidence**

| claim | label | anchor |
|---|---|---|
| `congestion_controller_factory: Arc::new(congestion::CubicConfig::default())` | Source | `transport.rs:400` |
| Cubic: "The RFC8312 congestion controller, as widely used for TCP"; initial window `14720.clamp(2*1200, 10*1200)` | Docs + Source | `cubic.rs:59,263-268`; `congestion.rs:105` |
| NewReno: "A simple, standard congestion controller"; `loss_reduction_factor: 0.5` | Docs + Source | `new_reno.rs:8,160-166` |
| BBR: "Experimental! Use at your own risk. Aims for reduced buffer bloat and improved performance over high bandwidth-delay product networks. Based on google's quiche implementation" | Docs | `bbr/mod.rs:19-24` |
| `app_limited = buf.is_empty() && !congestion_blocked` | OBSERVED | `mod.rs:947` |
| RFC 9002 §7.7 pacing "rate = N * congestion_window / smoothed_rtt ... (for example, 1.25)"; quinn uses N = 1.25 | SOURCE + OBSERVED | RFC 9002 §7.7; `pacing.rs:90` |
| MoQ transport §14.1.1: "Traditional AIMD congestion controllers (ex. CUBIC [RFC9438] and Reno [RFC6582]) are prone to Bufferbloat ... These queued packets cause head-of-line blocking and latency, even when there is no packet loss." | SOURCE | draft-ietf-moq-transport-23 §14.1.1 |
| MoQ §14.1.2: "many MOQT applications will typically be limited by the available data to send ... Many congestion control algorithms only increase the congestion window or bandwidth estimate if fully utilized. This combination can lead to underestimating the available network bandwidth." | SOURCE | draft-ietf-moq-transport-23 §14.1.2 |
| MoQ §14.1.3: "BBR's PROBE_RTT state halves the sending rate for more than a round trip ... Reno halves its congestion window upon detecting loss ... might cause issues with latency sensitive applications." quinn's BBR has a ProbeRtt mode (`K_PROBE_RTT_TIME` 200 ms) | SOURCE + OBSERVED | draft §14.1.3; `bbr/mod.rs:246,485-487` |
| Builder opinion (MoQ author's blog, an engineering write-up, not measurement): "Use a delay-based congestion controller like BBR that will detect queueing and back off." | SOURCE (opinion) | https://moq.dev/blog/never-use-datagrams/ (2024-02-17) |

UNRESOLVED: no source I found describes how quinn's BBR behaves on a link with a rate cap and a deep queue beyond the T2 measurements. A delay-based or rate-capped controller for quinn (for example a third-party `Controller` implementation) was not searched for.

---

## 4. Stream priority and fairness

**Conclusions**

1. `SendStream::set_priority(i32)` only decides **which stream's bytes go into the next packet that is being built**. Pending streams sit in a max-heap keyed by (priority, recency). Whenever a packet is built, the highest-priority stream with pending data (new or retransmitted) writes as much as fits, then the next one. Priority has no effect on: when a packet may leave (congestion window and pacer, both connection-wide), the connection `send_window` (writers blocked on it are woken in LIFO order from a `Vec`, regardless of priority), flow control credit, the receiver, or packets already in flight or queued in the network. (OBSERVED, see table.) This matches T2: priority never changed the median and only trimmed p99 on clean links.
2. A priority change on a stream that already has pending data "may only take effect after that data has been transmitted": the heap entry keeps the old value until it is reinserted. (Docs + OBSERVED: `set_priority` writes only `stream.priority`.)
3. Same-priority streams are round-robin per **packet-filling turn** when `send_fairness` is true (the default): a stream that wrote is re-queued behind all others of its priority. With `send_fairness(false)` a stream that was cut off keeps the next turn until it drains ("In order to minimize fragmentation we always try to complete a stream once part of it has been written"), even above a newly pending higher-priority stream. Since a bulk stream fills whole packets, fairness in practice alternates whole packets. (OBSERVED; "alternates whole packets" is INFERRED from `poll_transmit` taking up to the remaining packet space.)
4. Lost data is retransmitted through the same queue: a lost STREAM frame re-queues its stream at that stream's priority. A high-priority live stream's retransmission therefore goes ahead of lower-priority history; at equal priority it waits its round-robin turn. Datagram frames still go ahead of all of it. (OBSERVED `state.rs:732-746`; `mod.rs:3350,3406`.)
5. RFC 9308 notes that streams are invisible to the network, and recommends a separate connection (5-tuple) for traffic that needs different network treatment. (SOURCE.) A second connection would still share a bottleneck queue unless the network treats it differently (INFERRED).

**Evidence**

| claim | label | anchor |
|---|---|---|
| "Every send stream has an initial priority of 0. Locally buffered data from streams with higher priority will be transmitted before data from streams with lower priority. Changing the priority of a stream with pending data may only take effect after that data has been transmitted. Using many different priority levels per connection may have a negative impact on performance." | Docs | `quinn-0.11.12/src/send_stream.rs:213-220` |
| `set_priority` only assigns `stream.priority = priority` | OBSERVED | `quinn-proto .../streams/mod.rs:359-370` |
| `PendingStreamsQueue` = `BinaryHeap<PendingStream{priority, recency, id}>` plus `next` for the non-fair case; derived `Ord` puts priority before recency | OBSERVED | `streams/mod.rs:388-472` |
| `write_stream_frames` pops the top stream, writes up to the remaining packet size, re-pushes with `push_pending` (fair) or `reinsert_pending` (not fair) | OBSERVED | `streams/state.rs:598-673` |
| `send_fairness` default true; "When enabled, connections schedule data from outgoing streams having the same priority in a round-robin fashion. When disabled, streams are scheduled in the order they are written to ... Higher priority streams always take precedence over lower priority streams. Disabling fairness can reduce fragmentation and protocol overhead for workloads that use many small streams." | Docs + Source | `transport.rs:147-160,380` |
| Writers blocked on the connection limit are recorded in `connection_blocked: Vec<StreamId>` and woken by `pop()` with no priority check | OBSERVED | `streams/mod.rs:255-262`; `streams/state.rs:855-871` |
| RFC 9308 §4.2: "Prioritization is managed by the sender ... For partially reliable or unreliable streams, priority scheduling of retransmissions over data of higher-priority streams might not be desirable." | SOURCE | https://www.rfc-editor.org/rfc/rfc9308#section-4.2 |
| RFC 9308 §4.1: "stream multiplexing is not intended to be used for differentiating streams in terms of network treatment. Application traffic requiring different network treatment should therefore be carried over different 5-tuples (i.e., multiple QUIC connections)." | SOURCE | RFC 9308 §4.1 |
| RFC 9308 §4: "If one message is mapped to a single stream, resetting the stream to expire an unacknowledged message can be used to emulate partial reliability for that message." quinn's reset drops the stream's buffered data | SOURCE + OBSERVED | RFC 9308 §4; `streams/mod.rs:340-353` |

---

## 5. Windows and buffers (defaults in quinn-proto 0.11.19, which quinn 0.11.12 uses)

**Conclusions**

- The defaults are derived from "a 100Mbps link with a 100ms round trip time": `STREAM_RWND = 12,500,000 B/s / 1000 × 100 ms = 1,250,000` bytes. The connection receive window is unlimited (2^62−1), the send window is 8 × STREAM_RWND = 10,000,000 bytes, the datagram receive buffer is 1,250,000 bytes and the datagram send buffer 1 MiB. (Source `transport.rs:364-400`.)
- The docs size windows only for throughput (latency × throughput). They say nothing about bounding queueing delay for interactive data. The earlier run showed that the per-stream receive window (1.25 MB) is what bounded backlog ahead of a live frame on a shared stream and what defeated "latest-wins". (Docs `transport.rs:106-145`; tie to T2/T3 from NOTES.md.)
- Windows can be changed on a live connection with `Connection::set_send_window` / `set_receive_window` (`quinn-0.11.12/src/connection.rs:651-662`). Per-stream receive window is fixed per connection from `TransportConfig` (no per-stream setter found; grep of `quinn-0.11.12/src` for `set_receive_window` shows only the connection-level one: OBSERVED).
- "Worst-case memory use is directly proportional to `max_concurrent_bidi_streams * stream_receive_window`" (Docs `transport.rs:66-67`).

(Full values in the table at the end.)

---

## 6. Moving networks, 0-RTT, idle timeout, keep-alive

**Conclusions**

1. **Server side.** `ServerConfig::migration` defaults to true. The server accepts packets from a new client address, validates the path with PATH_CHALLENGE, and resets RTT, congestion and MTU state for the new path, unless only the port changed on IPv4 (treated as NAT rebinding, state kept). After a reset the RTT estimate is back to 333 ms, so the first PTO on the new path is about 1 s, and the window restarts from the initial window. (OBSERVED `config/mod.rs:215-219,244,288-295`; `mod.rs:3063-3103,1129-1135`; SOURCE RFC 9000 §9.4.) Note the IPv6 same-IP case is **not** treated as rebinding in this version (`remote.is_ipv4() &&` at `mod.rs:3069`, OBSERVED).
2. **Client side.** quinn does not watch for interface changes. If the endpoint socket is bound to the wildcard address, the OS picks the new source address on the next send, and the server migrates when that packet arrives. But a client that is only receiving sends nothing, and the server's packets still go to the old address. So the move is noticed only when the client next sends: user input, an ACK of something it received, or a keep-alive. `Endpoint::rebind(socket)` swaps the socket explicitly, and `local_address_changed` switches to a fresh connection ID and sends a PING. (Docs `quinn-0.11.12/src/endpoint.rs:239-252`; OBSERVED `mod.rs:3105-3109`; DeepWiki answer for quinn-rs/quinn agrees: "A wildcard bind does not make Quinn detect a changed network interface or automatically rebind the socket". The receive-only consequence is INFERRED, not tested.)
3. **Idle timeout.** The default is 30 s ("recommended by RFC 9308 § 3.2"), and the effective value is the smaller of the two ends' values. The timer is reset only by **received** authenticated packets (and quinn uses max(timeout, 3 × PTO)). That is why T4a's sender, writing into a black hole, still timed out at 30 s. (OBSERVED `transport.rs:375-376`; `mod.rs:1937-1939,1982-1993,4104-4111`.)
4. **Keep-alive.** Off by default. When set, a PING is sent after `interval` without **receiving** anything; one side is enough. (Docs `transport.rs:259-269`; OBSERVED `mod.rs:1995-2001`.) RFC 9308 suggests about 30 s on the public internet with a NAT, and warns that pinging more often than that costs power on mobile devices. (SOURCE.)
5. **0-RTT.** The client needs a resumption ticket from an earlier connection to the same server name. quinn's default rustls client caches 256 server names in memory, and its default server config sets `max_early_data_size = u32::MAX`. The server must take the connection with `into_0rtt()`; the client sees `ZeroRttAccepted` resolve to false if the server rejects, and early streams then fail with `ZeroRttRejected`. Replay: "vulnerable to replay attacks, and should therefore never invoke non-idempotent operations." (Docs `quinn-0.11.12/src/connection.rs:86-125`; `quinn-proto .../crypto/rustls.rs:280-287,435-436,487`; SOURCE RFC 9001 §9.2.) The server's ticket key and the client's ticket cache are in memory by default, so a process restart on either side loses 0-RTT (Docs: "servers may limit or lose for various reasons including not persisting resumption state across server restarts"). Not tested here.
6. A related point for "heals without the screen restarting": RFC 9308 notes the client (not the server) can use session resumption instead of keep-alives and "simply reconnect" after an idle timeout. (SOURCE RFC 9308 §3.2.)

**Evidence (additional quotes)**

| claim | label | anchor |
|---|---|---|
| "On confirming a peer's ownership of its new address, an endpoint MUST immediately reset the congestion controller and round-trip time estimator for the new path to initial values ... unless the only change in the peer's address is its port number." | SOURCE | RFC 9000 §9.4 |
| "An endpoint MUST NOT initiate connection migration before the handshake is confirmed" | SOURCE | RFC 9000 §9 |
| quinn: "Reset rtt/congestion state for new path unless it looks like a NAT rebinding. Note that the congestion window will not grow until validation terminates." | Source comment | `mod.rs:3066-3068` |
| Path validation timer = 3 × max(PTO new, PTO old) | OBSERVED | `mod.rs:3099-3102` |
| `Endpoint::rebind`: "Allows the endpoint's address to be updated live, affecting all active connections. Incoming connections and connections to servers unreachable from the new address will be lost." | Docs | `quinn-0.11.12/src/endpoint.rs:247-252` |
| RFC 9308 §3.2: "[Hatonen10] suggests that 30 seconds might be a suitable value for the public Internet when a NAT is on path ... Sending PING frames more frequently than every 30 seconds over long idle periods may result in ... unacceptable power usage for power-constrained (mobile) devices." | SOURCE | https://www.rfc-editor.org/rfc/rfc9308#section-3.2 |
| RFC 9001 §9.2: "the responsibility for managing the risks of replay attacks with 0-RTT lies with an application protocol." | SOURCE | https://www.rfc-editor.org/rfc/rfc9001#section-9.2 |
| RFC 9221 §3: a client using 0-RTT MAY store the server's `max_datagram_frame_size` and send datagrams in 0-RTT | SOURCE | RFC 9221 §3 |
| quinn 0.11.12 has no public `Connection::ping`; grep of `quinn-0.11.12/src/connection.rs` for `ping` and `immediate_ack` finds nothing. The application cannot ask the transport for an ack-eliciting probe after a suspected outage except by sending data. | OBSERVED | grep result |

---

## 7. What builders of low-latency things over QUIC do (primary documents only)

**Conclusions (what each source proposes; none of these measured our case)**

- **Media over QUIC (IETF draft-ietf-moq-transport-23).** Reliable ordered data goes on streams: "typically with a one-to-one mapping between Subgroups and streams" (§2.2). Datagrams are a separate delivery mode. Late data is dropped by **resetting the stream** after a delivery timeout, and the draft warns that data already inside the transport cannot be timed out: "implementations SHOULD minimize the amount of data buffered at the underlying transport layer, as any data buffered at this layer can no longer be timed out" (§5.2). For datagrams it points to time-bounded queues "such as the outgoingMaxAge parameter in the W3C WebTransport API" (§5.2). Priorities are an application-level scheduling order across subgroups and datagrams (§5.1). Its congestion section is quoted under question 3. (SOURCE, `rfc/moqt23.txt` lines 845-856, 2340-2400, 7455-7520.)
- **MoQ's main implementer (moq.dev blog, Feb 2024; an engineering opinion piece).** Wrote "Never* use Datagrams": split data into streams ("Each stream could be a video frame, or a game update, or a chat message ... or really any atomic unit"), prioritize them, close the low-priority ones, use a delay-based controller. The exception it allows: audio with built-in forward error correction. An update dated 2026-07-31 says datagrams were added to `moq-lite` while still advising against them. (SOURCE: https://moq.dev/blog/never-use-datagrams/, https://moq.dev/blog/update-01/. This is opinion, with no measurements in the post.)
- **WebTransport.** IETF draft: "WebTransport does not provide any priority signaling mechanism for streams and datagrams within a WebTransport session; such mechanisms can be defined by application protocols" (draft-ietf-webtrans-http3-17 §3.4). W3C API: `sendOrder` gives **strict** priority, "Bytes currently queued on strictly ordered streams will be sent ahead of bytes currently queued on other strictly ordered streams created with lower send order numbers ... This is sender-side data prioritization which does not guarantee reception order". Datagrams get an `outgoingMaxAge`: queued outgoing datagrams older than it are dropped. (SOURCE, W3C CR 2026-07-30, https://www.w3.org/TR/webtransport/.) quinn has the strict-priority part (`set_priority`) and lacks the max-age part (OBSERVED, question 1).
- **IETF WebTransport session at IETF 109 (minutes).** For game streaming and remote desktop, "it is important for keyboard, mouse and control traffic not to be starved out by audio/video"; with datagrams "you still need application-layer ACKs". (SOURCE: https://datatracker.ietf.org/meeting/109/materials/minutes-109-webtrans-00, meeting minutes, not a design document.)
- **SSH3 (Michel and Bonaventure, IETF draft and arXiv 2312.08396).** A terminal protocol over HTTP/3. Each SSH channel is its own HTTP/3 stream; datagrams are used only to forward UDP; QUIC migration and faster setup are cited as benefits ("The stream multiplexing capabilities of QUIC allow reducing the head-of-line blocking that SSHv2 encounters when multiplexing several SSH channels over the same TCP connection"). Built on quic-go, not quinn. (SOURCE, `rfc/ssh3.txt` lines 210-245, 570-580.)
- **Mosh (Winstein and Balakrishnan, USENIX ATC 2012). Not QUIC, but the closest published reasoning for an interactive terminal over a lossy, roaming link.** The server sends the **latest screen state as a diff**, not every byte: "This allows the server to avoid filling up network buffers, because it does not need to send every octet generated by the application." The frame interval is at least half the smoothed RTT, "so there is about one Instruction in flight to the receiver at any time", capped at 50 Hz, with an 8 ms collection interval. Keystrokes go the other way reliably, every one. The minimum retransmission timeout was lowered to 50 ms, roaming is detected from authenticated client datagrams, and a heartbeat is sent every 3 s. (SOURCE, `rfc/mosh.txt` lines 88-100, 160-176, 205-240, 258-266; https://mosh.org/mosh-paper.pdf.) This is the T3 "latest-wins" idea, designed so that the bytes in flight stay at about one update.
- **Game networking on quinn: bevy_quinnet (crate docs).** Offers three channel kinds: `OrderedReliable` (one stream), `UnorderedReliable`, and `Unreliable` (datagrams, "an entity position sent every ticks"). (SOURCE: https://docs.rs/bevy_quinnet/latest. These are crate docs with no published latency reasoning.)
- **Remote desktop.** I found no primary engineering write-up with measured reasoning. A 2026 blog by a small open-source remote-desktop project says it uses quinn, with datagrams for media and streams for control, and gives a benchmark table. It is a single vendor's self-report, its method is not stated, and it is not an anchor. (LEAD ONLY: https://www.qubox.app/blog/why-quic.) An AWS blog says NICE DCV offers "QUIC (with Datagram Extension)" but gives no reasoning. (LEAD ONLY.)

---

## Settings table (quinn 0.11.12 / quinn-proto 0.11.19)

All "Source" lines are in `$REG/quinn-proto-0.11.19/src/` unless prefixed `quinn/` (= `$REG/quinn-0.11.12/src/`).

| setting | default | where read | what it affects for small live updates |
|---|---|---|---|
| `TransportConfig::stream_receive_window` | 1,250,000 B | Source `config/transport.rs:366-370,377` | Bytes a peer may have outstanding on one stream; bounds backlog ahead of a live frame on a shared stream, and the depth of "latest-wins" queues (T2a, T3) |
| `receive_window` (connection) | 2^62−1 (VarInt::MAX) | Source `transport.rs:378` | Connection-level credit; effectively unlimited |
| `send_window` | 10,000,000 B (8 × STREAM_RWND) | Source `transport.rs:379`; doc `:130-145` | Sender bytes buffered across all streams; blocked writers woken without priority (T2 c-sw64k starvation) |
| `send_fairness` | true | Source `transport.rs:380`; doc `:147-160` | Round-robin among equal-priority streams |
| `max_concurrent_bidi_streams` / `uni` | 100 / 100 | Source `transport.rs:373-374` | Caps open streams; matters for stream-per-message designs. Credit refreshed when 1/8 of the limit has closed (`streams/state.rs:885`) |
| `max_idle_timeout` | 30,000 ms ("recommended by RFC 9308 § 3.2"); effective = min of both ends, and at least 3 × PTO | Source `transport.rs:375-376`; `connection/mod.rs:1982-1993,4104-4111` | Connection death during outage; reset only by received packets |
| `keep_alive_interval` | None | Source `transport.rs:392`; doc `:259-269` | Traffic during silence; earliest point a moved client is noticed |
| `initial_rtt` | 333 ms | Source `transport.rs:384` | First PTO about 1 s on new connections and on migration to a new IP |
| `packet_threshold` | 3 | Source `transport.rs:382` | Loss detection by reordering count |
| `time_threshold` | 9/8 | Source `transport.rs:383` | Loss detection by time once a later packet is ACKed |
| `persistent_congestion_threshold` | 3 PTOs | Source `transport.rs:391` | Collapse of cwnd to 2 × MTU after long loss/outage |
| `ack_frequency_config` | None (the extension is still supported, `min_ack_delay` = 1 ms advertised) | Source `transport.rs:389`, `transport_parameters.rs:174-176`; doc `:240-251` | Lets the sender ask the peer to ACK every packet and sooner; PTO probes carry IMMEDIATE_ACK anyway between quinn peers |
| `AckFrequencyConfig` fields | `ack_eliciting_threshold` 1, `max_ack_delay` None, `reordering_threshold` 2 | Source `transport.rs:543-551` | See above. The default reordering 2 differs from the no-extension behaviour (1) |
| advertised `max_ack_delay` | 25 ms, no setter | Source `transport_parameters.rs:60` | Added to every PTO; worst ACK delay for a lone packet |
| receiver ACK policy without extension | ACK after 2 ack-eliciting packets, immediately on gap, else 25 ms | Source `connection/spaces.rs:645-652,698-771` | Loss detection speed on thin traffic |
| `initial_mtu` / `min_mtu` | 1200 / 1200 | Source `transport.rs:385-386` | Datagram size limit before discovery |
| `mtu_discovery_config` | Some: interval 600 s, upper bound 1452, black-hole cooldown 60 s, minimum change 20 | Source `transport.rs:387,746-755` | Raises max datagram payload to 1414 B |
| `EndpointConfig::max_udp_payload_size` | 1472 (1500 − 28) | Source `config/mod.rs:60` | Advertised receive limit |
| `pad_to_mtu` | false | Source `transport.rs:388` | Padding small packets (privacy versus bytes) |
| `datagram_receive_buffer_size` | Some(1,250,000) | Source `transport.rs:395` | Enables datagrams; oldest unread incoming datagrams dropped past it |
| `datagram_send_buffer_size` | 1,048,576 | Source `transport.rs:396` | Queue of unsent datagrams under congestion; only limit on their staleness |
| max datagram payload | MTU − 38 (1162 at 1200, 1414 at 1452) | INFERRED from `connection/datagrams.rs:82-96`, `connection/mod.rs:3763-3776`, `frame.rs:902`, `cid_generator.rs:167-168` | Fits any live update |
| `congestion_controller_factory` | `CubicConfig::default()` | Source `transport.rs:400` | Queueing on capped links; reaction to loss |
| Cubic initial window | 12,000 B | Source `congestion/cubic.rs:263-268` | Start rate for a page after quiet; no growth while app-limited |
| NewReno | initial 12,000 B, loss factor 0.5 | Source `congestion/new_reno.rs:160-166` | Alternative loss-based controller |
| BBR | initial 240,000 B; "Experimental"; own pacing rate unused by connection | Source `congestion/bbr/mod.rs:19-24,531-537,648`; `connection/paths.rs:191-204` | Faster under random loss (T2), worse queueing on a capped link (T2) |
| pacer | refill 1.25 × cwnd / srtt; burst cwnd × 2 ms / srtt clamped 10..256 packets | Source `connection/pacing.rs:90,145-151` | Single small updates not delayed (INFERRED) |
| `enable_segmentation_offload` | true | Source `transport.rs:402` | Not examined for macOS |
| `crypto_buffer_size` | 16 KiB | Source `transport.rs:393` | Not relevant to live data |
| `allow_spin` | true | Source `transport.rs:394` | Not relevant |
| `ServerConfig::migration` | true | Source `config/mod.rs:215-219,244` | Server follows a client to a new address |
| `ServerConfig::retry_token_lifetime` | 15 s | Source `config/mod.rs:242` | Not relevant unless Retry is used |
| PTO backoff cap | 2^16 | Source `connection/mod.rs:4053` | Recovery wait after long outage (T4a) |
| stream priority | 0; i32; higher first | Docs `quinn/send_stream.rs:213-220` | Packet-fill order only |
| 0-RTT | client: rustls in-memory resumption, 256 names; server: `max_early_data_size = u32::MAX` | Docs `crypto/rustls.rs:280-287,435-436`; Source `:487` | 1-RTT reconnect; replay risk |

---

## Settings and choices an experiment should vary (sources leave the effect on small live updates open)

1. **Datagrams vs one live stream vs one stream per update**, under random loss **and** under a capped link with a deep queue. Sources say datagrams avoid head-of-line blocking, and that they are congestion-controlled and go first in quinn's packets. None says how they compare in quinn when the bottleneck queue, not loss, sets the delay (T2 capped rows).
2. **`datagram_send_buffer_size`** (1 MiB down to a few KB) with `send_datagram` vs `send_datagram_wait`, on a 20 KB/s link. The source shows no age limit; how stale delivered datagrams get is unmeasured.
3. **`ack_frequency_config`**: `ack_eliciting_threshold` 0, requested `max_ack_delay` 1 to 5 ms, `reordering_threshold` 1 vs the default 2. Measure the tail after a loss on a thin stream, and the case where the **last** update of a burst is lost (PTO path). Also the extra ACK traffic.
4. **`initial_rtt`** (333 ms vs a value remembered from the last connection, as RFC 9002 §6.2.2 allows). Measure with loss of a handshake packet and after a migration to a new IP.
5. **`time_threshold` / `packet_threshold`** below the RFC values (e.g. time 1.0, packet 3 kept). The RFC warns about spurious retransmission; the tail gain for one-packet updates is unmeasured.
6. **Congestion controller × bottleneck queue depth** (Cubic, NewReno, BBR; queue 25 / 100 / 250 ms) with live updates plus a 100 KB page. Also an application-side cap on page send rate below the link rate. T2 varied the controller at only one queue depth.
7. **Page burst after a quiet period**: time to deliver a 100 KB page after N seconds of only small updates, with Cubic's app-limited window (12 KB start), against `CubicConfig::initial_window` raised.
8. **`stream_receive_window` on the page stream only.** Not possible per stream in quinn (connection-wide). So compare a lowered connection-wide value with resetting stale page streams (`SendStream::reset`), the MoQ delivery-timeout pattern.
9. **`send_fairness` false vs true** with many small streams (the docs claim less fragmentation; unmeasured for a live stream next to a page stream).
10. **Unordered reads** (`read_chunk(ordered=false)`) on a live stream whose messages are self-delimiting at fixed offsets. Can that remove stream head-of-line blocking without datagrams?
11. **Network move on a real device** (Wi-Fi to phone hotspot): wildcard socket vs explicit `Endpoint::rebind`, with and without client `keep_alive_interval` (1 / 5 / 15 s), measuring time until updates flow again and whether RTT and congestion state restarted. Include an IPv6 path (quinn treats an IPv6 same-IP change as a new path).
12. **0-RTT across process restarts** (persisted tickets) and the rejection path. Both were untested in T4b.
13. **One connection vs two** (live updates on their own connection, RFC 9308 §4.1) on a capped link. The sources predict that a shared bottleneck queue still dominates; unmeasured.

---

## Gaps and things I could not establish

- No experiment was run in this lane. Every "INFERRED" delay figure is arithmetic from the source rules, not a measurement. The reconciliation of T1 worst cases (one-way + gap + RTT) uses NOTES.md numbers only.
- macOS behaviour of a wildcard-bound UDP socket when the default interface changes (does `sendmsg` fail, or silently use the new source?) was not checked. UNRESOLVED.
- Whether quinn's BBR has any published evaluation by the quinn maintainers: not searched beyond the doc comment.
- The quinn ACK-frequency implementation follows draft -04 while the draft is at -14. Frame encodings differ between drafts; this does not matter between two quinn peers, but I did not compare the -04 and -14 semantics in detail.
- Third-party controllers (delay-based or rate-capped) for quinn's `Controller` trait: not searched.
- Remote-desktop or game builders with a primary, reasoned write-up about streams vs datagrams over QUIC: none found beyond the IETF 109 minutes and MoQ. Searches: "remote desktop protocol over QUIC engineering blog streams versus datagrams latency design" (Perplexity) returned only one vendor blog (lead only) and an AWS how-to.
- Searches that found nothing new: none recorded beyond the one above. Queries used: "\"Never use datagrams\" Media over QUIC blog streams instead of datagrams"; "SSH3 secure shell over HTTP/3 QUIC paper arXiv Michel Bonaventure"; "bevy_quinnet channels OrderedReliable UnorderedReliable Unreliable stream per message datagram"; one Perplexity ask restricted to ietf.org about MoQ stream/datagram mapping (its answer was then checked against the -23 text, and only the text is cited); one DeepWiki question on quinn-rs/quinn about migration (agrees with the source read here).
