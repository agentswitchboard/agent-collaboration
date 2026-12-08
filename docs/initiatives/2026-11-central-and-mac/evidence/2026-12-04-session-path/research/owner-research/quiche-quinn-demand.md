## **Verdict**

**Yes, use native QUIC priorities for demand lanes. Keep a lightweight admission controller in the daemon, rather than a second full stream scheduler.**

Your agent's reasoning is largely correct, but there are two important qualifications:

- Bounding each stream independently is not necessarily sufficient. You must also bound aggregate background traffic across the connection.
- Writing small chunks is not the same as limiting outstanding data inside QUIC.

I verified the native priority behavior against Quinn's current API and documentation. Quinn explicitly supports strict priority between streams and round-robin fairness among streams with equal priority. quiche also exposes native stream scheduling, including per-stream incremental behavior. 

Rust+3



The architecture is valid. Whether it matches or beats your measured **440 ms latency** remains an empirical question.

## **1. What you should actually delegate**

### **Daemon — demand and admission**

Your code

**Demand lanes**

Focused, visible, hidden

**Subscriptions**

What data to deliver

**Per-stream budget**

Limit outstanding bytes

**Shared budget**

Reserve room for urgent traffic

### **Quinn / quiche — native scheduler**

Library code

Control

Highest

Focused live stream

High

Visible sessions

Medium

Background replay

Low

Stream selection, packet construction, retransmission, same-priority fairness

**Congestion control + pacing**

Controls how much and how quickly data enters the network.

The architectural simplification is that your daemon no longer needs to continuously decide whether stream A or stream B should supply the next chunk of network traffic.

Instead, each stream can have an independent producer, subject to admission limits. QUIC arbitrates between the streams.

## **2. Quinn: I found an important subtlety in the source**

Quinn implements its stream scheduler using a `BinaryHeap`, ordered by priority and recency.

I checked the actual implementations of `set_priority()`, `PendingStreamsQueue` and `write_stream_frames()`.

### **Static prioritization works as expected**

When data is submitted to a stream that isn't already pending, Quinn inserts that stream into its priority queue.

```
if !was_pending {
    self.state.pending.push_pending(self.id, stream.priority);
}
```

Higher-priority streams are selected first. Equal-priority streams rotate when fairness is enabled. 

GitHub+1



### **Dynamic prioritization has a weakness**

Calling `set_priority()` updates the stream's priority field, but **does not immediately reorder the existing heap entry**.

Once the stream is selected and serviced, Quinn reinserts it using its updated priority. 

GitHub+1



This is more nuanced than saying all previously queued data must be drained before the priority changes.

#### **User switches focus from A to B**

Before focus change

Stream A

80

Heap priority: 80

Stream B

20

Heap priority: 20

Immediately after set_priority()

Stream A

20

Heap priority: still 80

Stream B

80

Heap priority: still 20

**After the streams are serviced**

Pending entries are reinserted with their updated priorities.

There is a potential failure case: if B was queued with a low priority, and higher-priority streams continuously consume capacity, B might wait a long time before it is selected and its promotion takes effect.

**A small backlog reduces the risk, but does not guarantee a bounded promotion latency.**

Also, explicitly enable:

```
transport.send_fairness(true);
```

With fairness disabled, Quinn's implementation can continue servicing a partially transmitted stream ahead of newly pending higher-priority streams to reduce fragmentation. 

GitHub+1



## **3. quiche: better native behavior for changing demand**

quiche is materially different here.

When you call:

```
conn.stream_priority(stream_id, urgency, incremental)?;
```

It replaces the stream's priority key and updates its internal scheduling queues.

I verified that its `update_priority()` implementation removes and reinserts existing entries in three queues:

| Queue       | Purpose                                  |
| ----------- | ---------------------------------------- |
| `readable`  | Streams available for reading            |
| `writable`  | Streams available for accepting writes   |
| `flushable` | Streams with data ready for transmission |

GitHub+1

This means an already-buffered stream can be promoted immediately in the scheduler without waiting to be serviced under its previous priority.

#### **Dynamic priority change comparison**

Illustrative scheduler state, not measured timing

Quinn

Focus change

Old queue position

Service

New priority

quiche

Focus change

New priority

quiche also has another advantage that I hadn't emphasized enough earlier: **priority-aware write admission APIs**.

```
conn.writable();
conn.stream_writable_next();
conn.stream_capacity(stream_id);
```

`writable()` returns writable streams in priority order. `stream_capacity()` accounts for stream-level flow control, connection-level flow control and congestion control. 

Rust+1



This gives quiche native assistance with both stream selection and write admission, although your daemon still controls how much data it actually submits.

## **4. The critical distinction: bounded writes versus bounded outstanding bytes**

This is the part I would ask your testing agent to verify carefully.

The following is **not** sufficient:

```
for chunk in history.chunks(4096) {
    stream.write_all(chunk).await?;
}
```

Although each write is only 4 KB, the loop can repeatedly submit data until the transport's available buffering capacity is exhausted.

In Quinn, even calling `flush()` doesn't solve this. Its implementation returns immediately rather than waiting for network delivery. 

source



### **What you actually need**

**Bounded write size**

4 KB per write

Many small writes accumulate.

**Bounded outstanding data**

16 KB credit window

New writes wait for credit to return.

Unfortunately, Quinn's high-level `SendStream` API doesn't expose a straightforward per-stream outstanding-byte counter or a partial-delivery acknowledgement future.

You have several options:

| Mechanism                      | What it provides                                             |
| ------------------------------ | ------------------------------------------------------------ |
| Quinn `send_window()`          | Connection-wide buffering limit                              |
| Receiver flow-control windows  | Transport-managed backpressure                               |
| Application-level byte credits | Precise per-stream outstanding-data limits                   |
| Token-bucket rate limiting     | Approximate control over admission rate                      |
| Extending `quinn-proto`        | Direct access to transport-level accounting, with maintenance cost |

I would initially investigate receiver flow control and application-level credits rather than modifying Quinn.

quiche is better positioned here because its write capacity already incorporates congestion and flow-control constraints, although it still has shared capacity that background streams can exhaust.

## **5. Why per-stream limits alone can fail**

Imagine 32 background streams, each allowed to have only 16 KB outstanding.

### **Connection buffer simulator**

Background streams

**32**

Per-stream outstanding limit

4 KiB16 KiB64 KiB

Connection send window

256 KiB512 KiB1 MiB

Potential background demand

# **512** **KiB**

Remaining send-window capacity

# **0** **KiB**

Background streams can exhaust the entire send window.

A newly arriving control message may be blocked before it reaches the priority scheduler.

Simplified model of Quinn's connection-wide send-window accounting.

Quinn's source confirms that connection-level write admission is constrained by both remaining peer flow-control credit and available local send-window capacity. Priority isn't part of that calculation. 

GitHub+1



A shared background byte budget would solve much of this problem without requiring a full custom ordering scheduler.

## **6. Demand lanes: my proposed implementation**

Demand should be a semantic concept, not a transport-specific integer.

```
enum DemandLane {
    Control,
    Focused,
    Visible,
    Background,
    Bulk,
}
```

Map each lane to a transport policy:

| Demand lane | Quinn | quiche urgency | Delivery              |
| ----------- | ----- | -------------- | --------------------- |
| Control     | 100   | 0              | Immediate             |
| Focused     | 80    | 10             | Live                  |
| Visible     | 60    | 30             | Live                  |
| Background  | 20    | 100            | Batched or state only |
| Bulk        | 0     | 200            | Bounded replay        |

For quiche, use incremental scheduling for concurrently streaming sessions.

Keep historical replay separate from live text. Otherwise, both share a single ordered byte stream, and no priority mechanism can move live text ahead of earlier history bytes on that same stream.

## **7. Quinn vs quiche for this particular architecture**

| Capability                                      | Quinn                                                | quiche                             |
| ----------------------------------------------- | ---------------------------------------------------- | ---------------------------------- |
| Native demand lanes                             | Yes                                                  | Yes                                |
| Dynamic promotion of queued streams             | Delayed                                              | Immediate queue update             |
| Same-lane fairness                              | Connection setting                                   | Per-stream incremental setting     |
| Priority-ordered writable streams               | No equivalent high-level API                         | Yes                                |
| Send admission accounts for congestion directly | Not directly in the examined write-limit calculation | Yes                                |
| Connection-wide buffering control               | Yes                                                  | Native send-capacity accounting    |
| Automatic Tokio networking                      | Yes                                                  | Requires integration               |
| Datagram scheduling                             | Before stream frames                                 | Alternates preference with streams |

The datagram distinction is also confirmed in the implementations. Neither exposes the same per-stream priority mechanism for datagrams. 

GitHub+1



**Quiche has the stronger native scheduling primitives. Quinn has the simpler networking integration.** That is a meaningful tradeoff for a daemon with dynamically changing demand.

## **8. What Sol should benchmark**

Your existing results are a useful baseline.

#### **Live text latency**

Unbounded native priorities

1400 ms

Custom scheduler

440 ms

Bounded native priorities — Quinn

Unmeasured

Bounded native priorities — quiche

Unmeasured

Existing measurements supplied by you, not independently reproduced.

I'd test five additional scenarios:

| Test                                   | What it validates                                 |
| -------------------------------------- | ------------------------------------------------- |
| Native priorities + per-stream credits | Whether basic bounded admission is sufficient     |
| Add shared background budget           | Whether urgent streams can reliably submit writes |
| Switch focus during saturation         | Quinn's stale priority-entry behavior             |
| 32–64 concurrent sessions              | Aggregate buffering and starvation                |
| Vary RTT, bandwidth and packet loss    | Latency versus bulk-transfer throughput           |

Measure p50, p95 and p99 live-text latency, focus-switch latency, bulk throughput and outstanding bytes.

Be careful not to make the outstanding window so small that it unnecessarily throttles throughput on high-latency connections. Sweep the window sizes rather than assuming 4 KB or 16 KB is optimal.

## **9. My recommendation**

I would simplify the daemon toward three components:

- `DemandManager` — decides what the user cares about.
- `AdmissionController` — manages per-stream and shared byte credits.
- `QuicTransport` — delegates stream ordering, fairness, congestion control and retransmission to the library.

I would not build another weighted priority scheduler unless benchmarks demonstrate that the native scheduler is insufficient.

For static demand lanes, I'm comfortable with Quinn. For frequent dynamic reprioritization of already-buffered sessions, I now have a stronger reason to consider quiche than I did in our earlier discussion.

**Validation scope:** I've verified the API and upstream source behavior, not executed your daemon's benchmarks or inspected its pinned dependency versions. The simplified architecture is supported by the implementations, but its performance advantage remains to be established experimentally.



Yes — you're right. **Cloudflare has an official** [`tokio-quiche`](https://github.com/cloudflare/quiche/tree/master/tokio-quiche?utm_source=chatgpt.com) **crate.** I overstated quiche's networking integration disadvantage in the previous comparison.

It is maintained within the quiche repository and supports both raw QUIC applications and HTTP/3. 

Rust+1



## **1. What tokio-quiche handles for you**

**Your daemon**

Demand lanes, RPC, subscriptions, bounded admission

**tokio-quiche**

Async connection lifecycle

UDP socket management

Inbound packet routing

Connection worker tasks

Timers and wakeups

Outbound packet flushing

**quiche**

Stream priorities, flow control, congestion control, retransmission, packet scheduling

**UDP network**

You don't have to implement the UDP event loop or manually drive QUIC timers. 

Rust+1



## **2. The difference from Quinn**

Quinn exposes independent async stream handles:

```
let (mut send, recv) = conn.open_bi().await?;

send.set_priority(80)?;
send.write_all(&data).await?;
```

tokio-quiche exposes a connection worker with application callbacks through the `ApplicationOverQuic` trait.

Its principal callbacks are:

| Callback              | Purpose                                  |
| --------------------- | ---------------------------------------- |
| `on_conn_established` | Initialize connection state              |
| `process_reads`       | Process incoming stream data             |
| `process_writes`      | Submit outgoing stream data              |
| `wait_for_data`       | Asynchronously wait for application work |
| `should_act`          | Control application processing           |

You receive a mutable reference to the underlying QUIC connection, giving you direct access to its native scheduling APIs. 

Rust



## **3. This fits demand lanes particularly well**

Inside `process_writes()`, you could conceptually do this:

```
// Apply pending focus changes.
conn.stream_priority(focused_id, 10, true)?;
conn.stream_priority(background_id, 100, true)?;

// Use quiche's native priority-ordered iterator.
for id in conn.writable() {
    let capacity = conn.stream_capacity(id)?;
    let budget = admission.available(id);

    let limit = capacity.min(budget);

    // Submit up to limit bytes from this stream.
}
```

This is illustrative pseudocode, not a complete implementation.

The interesting part is that `conn.writable()` **already returns streams in priority order**, with fairness accounted for. 

Rust



You can leverage native priority at two stages:

- **Admission:** Which stream gets to submit data.
- **Transmission:** Which buffered stream gets to fill outgoing packets.

That is arguably a better fit for your proposed design than Quinn's independent async writers.

## **4. Revised comparison**

| Capability                               | Quinn                 | tokio-quiche         |
| ---------------------------------------- | --------------------- | -------------------- |
| Tokio integration                        | Native                | Official wrapper     |
| UDP and connection management            | Automatic             | Automatic            |
| Programming model                        | Async stream handles  | Connection callbacks |
| Native stream priorities                 | Yes                   | Yes                  |
| Immediate queued-stream reprioritization | No                    | Yes                  |
| Priority-aware writable iterator         | No                    | Yes                  |
| Congestion-aware write capacity          | Less directly exposed | Yes                  |
| Per-stream incremental scheduling        | No                    | Yes                  |
| Custom application protocol              | Yes                   | Yes                  |
| Application-level control                | Moderate              | High                 |

## **5. My revised recommendation**

**I would seriously consider tokio-quiche as the preferred transport for dynamic demand lanes.**

Its connection-worker architecture gives you a natural place to apply focus changes, enforce shared byte budgets and admit writes using quiche's own priority ordering.

You still need to implement your application protocol, stream lifecycle and admission policies. But you don't need to implement either a QUIC networking driver or a custom priority scheduler.

I haven't compiled or benchmarked a raw QUIC application using tokio-quiche here. However, its documented architecture removes a substantial part of the complexity that previously made me favor Quinn.