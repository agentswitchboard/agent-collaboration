# The station chief's second note: dynamic prioritization on quinn (pasted by the owner, 5 Dec 18:52 ET)

Pasted by the owner with the words "See this too". Its author says it verified quinn's public interfaces and read the scheduler, and did not benchmark the proposed shape. Kept as received; the page layout and the interactive example were lost in the paste.

---

Quinn supports dynamic stream prioritization natively, including changing the priority of an existing stream while the connection is running. You don’t need to implement your own QUIC packet scheduler.

However, there’s an important distinction between prioritizing streams and prioritizing entire sessions. Quinn understands streams; your application understands sessions, terminal focus, user activity and urgency.

1. What Quinn gives you natively

stream.set_priority(100)?; // High priority
stream.set_priority(50)?;  // Medium priority
stream.set_priority(0)?;   // Default
stream.set_priority(-50)?; // Background

You can change these values throughout the lifetime of a stream.

Capability	Quinn
Change stream priority at runtime	Yes
Strict priority scheduling	Yes
Round-robin within the same priority	Yes
Weighted bandwidth allocation	No built-in API
Group streams by session	Application responsibility
Pause and resume a producer	Application responsibility
Automatic congestion control and pacing	Yes

Higher numbers receive higher priority. Quinn also supports TransportConfig::send_fairness(true) to distribute transmission opportunities among streams with equal priority. Rust +1

2. Dynamic session prioritization

Imagine three agent sessions running over one QUIC connection. Each session has independent streams for terminal output, history and events.

Interactive example — switch the focused session

Session ASession BSession C

Session A

Focused

Live terminal

100

Session events

80

History transfer

50

Session B

Background

Live terminal

30

Session events

20

History transfer

0

Session C

Background

Live terminal

30

Session events

20

History transfer

0

Quinn stream scheduler

Higher priority first · equal priorities round-robin

Congestion control and pacing

Shared QUIC connection

Illustrative priority policy, not measured bandwidth allocation. Priority 100 does not mean 100% bandwidth.

When the user switches from session A to B, you update the priority of the relevant streams. You don’t need to reconnect, move data between connections or restart the terminal.

3. The important catch: reprioritization isn’t instantaneous

I checked Quinn’s actual scheduler implementation as well as its API documentation.

Internally, pending streams are stored in a priority queue. Changing a stream’s priority updates its state, but an existing queue entry may retain its old priority until it is scheduled again. The scheduler then reinserts it using the updated priority. source +1

This means:

* Demoting an active history stream can take effect after its next scheduling opportunity.
* Promoting an already-queued background stream may be delayed.
* Packets already transmitted cannot be preempted.
* A high-priority stream can still be blocked if background streams have consumed all connection-level send credit.

That last point is particularly important. Scheduling priority and admission into the send buffer are different things.

4. How I would architect it

Client / TUI

Focus · visibility · user interaction · subscriptions

Priority policy updates

Session priority controller

Maps user intent to stream priority and write budgets

Control

RPC · input

Urgent

Live data

Terminal · events

Adaptive

Bulk data

History · logs

Bounded

Quinn

Stream scheduling · retransmission · congestion control · pacing

Network

I would implement a small application-level priority controller, not a full transport scheduler.

For example, the controller could use these signals:

Trigger	Action
User switches session	Promote its live streams
User starts typing	Prioritize input and interactive output
Approval requested	Promote approval message delivery
Terminal is visible	Maintain live output priority
Session is hidden	Reduce priority or pause bulk producers
User scrolls into history	Promote the relevant history transfer
Network becomes congested	Reduce bulk write budgets
Network recovers	Increase background write budgets

The client sends focus and subscription changes over a high-priority control stream. The host applies those changes to its outgoing SendStream handles. Priority is local to the sender; Quinn does not automatically communicate it to the other endpoint.

5. Preventing history from interfering with live text

Suppose you have 200 MB of session history to transfer.

You don’t want to indiscriminately feed the entire history into Quinn. Instead, control how much bulk data is outstanding while leaving space for interactive traffic.

Quinn provides a dynamically adjustable connection-wide send window:

connection.set_send_window(bytes);

This limits buffered application data across streams, but it does not reserve capacity for particular priorities. Rust +1

For stronger control, you can use bounded outstanding bulk bytes, receiver acknowledgments of consumed offsets, and producer pause/resume. Simply breaking a large write into smaller chunks isn’t sufficient if you immediately enqueue every chunk.

You also need to avoid setting the bulk limit too low, or you’ll unnecessarily reduce throughput on high-bandwidth, high-latency connections.

6. What about fairness between sessions?

Quinn uses strict priority, not weighted priority.

Illustrative bandwidth competition with all streams continuously ready

Strict priority

Session A

100%

Session B

0%

Weighted fairness — requires application logic

Session A

80%

Session B

20%

Conceptual example, not measured Quinn behaviour or a guaranteed allocation.

If you need guaranteed background progress, you could eventually introduce weighted deficit round-robin at the application write-admission layer.

But I wouldn’t start there. Equal-priority round-robin and temporarily reducing bulk production may be enough. Also, Quinn’s fairness operates between streams, not sessions: a session with ten streams could receive more service than a session with one.

7. What I’d benchmark next

Given your existing Quinn versus Quiche results, I would extend the benchmark to test dynamic prioritization directly.

Test	Measurement
Switch focus during history transfer	Time until first fresh text
Promote an already-buffered stream	Priority change effectiveness latency
Demote a saturated stream	Time until other streams receive service
Run 20 concurrent sessions	Fairness and starvation
Fill the connection send window	Interactive latency under backpressure
Rapidly switch sessions	Stability and scheduling overhead
Throttle background producers	Live latency versus history throughput

My recommendation: start with native Quinn priorities, independent streams for different traffic classes, a session-aware priority controller, and bounded bulk writes. Keep Quinn responsible for everything below that.

I’ve verified the public APIs and inspected the upstream scheduling implementation, but haven’t benchmarked this proposed architecture. The priority values and policies above are starting points, not tuned settings.
