# Priority on reconnect: plan, choices and predictions (written 2026-12-04 09:45, before any measured run)

## Choices made before running
- One QUIC connection (quinn 0.11.12). Sender = QUIC server (session machine). Six sessions: F (index 0, in view), B1..B5 (1..5).
  Live text: F 363 pieces/s x 5 B; B1..B3 47/s x 23 B; B4, B5 silent. Live text is a per-session numbered-filler text on one ordered uni stream per session.
- Reconnect: live text runs on all sessions from connect (about 3 s of warm-up) until the relay blackout starts (4 s after the relay's first packet),
  the link is black for 5 s, and the sender hands catch-up, history and resumed live text to the transport at the instant the link returns (T_r).
  The sender knows T_r from the relay's first-packet file (an oracle; a real sender would learn it from a resume request, at least half a round trip later).
  Live production pauses during the blackout (what would have been produced is inside the 100 KB catch-up). Packets in flight at the blackout start are lost,
  so the connection carries its real PTO back-off and loss state across the outage, the same for every treatment.
- Cold start: new connection, nothing sent before; T_r = the moment the sender has the connection and the control hello.
- Catch-up 100,000 B per session, history 500,000 B per session, each on its own uni stream; content is numbered filler checked byte by byte.
- "Current": a session is current at the first moment t at or after its catch-up has fully arrived at which no live piece is more than 250 ms late
  (no piece produced before t-250 ms is still missing). Silent sessions: current = catch-up arrived.
- F live delay: pieces produced in [T_r, T_r+20 s], from hand-to-transport (sender log) to the receiver's shown prefix covering the piece (stream or datagram), one machine clock.
  Stalled time = union of [produced+250 ms, shown) over those pieces.
- EQUAL: all streams priority 0, send_fairness default (round-robin), every bulk stream written in full at T_r (quinn send_window default 10 MB, so all of it sits in quinn).
- PRIO: same, plus set_priority: F live and F catch-up 2; background catch-up 1; background live 1 (the brief does not rank it; I put it with background catch-up); every history 0.
- SCHED: one application scheduler task is the only writer. Classes: 1 F live then F catch-up; 2 background live (and status records); 3 background catch-up, B1..B5 one at a time;
  4 F history paced (token bucket at a quarter of R, depth max(2,400 B, 10 ms)); 5 background history. quinn priorities all 0.
  "Nothing waiting" is judged at the application: a class waits while it has bytes not yet handed to quinn (a paced class with no tokens counts as not waiting).
  To make "handed to quinn" mean "about to be sent", the scheduler keeps quinn's buffer shallow with Connection::set_send_window:
  W = max(48 KB, k x R x min_rtt) + 16 KB, k = 1 where the link cap is known (R = cap), k = 2 where R is measured (L-good, no cap).
  Classes 3..5 may only fill to W - 8 KB, so live writes always have room. A low-class write is cancelled (quinn's write is cancel-safe, send_stream.rs:58)
  as soon as anything new arrives for the scheduler.
  R: the cap where there is one (told to the sender); otherwise the measured delivery rate, reported by the receiver every 50 ms (bytes received), max of 200 ms rates over 1 s.
- SCHED+DG: as SCHED, plus F live as datagrams on a 20 ms wall-clock tick, [session][u64 start][last 128 bytes], repeated 30 ms and 100 ms after the last one when no new text (DG+R); the stream stays as fallback.
- STATUS: SCHED+DG, but background sessions send nothing but a 100-byte status record per second per active session (B1..B3) on one shared ordered stream (class 2).
  At T_r+10 s the view moves to B1: B1's catch-up (100 KB) and its whole held live text go out as class 1; B1's history becomes class 4; F becomes background (status only).
- SWITCH (on SCHED+DG): at T_r+3 s the view moves F -> B3. Re-rank at once: B3 live and catch-up class 1, B3 history class 4, F live class 2, F history class 5, datagrams follow B3.
  Mid-write lower stream: LEAVE (bytes already in quinn go out; the rest stays queued in its class) and RESET (the partly written background catch-up stream is reset and re-sent
  in full on a new stream later). Deprioritise is not run separately: quinn applies a new priority only after the stream's pending data is sent (send_stream.rs:213-220), and
  SCHED keeps at most about 16 KB unsent in quinn, so deprioritise ~= leave (INFERRED).
- Links: L-good RTT 50, 1% random loss both directions, no cap. L-cap RTT 50, cap 1 MiB/s, queue 262,144 B (250 ms), no random loss. L-phone RTT 300 +-30 ms jitter,
  bursty loss ~5% in runs 3..8 with burst-gap 100 ms (phone2), cap 256 KiB/s, queue 65,536 B. Same relay seed for every treatment within a repeat.
- BBR on both ends for every cell; Cubic for EQUAL, SCHED, SCHED+DG and STATUS on L-phone only (the "best treatment" is picked from those afterwards and the choice stated).
- Repeats: 5 per cell, every treatment of a link launched together in one group (control interleaved), groups round-robin over links. Load average at start and end of each run.

## Predictions from the brief
1. On L-good and L-cap, EQUAL makes F current later than SCHED by at least the time to send the five background catch-ups (several hundred ms on L-cap).
2. PRIO alone gets most of SCHED's benefit for F's catch-up when the congestion window is the limit (L-phone), and little when the link cap is the limit (L-cap).
3. On L-phone under BBR, SCHED+DG keeps F's live text within 100 ms of its no-contention figure (about 175 ms typical, 204 ms p99) while the background catches up.
4. STATUS makes F current no sooner than SCHED+DG, but cuts total bytes after a reconnect by more than three quarters; switching to B1 then costs about one catch-up
   (two to four round trips for 100 KB on the good links).
5. In SWITCH, re-ranking without resetting the in-flight background stream delays the newly viewed session by less than 200 ms on L-good and by more than a second on L-phone.
6. Under Cubic on L-phone, no treatment keeps F's live-text 99th percentile under one second.

## My own predictions
7. PRIO makes F current about as early as SCHED on all three links (at T_r nothing of the new data is in the network yet, and quinn fills each packet from the highest
   priority first), so prediction 2's "little on L-cap" fails; PRIO's cost shows instead in F's live text, which waits behind a bottleneck queue full of history on L-cap and L-phone.
8. EQUAL on L-cap: F current after about 1.2 MB has crossed (round robin over 12 bulk streams), about 1.2 s; SCHED about 0.15 s.
9. On L-good every treatment makes F current within 0.5 s (no bottleneck), and differences are inside the spread.
10. SCHED's F live delay on L-cap and L-phone rises while background catch-up and background history run unpaced (they are written as fast as the window allows), so
    SCHED's F live p99 exceeds its no-contention figure by more than 100 ms on L-phone; SCHED+DG trims the loss tail but not that queueing.
11. SWITCH: LEAVE and RESET differ by less than the spread on every link, because SCHED keeps at most ~16 KB unsent in quinn.
