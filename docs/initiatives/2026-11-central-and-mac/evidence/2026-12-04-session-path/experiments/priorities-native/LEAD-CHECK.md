# Lead's check of "are quinn's own priorities enough", 4 Dec 2026 23:03 ET

These runs are timed on a real clock on the spare Mac, so I could not rerun them inside this check. What I did:
- Recomputed from the Sol's per-run data (tables/baseline-phone.summary.json, 12 runs, two per arm): time more than 250 ms behind (medians A 11,337; B 17,680; C 19,744; D 15,629; E 8,558; F 18,157 ms), time for all history (A 22.5 and 24.1 s; B 14.9 and 15.4; D 25.8 and 25.1; E 87.5 and 87.4), most unacknowledged (A 89 and 91 KiB; B 3,518; C 64; D 195; E 83 and 82). All equal the Sol's table. Every run passed its byte check.
- Read the timing receipts: load on the spare Mac was 68 to 110 during the phone series and the 1 ms tickers ran at about 5 ms at the worst 1 in 100, above the 3 ms target. So differences of tens of milliseconds are not usable; the differences I rely on are seconds.
- Reran earlier tonight, on an injected clock, the two source-level behaviours this rests on (quinn's old priority key, quiche's immediate re-rank): see ../quiche/LEAD-CHECK.md.

Arithmetic of mine that explains the slow catch-up of the credit arms (an inference, not a measurement): a window that reopens only when the device reports back can pass at most its size per round trip. On the phone link the round trip is about 300 ms, so 16 KiB allows about 53 KiB/s of a 256 KiB/s link, and 64 KiB about 213 KiB/s. The sweep agrees in direction: growing the per-stream credit from 4 to 64 KiB cut switch-to-current from 13.3 to 2.0 s.

Not checked: the 32 and 64 session runs, the saturation double switch, the sweeps (one seed per cell).
My own prediction (credit per stream gets within 50 ms of the single writer on live text and within one round trip on a focus switch, 60%): right about live text on the good link only; wrong on the phone link (582 ms apart) and wrong about the switch on every link.
