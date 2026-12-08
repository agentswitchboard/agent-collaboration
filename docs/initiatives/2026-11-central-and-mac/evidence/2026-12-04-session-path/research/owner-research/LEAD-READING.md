# The owner's research on quinn and priorities: the Lead's reading (20:56 ET, 4 Dec 2026)

Written before any Sol saw it. The research is at quinn-priorities.md beside this file.

## Where it agrees with what we measured
- Two layers. It says: an application layer that controls what is submitted to QUIC (batching, rate limits, subscriptions, bounded queues), then QUIC's own stream priorities, then congestion control. Our measurement on 4 December said the same from the other side: priorities alone sent the right session first (1.0 s against 7.3 s) but left live text 1.4 s behind, because other sessions' data was already inside QUIC.
- "The biggest trap: excessive buffering." Same finding.
- Priority is the sender's; the device has to tell the machine what is in view. That is our interest stream. Its message shape (revision, focused, visible) is ours with better names.
- Not looking at something should mean not sending it, not only sending it later. That is "state only for sessions not in view".
- History and live updates on separate streams. Same.

## Where it differs from what we built and tested
- It says a hand-built packet scheduler is not needed: native priorities plus bounded submission. We tested the two ends and not this middle: "everything at once with priorities" and "one scheduler of ours as the only writer, priorities unused". The middle might do as well with far less code in the daemon. Not measured.
- It would re-rank streams on a focus change with set_priority. In quinn that call only stores the new number (quinn-proto 0.11.19 streams/mod.rs:359-370, opened by me); data already waiting keeps its old place. How late that makes a focus change depends on how much is waiting, which bounded submission controls. Not measured. It says quiche re-keys at once; not checked by me.
- It names the send-window trap and stops there. In quinn, the connection's send_window counts bytes "retained from application writes across all streams" (docs, opened by me), and a writer that hits it is put on a plain list of blocked streams (streams/mod.rs:259-261, opened by me). A helper read that the list is woken with no regard to priority. If so, a small window bounds buffering but lets bulk block an urgent write, and a large one lets bulk pile up. That is exactly why the challenger's specification used class ceilings and why our scheduler is the only writer. So "bounded queues" needs a mechanism: per-class ceilings, credit from the receiver, a second connection, or the single writer.
- It does not mention datagrams. In quinn they go ahead of every stream and cannot be ranked.

## One thing I told the owner that it corrects
- I said quiche has eight urgency levels. That is HTTP/3's range. Raw quiche takes a u8, default 127, lower first (docs.rs, opened by me).

## What would change in the design if its bet holds
- The daemon would not need a single-writer scheduler. Each session's task would write its own streams, ranked by class, each holding back by a small bound, with an "interest manager" translating what the device says is in view into subscriptions, bounds and priority numbers.
- If the bet fails on the send-window trap or on slow re-ranking, the single writer stays, with priority numbers set as a second guard.

## The test
Same six-session workload and phone-grade link as the priority experiment, plus the focus switch: (A) our single-writer scheduler; (B) everything at once with priorities (already measured); (C) native priorities with a small connection send window; (D) native priorities with each bulk stream holding back by credit from the receiver; (E) D with class ceilings; (F) two connections per machine, one for what is in view. And three small probes: how late a priority change takes effect in quinn with data waiting; who gets woken first when the send window frees; the same two in quiche.

## My prediction
C fails: an urgent write waits behind bulk for the window. D gets within 50 ms of A on live text at the worst 1 in 100 and within one round trip on a focus switch. So the owner's research is right that a full scheduler is not needed, provided bulk is bounded by credit and not by the window. I give this 60%.
