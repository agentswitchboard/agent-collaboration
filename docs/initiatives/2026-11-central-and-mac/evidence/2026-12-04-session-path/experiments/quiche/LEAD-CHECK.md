# Lead's check of the quiche Sol's protocol probes, 4 Dec 2026 22:09 ET

I ran the Sol's built probe program (code/build/release/raw-quiche-probes, in-memory pair, injected millisecond clock, so the machine's load does not enter) from the quiche crate folder, exit 0, load about 18. Output: lead-rerun-raw-probes.log beside this file. Against the Sol's raw-probes-repeat.log:

- The five protocol lines are identical: the promoted stream fills the first packet with 0 old bytes ahead (with and without a guard stream); an urgent write is refused at zero capacity and goes first once credit returns; with a 12,000 B congestion window and 12,000 B waiting, three inbound packets let quiche accept 48,000 B, all waiting, 0 in flight; datagrams and streams alternate (DSDSDS).
- The twelve outage results agree: quiche Cubic 3,812 / 141 / 3,812 / 9,462 / 918 / 3,812 ms (the Sol's last was 3,792; it reported the range 3,792 to 3,812); quiche BBR v2 220 / 618 / 220 / 344 / 390 / 220 ms. Six lines differ only in the in-flight and waiting byte counters at the moment of return (about 20 B).

What I accept: (1) quiche re-ranks waiting data at once; (2) quiche's refusal of writes is NOT a bound on what waits inside it; (3) the stall after an outage happens in quiche with Cubic too, and did not happen with its BBR v2 in the six schedules tried. Not checked by me: the quinn side of the comparison in this run (the Sol reused earlier receipts), the six-session runs through tokio-quiche, and anything timed on a real clock.

My own prediction 5 (the stall does not reproduce in quiche) was half wrong: it reproduces with Cubic. My inference on the report, that quiche "refuses to hold more than the link can take", was wrong and is corrected.

## The final findings (timed rows), read 4 Dec 2026 23:35 ET

The Sol's final file adds one timed comparison on the spare Mac: phone link, Cubic in both libraries, one shared seed, three complete cells after its timer check passed (tick p99 1.3 ms). I have not rerun it (real clock, shared machine) and one seed cannot be recomputed into anything firmer. I quote it on the report as one seed.
- quiche, everything offered (Q1): switched live p99 748 ms; focus to fresh text 545 ms; original session current 17.3 s; all history 60 s; 696 KB held inside the library.
- quiche, shared budget plus per-stream credit (Q3): 683 ms; 870 ms; 18.5 s; 108 s; 95 KB.
- quinn, our single writer (A): 975 ms; 1,026 ms; 4.1 s; 47 s; 88 KB.
- quiche Q2 and quinn E did not complete (6 of 12 and 11 of 12 bulk records).
The Sol's verdict is unchanged: the strongest version of "quiche is the better carrier" fails; keep both open.
