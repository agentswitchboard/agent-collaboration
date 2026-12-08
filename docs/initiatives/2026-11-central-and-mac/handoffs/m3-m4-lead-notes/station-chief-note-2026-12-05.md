# The station chief's note on the transport results (pasted by the owner, 5 Dec 18:05 ET)

Pasted by the owner from his phone with the words "Here see file". It did not arrive through the Router. It was written from round 11's numbers and says its author had not seen the raw driver or the traces. Kept as received; the page layout was lost in the paste.

---

This is a useful result because it separates two problems that we previously treated as one.

Apple’s ability to enforce software pacing is no longer my primary concern. The behavior of the raw-quiche connection driver on a congested or lossy link is.

Your timer benchmarks make kqueue a particularly strong candidate. But the real QUIC results suggest that replacing the timer alone will not solve the transport problem.

1. What your measurements establish

Timer performance under CPU load

Percentage of intended transmission rate retained · 5 ms intervals

Four busy tasks

Every core busy

Tokio

70.0%

70.0%

Tokio + early wake + spin

99.9%

99.1%

Apple kqueue

99.6%

97.7%

Apple strict Dispatch

99.4%

96.2%

Timer	Reported CPU cost	My assessment
Tokio	Almost none	Too coarse for this workload
Tokio + spin	5% of a core	Useful experimental reference
Apple kqueue	0.1% of a core	Preferred Apple candidate
Apple strict Dispatch	0.1% of a core	Strong alternative

Based on your measurements, kqueue delivers nearly the precision of busy-spinning at approximately one-fiftieth of its CPU cost.

That’s an excellent reason to prioritize native asynchronous timers, particularly for iOS. It is not yet proof that the same precision will be retained inside the full connection driver.

2. But the real transport results tell a different story

Historical replay — phone link

Completion time · lower is better

Raw quiche + ordinary timer

41 s

Raw quiche + wake early

36 s

Stock tokio-quiche

32 s

Worse link — completed runs

Raw quiche + wake early

1/5

Stock tokio-quiche

4/5

Quinn

5/5

Measurements supplied by your agent; raw results have not been independently checked. Five runs are insufficient to establish failure probabilities.

On the phone link, improving timer behavior recovered five of the nine seconds separating raw quiche from stock tokio-quiche.

On the worse link, completion reliability remains a much bigger issue.

We should now investigate what the stock worker does differently from your raw driver, rather than continuing to optimize timers in isolation.

3. I found several things worth investigating in quiche’s source

A. Are we accidentally pacing the ACKs?

This would be my first check.

BBRv2 depends on timely acknowledgements to estimate bandwidth, measure RTT and recover from packet loss.

The QUIC specification explicitly recommends that ACK-only packets should not be paced. RFC Editor

Quiche’s internal pacer also distinguishes packets carrying retransmittable data from other packets. source

However, our proposed raw driver checks get_next_release_time() before knowing what kind of packet quiche will generate.

That creates a potential problem:

Desired behavior

Incoming packet

ACK when required

Peer receives feedback

Possible driver problem

Incoming packet

Wait for data pacing deadline

Delayed feedback

This could disproportionately hurt bad links, particularly if both endpoints use the raw paced driver.

I haven’t established that this is happening in your implementation. But it is a concrete hypothesis that packet traces can confirm.

Nor would I simply bypass pacing whenever an incoming packet arrives: quiche could generate a packet containing both ACK and stream data.

B. Are we processing loss-recovery deadlines independently?

Quiche has two different clocks that the driver must observe:

Clock	Purpose
get_next_release_time()	When transmission should occur
timeout_instant()	When QUIC must process recovery or protocol timers

A bad link makes the second clock much more important.

The stock tokio-quiche worker combines its release deadline and QUIC timeout, prioritizes timer handling in its event loop, and explicitly invokes on_timeout(). The source comments warn that starving timeout processing can hang connections. source

If our raw driver waits accurately for packet deadlines but occasionally misses loss-recovery deadlines, the timer microbenchmark would still look excellent while actual network performance suffers.

C. Are we unnecessarily starving BBRv2 of data?

Your bounded admission system might also interact with pacing.

Quiche distinguishes between a sender constrained by the network and one constrained by insufficient application data. Its application-limited detection influences congestion-control behavior. source

Consider this feedback loop:

Application supplies too little data

Congestion window remains underutilized

Bandwidth probing becomes less effective

BBRv2 permits a lower transmission rate

Application admits even less data

Potential self-reinforcing throughput problem

Hypothesis, not an observed result from your runs.

The admission limit that works with stock tokio-quiche might be too restrictive with software-paced raw quiche.

Bounded sending is still important. But the objective is to keep enough stream data available for quiche’s scheduler without accumulating an excessive backlog.

D. Are we measuring the right send timestamp?

I found another relevant detail in the current BBRv2 source: time_sent_set_to_now defaults to true.

Quiche’s maintainers explicitly discuss how using scheduled rather than actual send times can distort RTT estimates and harm BBR’s network model. source +1

This strengthens the argument for generating packets close to the time they’re actually transmitted.

It also means we need to check the exact configuration and pinned version before assuming that quiche accounts for planned and actual release times identically in every benchmark.

4. One important control experiment is missing

Right now, comparing raw paced quiche against stock unpaced tokio-quiche changes two variables simultaneously:

* The connection driver.
* The enforcement of pacing.

We need to isolate those.

Experiment	Driver	Pacing	What it establishes
A	Stock tokio-quiche	Unenforced	Existing reference
B	Raw quiche	Unenforced	Whether our driver itself loses performance
C	Raw quiche	Tokio + spin	Existing software-paced result
D	Raw quiche	kqueue	Proper native-timer candidate
E	Stock tokio-quiche	Linux kernel	Upstream paced reference
F	Raw quiche	Linux software	Compare software versus kernel pacing on the same machine

B is the experiment I want most.

Keep the internal BBRv2 configuration identical between A and B, including whether quiche calculates release deadlines. Only change who drives the connection.

If B performs as well as A, we have evidence that the underlying driver is sound and should concentrate on pacing integration.

If B also struggles, stop working on pacing until we understand the driver discrepancy.

5. How to diagnose the actual bottleneck

Rather than only recording history completion time, account for the time spent waiting for different things.

Where did the connection spend its time?

Proposed instrumentation categories — not measured values

Pacing wait

BBRv2 says transmission is not yet due

Timer lateness

Deadline passed, driver has not resumed

Congestion limited

Waiting for outstanding packets to be acknowledged

Application limited

Quiche has insufficient data available

Flow-control limited

Peer has not granted sufficient credit

Socket blocked

OS cannot accept outgoing packets

Recovery wait

Packet loss, retransmission or probe timeout

Some of these conditions can overlap, so record their duration and transitions rather than assuming they form mutually exclusive categories.

Then collect:

Metric	What it tells us
Actual deadline lateness during QUIC runs	Whether timer-only results transfer
BBRv2 pacing rate	Whether BBR is asking for enough throughput
Delivery rate	Whether the network delivers that throughput
Congestion window and bytes in flight	Whether available network capacity is used
ACK processing delay	Whether feedback is unnecessarily delayed
PTO events and retransmissions	Whether recovery is stalling
Outstanding application bytes	Whether admission is starving the transport
Packet sizes	Whether packets are unnecessarily small
Close reason and bytes remaining at cutoff	Why runs fail to complete

The difference between a stalled connection and a healthy connection that simply exceeds the benchmark deadline is particularly important.

6. Another detail: BBRv2 does allow controlled bursts

We should refine the definition of correct pacing slightly.

Quiche’s current pacer explicitly permits small bursts in certain circumstances, including when a connection resumes from inactivity. It reduces its ordinary burst allowance to one packet at estimated bandwidth below 1.2 Mbps. source

So the goal should be:

Transmit at the rate and release times authorized by quiche, preserving its permitted bursts without adding artificial ones.

We shouldn’t impose our own one-packet-per-wakeup rule if quiche authorizes multiple immediately eligible packets.

Conversely, we shouldn’t invent catch-up bursts when a timer wakes late.

7. My current recommendation

The emerging architecture still looks promising:

Raw quiche — unmodified

BBRv2 · Native priorities · Recovery · Flow control

Portable connection driver

Correct event handling and packet release

Current investigation

Linux

SO_TXTIME

Kernel pacing

macOS

kqueue

Software pacing

iOS

kqueue

Validate on device

I would stop spending engineering effort on Tokio timer tuning, dedicated runtimes and busy-spinning for now. Your native timer measurements are sufficiently encouraging to move on.

The next investigation should be connection-driver correctness and congestion-control feedback, particularly ACK handling, recovery deadlines and application-limited behavior.

I haven’t inspected your raw driver or the benchmark traces, so these are source-backed hypotheses rather than diagnosed bugs. Also, the wake-early timer’s excellent isolated performance does not establish that it achieved equally accurate release times during the failed QUIC runs.

But this is progress: we have considerably narrowed the problem. We no longer need to assume that macOS is inherently unsuitable for precise BBRv2 software pacing.
