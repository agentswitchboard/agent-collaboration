# Lead's predictions for the fetch-ahead experiment (written 4 Dec, about 17:10 ET, before any run)

Setup as commissioned: one scheduler on the machine, viewed session live text first, a page the reader is waiting on second, other sessions' status third, the next N pages fourth, paced at a quarter of the link rate. Page 50 KB. Reader consumes a page every T seconds.

Arithmetic the predictions rest on (phone-grade link, 256 KiB/s, about 262 KB/s): a quarter is about 65 KB/s, which is 1.3 pages a second. A reader at T = 0.5 s consumes 2 pages a second; at T = 0.15 s, 6.7 pages a second, which is 333 KB/s and more than the whole link.

1. Phone, T = 0.5 s: no N short of "all" avoids waits, and "all" does not either, because paced refill (1.3 pages/s) is slower than the reader (2 pages/s). With N pages of head start the reader catches up after about N / 0.7 seconds: N = 3 near page 9, N = 8 near page 23. Each wait after that is about one unpaced page: 0.3 to 0.6 s.
2. Phone, T = 0.15 s: not sustainable at any N. After the head start, most pages wait. Total time for 30 pages is set by the link, about 6 to 8 s, against the ideal 4.5 s.
3. Capped link (1 MiB/s, quarter = 262 KB/s = 5.2 pages/s): T = 0.5 s has no waits from N = 1. T = 0.15 s falls behind slowly at a quarter pace (5.2 against 6.7 pages/s); N = 8 covers 30 pages, N = 1 and 3 do not.
4. Good link: no waits over 100 ms from N = 1 at both speeds.
5. Viewed live text on phone while nearby pages are paced: typical 180 to 200 ms, worst 1 in 100 at 350 to 450 ms (BASE about 177 and 206). While a waited-on page crosses unpaced, worse than that for its duration.
6. UNPACED at N = 3 on phone removes most waits at T = 0.5 s and costs live text a worst 1 in 100 above 600 ms.
7. PUSH against PULL on phone: PULL waits on one or two more pages out of 30; the size of a wait differs by less than 100 ms.
8. MOVE on phone: no history for the old session is handed to QUIC after the move arrives; up to about 95 KB (what QUIC already held) still arrives. The new session's newest page is complete within 1 s.
9. STOP after 5 pages: bytes never shown are about N pages (N × 50 KB) for N = 1, 3, 8, and nearly the whole session for "all".

What these predictions would mean if right: a fixed quarter pace is the wrong rule for nearby pages while the reader is moving toward them; demand has to carry how fast the reader is going, and nearby pages have to be paced to that, not to a fixed share.
