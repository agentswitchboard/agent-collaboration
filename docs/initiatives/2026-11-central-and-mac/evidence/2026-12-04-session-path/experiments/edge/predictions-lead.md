# Lead's predictions for the live-edge and window experiments (written 4 December, about 17:50 ET, before any run)

## A. Live text as a difference from what the receiver confirmed (ACKDIFF) against the fixed 128-byte repeat (R128)

Reasoning: text is produced at about 1.7 KB/s. A confirmation takes a round trip to reach the sender, so each ACKDIFF datagram carries about one round trip of text: about 510 bytes on the phone link and about 1 KB on the bad link. It is in effect a repeat whose length follows the link.

1. Phone, steady: typical the same for both (175 to 180 ms). Worst 1 in 100: R128 about 208, ACKDIFF 200 to 205. The maximum is where ACKDIFF is clearly lower.
2. Bad link (600 ms, 10% loss), steady: R128 worst 1 in 100 at 600 to 900 ms; ACKDIFF 350 to 400 ms.
3. Datagram bytes: about the same on phone (roughly 21 to 26 KB/s each); ACKDIFF about 50 KB/s on the bad link, which is 40% of that link.
4. After a 2 s outage on phone: no real difference. The gap (about 3.4 KB) is longer than one datagram, and ACKDIFF repeats the same oldest 1,150 bytes until a confirmation returns, so the ordered stream wins the race. Both return to live in 0.6 to 1.0 s. After 10 s: both 0.9 to 1.5 s.
5. ACKDIFF-NEW is no better than ACKDIFF, because text with a hole cannot be shown.
6. A 20 KB burst is carried by the stream in every variant: complete in 0.4 to 0.6 s on phone.
7. ACKDIFF-50 is within 10 ms of ACKDIFF at the worst 1 in 100.

If 4 is right, the gain from "difference from confirmed" is in the steady tail on lossy links, and an outage still needs the ordered stream to be fast.

## B. The window in view decides the order (WINDOW)

1. Phone, T 0.5: WINDOW waits on 0 or 1 pages of 30, scroll time about 15.1 s, the same as UNPACED.
2. Return to live after jumping back, phone: WINDOW 0.4 to 0.7 s (the demand message has to cross, then the first datagram comes back); UNPACED and PACED under 0.3 s.
3. The held live text at the jump back is less than one second of production behind under WINDOW, because a quarter of the link is far more than 1.7 KB/s.
4. Bad link, T 0.5: WINDOW waits on about 10 of 30 pages; UNPACED on more, because live-text datagrams take a sixth of that link.
5. Live text in the 10 s after the return is the same as with no scrolling in all three arrangements.

What would make WINDOW not worth it: if UNPACED's cost to live text only matters while the reader cannot see it anyway, WINDOW and UNPACED feel the same and WINDOW only adds a slower return to live.
