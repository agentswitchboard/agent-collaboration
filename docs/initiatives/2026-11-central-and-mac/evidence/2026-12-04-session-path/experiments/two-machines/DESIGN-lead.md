# Two machines, one phone link: the Lead's test design and predictions

Written 4 Dec 2026, 18:39 ET, before reading the challenger's design of the same test and before any run.

## The question
A phone has one access link. It is connected directly to two machines. It is looking at session B on machine 2. Machine 1 has a backlog for session A, which is not in view. Each machine's scheduler knows only its own sessions. Can the two ends protect what is in view, or does that take one node that sees the phone's whole link?

## Why it could fail (the mechanism to look for)
- Two connections means two congestion controllers. Left alone they split the bottleneck without regard to what is in view.
- Live text is small, so its share of the rate is not the problem. The problem is the queue: machine 1's bulk fills the queue in front of the phone and every packet for B waits in it. On a deep queue that is seconds.
- When B itself needs bulk (its first screen, or pages during a scroll) it gets about half the rate, so it takes about twice as long.
- On a focus switch, what a machine already handed to QUIC, and what already sits in the bottleneck queue, cannot be recalled.

## Arrangement
- One phone process with one gateway. Two machine processes, each with its own QUIC connection to the phone and its own scheduler (the one from the priority experiment). BBR on both.
- One shared bottleneck toward the phone: both connections' packets pass through one rate limit and one queue in the userland relay. The relay logs its queue depth every 10 ms. If the existing relay limits per connection, sharing one limiter and one queue is the first thing to build and to prove with a two-flow smoke test.
- Machine 1 can be given a different base delay from machine 2 (machines are in different places).

## Links
- L-phone, as before: 300 ms round trip with 30 ms jitter, about 5% loss in bursts, 256 KiB/s, 64 KB queue.
- L-deep, new, my proposal until the challenger supplies sourced numbers: 100 ms round trip, no random loss, a tail-drop queue of 1.5 MB, capacity stepping between 1 MiB/s for 4 s and 128 KiB/s for 2 s. Reason: measurements of phone networks show loss mostly hidden and capacity moving by about ten times within a second (the LTE study and Sprout, both opened by me earlier today).
- One cell with unequal delays: machine 1 at 300 ms, machine 2 at 80 ms.

## Workload (made-up content)
- Session B on machine 2, in view: live text every 20 ms; at 3 s a scroll that needs ten pages of 50 KB.
- Machine 1, not in view: session A with a 5 MB catch-up waiting, plus live text for A and four other sessions.
- Return case: both connections come back from a 5 s outage with those backlogs.
- Switch case: at 6 s the phone switches to A. A stale "focus is B" message is delivered to machine 1 after the "focus is A" one.

## Treatments
- ALONE: only machine 2 sends. The ceiling.
- NONE: no coordination. Machine 1 treats A as it would for any connected device.
- FOCUS: the gateway tells each machine what is in view. Machine 1 then paces everything as background, at a quarter of its own estimate of the link.
- BUDGET: the gateway measures what arrives on its whole link and grants each machine a byte rate, renewed every 200 ms: the machine with the view gets the rest after 10% for the others. A machine never hands QUIC more than its grant allows.
- STATUS: a machine with nothing in view sends states only, no content, until something of its is viewed.
- RELAY-CLASS: the forwarding relay orders sealed packets by a visible class (in view and live, in view and bulk, background) and holds its own rate just under the bottleneck's. First with the rate told to it; that is an oracle and is labelled so.
- ONE-SCHEDULER: one connection and one scheduler for both machines' content, standing in for a relay that ends connections. The priority experiment already measured this shape; it is the reference, not a new build.
- Each machine's scheduler runs in two settings of how much it hands to QUIC ahead: the current one, and shallow (about 50 ms of data), because the switch result depends on it.

## Measured on the phone, per run
- Live text for the session in view: typical, worst 1 in 100, worst, and time stalled above 250 ms.
- Time from open, return or switch to the first new content of the session in view, and to being current.
- Page waits during the scroll.
- When the background catch-up completes: the price paid for protecting the view.
- Bytes for a session not in view that its machine handed to QUIC after that machine had the new focus. Zero or within the background allowance is a pass.
- Each machine's arrival rate, and the relay's queue depth, to show the mechanism and not only the outcome.

## Comparison
Ten paired runs per cell, same seeds across treatments. A treatment "protects the view" on a link if all hold against ALONE on that link:
- live text at the worst 1 in 100 within 25% or 50 ms, whichever is larger;
- first new content after a switch within one round trip;
- page waits no more than 2 pages in 10 above ALONE.

Verdicts:
- "A focus message is enough" if FOCUS protects the view on both links.
- "A budget from the device is needed and enough" if BUDGET or STATUS does and FOCUS does not.
- "The two ends cannot protect the view" if neither BUDGET nor STATUS does on some link, with shallow queues, and RELAY-CLASS or ONE-SCHEDULER does.

## Predictions
- NONE, L-phone: live text typical about twice ALONE, worst 1 in 100 above 1 s. L-deep: several seconds during each dip.
- FOCUS: better and still not protected. Machine 1's "quarter" is a quarter of its own stale estimate, and its probing still adds queue. Worst 1 in 100 about 1.3 to 1.6 times ALONE on L-phone; fails on L-deep.
- BUDGET: protects live text on L-phone. On L-deep the dips hurt, but they hurt ALONE as well, so it passes relative to ALONE.
- STATUS: equal to ALONE for the view. Its price: a later switch to A is a cold open.
- Switch: with the current hand-ahead, the first content of A is late by the time it takes machine 2's already-sent data to drain: about a quarter of a second on L-phone, seconds on L-deep. With shallow hand-ahead it is within one round trip on L-phone and still late on L-deep because of what is already in the bottleneck queue.
- RELAY-CLASS with the rate told: equal to BUDGET for live text, and better on the switch, because stale packets are moved behind the new view inside the relay.
- Overall: the two ends can protect a steady view with a budget and shallow queues. The switch on a deep queue is where a relay that orders packets could earn its place. I do not expect a relay that ends connections to be needed for this.

## What this test does not cover
A real phone, a network change, a relay that has to estimate the bottleneck's rate itself, more than two machines, and two devices on one machine.
