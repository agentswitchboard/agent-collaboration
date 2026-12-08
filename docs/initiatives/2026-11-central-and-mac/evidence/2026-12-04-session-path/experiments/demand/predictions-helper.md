# Demand fetch-ahead: helper predictions (written before any run, 4 December)

All figures are my inference from arithmetic, not measured. Basis: phone link 256 KiB/s = 262 KB/s,
one-way 150 ms (RTT ~300 ms); nearby pages paced at a quarter of that = 65.5 KB/s; page 50 KB.
At T = 0.5 s the reader consumes 100 KB/s; at T = 0.15 s, 333 KB/s.
Assumed (my choice, see part 1 of the report): nearby fetching starts when the view opens at connect,
so about 3 s (~196 KB, ~3.9 pages) of paced prefetch happens before scrolling begins.

(a) Smallest N with no wait over 100 ms at T = 0.5 on phone: **none of 0, 1, 3, 8, all.**
    Paced supply (65.5 KB/s) is below consumption (100 KB/s); the head start (at most ~3.9 pages)
    drains at ~35 KB/s, so waits begin around page 8 to 11 whatever N >= 3 is. Expect N = 0: 30 of 30
    pages wait ~0.45 to 0.55 s each (half RTT for the request + 0.19 s transfer + half RTT);
    N = 3: ~12 of 30 wait; N = 8 and N = all: ~9 of 30 wait (the window never binds beyond ~4 pages).
    Waits that happen are 0.2 to 0.5 s (promoted remainder + request one-way delay).

(b) Same at T = 0.15 on phone: **none.** Consumption (333 KB/s) exceeds the whole link (262 KB/s).
    Expect 24 to 28 of 30 pages to wait for N >= 1, every page for N = 0.

(c) T = 0.15 on phone is **not sustainable at any N**: even at full link rate 30 pages (1.5 MB) take
    >= 5.7 s against the ideal 4.5 s, and paced prefetch only adds ~65 KB/s. Expect total scroll time
    8 to 11 s (ideal 4.5 s), roughly the same for N = 3, 8 and all, because waits are served as
    requested pages at full rate whatever N is. N = all: no faster than N = 8, and it keeps sending
    after the reader stops: all 60 pages (3.0 MB) cross the link, of which ~1.5 MB is never shown.

(d) Viewed live text worst 1 in 100 on phone during scrolling with paced nearby: **~350 to 450 ms**,
    against BASE ~210 ms. The paced nearby part alone should cost little (priority STATUS: 206 ms),
    but each wait turns the remainder of a page into an unpaced requested page at place 2, which
    fills the bottleneck queue the way unpaced history did in the priority run (SCHED+DG p99 415 ms).
    N = 0 costs live text about the same as N = 3 (it has more requested pages, no nearby).

(e) PUSH against PULL on phone: PULL **waits more, by ~3 to 5 pages of 30 at T = 0.5** and ~1 to 2 at
    T = 0.15. PULL keeps one cursor request outstanding, so each page costs an extra round trip
    (~0.3 s) on top of its paced 0.76 s: effective supply ~46 KB/s against ~65 KB/s for PUSH.
    Median wait among waited pages about the same (both are served as requested pages).

(f) Bytes of F history arriving after a MOVE on phone: **~10 to 30 KB** (N = 8 and N = all alike),
    **0 handed to QUIC after the machine receives the move.** Paced at 65.5 KB/s, the demand message
    takes ~150 ms to reach the machine (~10 KB more handed meanwhile) plus ~150 ms + queue of bytes
    already in flight or inside QUIC (~10 to 20 KB).
