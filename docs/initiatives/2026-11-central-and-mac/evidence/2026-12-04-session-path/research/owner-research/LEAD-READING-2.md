# The owner's second note (quiche, quinn and demand): the Lead's reading (21:29 ET, 4 Dec 2026)

Written before any Sol measured anything for it. The note is quiche-quinn-demand.md beside this file. The owner's words on it: "I think quiche looks better, and I think BBR v2 is interesting, we need to test."

## Its claims I opened at source myself
| Claim | Verdict | Where |
|---|---|---|
| quinn: a waiting stream keeps its old priority until it is next served, then is put back with the new one | Holds | quinn-proto 0.11.19 src/connection/streams/state.rs:613-653 (pop, then push_pending(id, stream.priority)); mod.rs:407-437 |
| quinn with fairness off keeps serving a part-sent stream ahead of a newly waiting higher one | Holds | mod.rs:407-416 (reinsert_pending fills next; pop takes next first), comment at :421-423 |
| quiche: a priority change re-keys the stream at once in the readable, writable and flushable sets | Holds | quiche 0.30.1 at 499e8a28, quiche/src/stream/mod.rs:495-518 |
| tokio-quiche is an official crate with an application trait | Holds | same tree, tokio-quiche 0.23.0, src/quic/connection/mod.rs:786-837 (on_conn_established, should_act, wait_for_data, process_reads; process_writes follows) |
| The priorities Sol's audit of the first note (tables/source-audit.md in sol-priorities) | Read by me; agrees with the three rows above | it also found: quiche refuses a write when the connection's capacity is zero, and that capacity comes from the congestion window and the peer's credit (lib.rs:6136-6209, :9174-9183, not opened by me) |

## What "BBR v2" means in each library (opened by me)
- quiche at 499e8a28 offers three: Reno, Cubic (the default), and "BBRv2 ... from gcongestion". The names bbr and bbr2 both select it. quiche/src/recovery/mod.rs:389-433.
- quinn-proto 0.11.19 offers Cubic, NewReno and Bbr. Its Bbr is headed "Experimental! Use at your own risk" and is modelled on Google's version 1 sender. src/congestion/bbr/mod.rs:18-23.
- So "BBR v2" is a real difference between the two libraries, not a setting we can turn on in quinn.
- Every experiment today ran quinn with its experimental Bbr. None compared congestion controllers.

## What the note did not weigh (seen in the source tonight, not yet tested)
- quiche needs BoringSSL (C and C++, built through boring-sys; about five minutes in the Sol's first build). quinn uses rustls. This matters for building the device side for phones.
- tokio-quiche ships one example, an HTTP/3 server. Our use is raw QUIC with our own streams and datagrams, on both ends, with the device as the connecting side.
- Datagrams: quinn sends them ahead of all streams; quiche alternates datagrams and streams. Neither ranks them.

## Where it meets what we measured
- Its shape (the daemon admits bytes with per-stream credit and a shared budget for background; the library orders what was admitted) is arm E of the priorities experiment, which is built and not yet run.
- In quiche the library refuses writes beyond what the congestion window allows. So "write everything and let priorities sort it" cannot happen there: the application must hold the data and choose what to offer when a stream becomes writable. That is one loop per connection pulling from per-session queues in lane order, which is our measured winner (the single writer) with the library doing the ordering. If this holds, quiche and our scheduler are the same design, and the choice between libraries is about congestion control, build and maturity, not about scheduling.

## What it could change in the design
1. The daemon's send side becomes: a demand table (what each device has in view), an admission loop per connection (credits per stream, a shared budget for background), and the library. No scheduler of ours that picks packets.
2. If the admission loop is written as "pull from queues in lane order when the transport says it can take bytes", it fits both libraries. The library then stays a choice we can reverse. If it is written as independent writers per session, it fits quinn only.
3. The congestion controller becomes a named part of the design, chosen by measurement.

## My predictions (before any run)
1. On our workload the stale priority in quinn costs little once bulk is bounded by credit: the promoted stream's old key is passed within one or two packets because live text is tiny against the link. quinn E and quiche land within noise of each other on the focus switch. 65%.
2. quiche with priority-ordered admission matches the hand-built scheduler on live text at the worst 1 in 100 on the capped links (within 50 ms), with clearly less policy code. 60%.
3. BBR v2 does not rescue the case where another app's traffic fills the link's queue (4 to 6 s behind today): no sender can drain someone else's queue. 80%.
4. BBR v2 cuts the delay our own bulk adds on the phone link, against Cubic, by more than 100 ms at the worst 1 in 100. 55%. Against quinn's experimental Bbr I cannot call it.
5. The 10 s stall after an outage found in quinn (round-trip estimate inflated by a late acknowledgement) does not reproduce in quiche in the same form. 50%: a guess; the estimator rules are the same RFC.
