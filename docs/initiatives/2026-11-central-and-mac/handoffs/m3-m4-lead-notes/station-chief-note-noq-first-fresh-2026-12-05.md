# The station chief's third note: why first fresh text is later on noq (pasted by the owner, 5 Dec 20:07 ET)

Pasted by the owner with the words "Validate and test this". Written from two interim seeds. Kept as received; the page layout was lost in the paste.

Checked by the Lead in noq 1.6.0's published source the same hour: `set_incremental`, `set_affinity` and `StreamAffinity::{Any, Sticky, Block}` exist (`noq-proto-1.6.0/src/connection/streams/mod.rs:425, 476, 528-536`; `noq-1.6.0/src/send_stream.rs:253, 300`); `Bbr3Config` has one public setter, `initial_window` (`congestion/bbr3/mod.rs:2004-2022`); the pacer's burst intervals are private constants, 2 ms target and 10 ms maximum (`connection/pacing.rs:267, 272`). Not checked by the Lead: the two issue numbers and whether the first one's fix is in the pin.

---

Yes — there are settings worth testing, but I wouldn’t start by tuning BBRv3 itself. I’d first isolate whether the delay comes from stream scheduling, congestion-window availability, or network queueing.

Your interim numbers show an interesting tradeoff:

Phone-like link · mean of the two interim measurements

History transfer — lower is better

Quinn

22.6 s

Noq

18.8 s

First fresh text — lower is better

Quinn

291 ms

Noq

565 ms

Noq transfers history in 17% less time, but takes almost twice as long to deliver first fresh text. Descriptive only; these runs did not qualify for reliable timing comparisons.

The interesting part is that noq’s subsequent live text is not consistently worse. That makes me particularly suspicious of the transition from bulk transfer to interactive traffic, rather than a general inability to deliver interactive traffic quickly.

1. Three possible explanations

User switches session

Stream admission

Does fresh text have space in the connection’s send buffer?

Possible delay: history consumes all available credit.

Stream scheduler

Does the new session’s priority take effect immediately?

Possible delay: stale priorities on queued streams.

BBRv3 + pacer

Is the congestion window available? Can another packet leave?

Possible delay: waiting for ACKs or pacing credit.

Network

Packets already queued at the bottleneck cannot be overtaken.

Possible delay: bufferbloat or loss recovery.

Even if noq prioritizes the fresh text perfectly, it cannot bypass data already in flight or sitting in the network’s queues.

Your largest packet group measurements are similar, but that doesn’t rule out differences in sustained queue occupancy, congestion-window utilization or retransmission delays.

2. Settings I would test immediately

Setting	Experiment	What it tests
set_priority()	Set live streams to high priority before writing any data	Stale scheduler priorities
set_incremental(true)	Enable for all live streams	Scheduling behavior among equal-priority streams
StreamAffinity::Block	Temporarily block history when switching focus	Whether pending history transmission interferes
send_window()	Increase while bounding bulk writes separately	Connection-level admission pressure
Bulk outstanding-byte budget	Reduce progressively	Excessive history backlog
enable_segmentation_offload(false)	Diagnostic run only	UDP batching effects

I would particularly try noq’s native blocking capability:

history.set_affinity(StreamAffinity::Block)?;
live.set_priority(100)?;
live.set_incremental(true)?;
// Deliver fresh interactive output.
// Resume history.
history.set_affinity(StreamAffinity::Any)?;

Stop the history producer as well, since blocked streams still consume send-window capacity.

If this dramatically improves first-text latency, you have identified interference from bulk traffic. If it doesn’t, look further down at congestion control, network queues and loss recovery.

3. Can you tune BBRv3 directly?

Unfortunately, noq 1.6.0 exposes very little BBRv3 configuration publicly.

I checked the exact version’s Bbr3Config documentation. Although it describes pacing gains, congestion-window gains and pacing margins, the only public configuration method is initial_window(). Rust

BBRv3 parameter	Publicly configurable?
Initial congestion window	Yes
Pacing gain	No
Congestion-window gain	No
Pacing margin	No
Probe frequency	No
Loss threshold	No
Pacer burst interval	No

Increasing the initial window probably won’t help your focus-switch problem on an already-established connection.

There are two relevant outstanding bugs

#852 — Incorrect application-limited bandwidth estimation⁠￼

This is more interesting than its title suggests. Another developer reported that receiver flow-control blocking during an active bulk transfer can trigger the same bandwidth-estimation problem. A small fix eliminated their stalls, and the upstream Quinn BBRv3 PR incorporated it. GitHub

Check whether that fix is included in your pinned noq build. It could be relevant to the lossy-link failure as well.

#882 — Pacer throughput limitation⁠￼

A developer reported that increasing the internal TARGET_BURST_INTERVAL from 2 ms to 8 ms substantially improved throughput. However, this is an internal workaround, not a validated fix, and larger bursts could actually worsen interactive latency. GitHub

I would not fork noq to change these settings yet.

4. The experiment I’d ask your partner to run

Instrument the focus-switch latency as separate stages:

* Client sends focus-switch request.
* Host receives request and updates priorities.
* Host begins writing fresh text.
* QUIC accepts fresh text into its buffer.
* First packet carrying fresh text leaves the host.
* Client receives and renders fresh text.

That tells you precisely where to investigate rather than blindly changing settings.

Then compare four conditions on both libraries:

Condition	Purpose
No concurrent history	Establish interactive baseline
Unlimited history	Reproduce current behavior
Bounded history	Test admission control
History paused at switch	Isolate bulk interference

Record bytes in flight, congestion window, smoothed RTT, retransmissions and pacing rate around each switch.

My leading hypothesis is that BBRv3’s more aggressive bulk utilization is leaving less room for the transition to interactive traffic. But the scheduler and application-level backpressure could equally explain the measurements. Without the stage timings, we cannot distinguish them.

If bounded history and native priorities can preserve noq’s faster history delivery while matching Quinn’s interactive latency, that would make noq substantially more interesting for the later hardening milestone.
