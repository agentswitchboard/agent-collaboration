# Lead's check of the live-edge results (18:57 ET, 4 December 2026)

Recomputed by my own script from the raw send.jsonl, recv.jsonl and reader.jsonl files, not from the helper's analyzer.

- Per-byte lateness, bytes produced from 1 s after the sender started, median of five runs (typical / worst 1 in 100): phone R128 176 / 207, ACKDIFF 177 / 207, STREAM 322 / 807; bad R128 355 / 1147, ACKDIFF 706 / 1193, ACKDIFF-NEW 364 / 414, STREAM 995 / 2204; cap R128 25 / 35, STREAM 25 / 41. These match the helper's table within a few milliseconds except bad ACKDIFF at the worst 1 in 100 (mine 1193, range 1002 to 2829; the helper's 1024). My window has no upper bound, the helper's stops at the end of production; I did not chase the difference further. It does not change the reading.
- My first attempt gave negative lateness: I had read the prefix event's field as a count when it is the new prefix. Fixed after reading the analyzer's header.
- Pages waiting over 100 ms and scroll times for all twelve phone and bad cells of experiment B: identical to the helper's table.
- cap link, 10 s outage, time from the link's return to the first advance of the prefix: ACKDIFF 10,094, 9,944, 10,020, 10,140, 10,028 ms; R128 78, 93, 81, 80, 79 ms. Matches.
- Not checked by me: the bounded-queue addition's numbers, the BURSTY cells, the byte accounting, the quinn source lines, and the helper's explanation of the 10 s stall.

## My predictions against the results (predictions-lead.md, written before the run)
- Held: no gain from confirmed differences on the phone link; no real difference after a 2 s outage; bursts carried by the stream; WINDOW gives the same page waits as UNPACED on the phone link at the slower pace, takes 0.4 to 0.7 s to return to live, and is under one second behind at the jump.
- Failed: I predicted ACKDIFF at 350 to 400 ms worst 1 in 100 on the bad link; it was 1,024 with a typical of 706, twice the fixed repeat. I predicted the alternating form would be no better; it was the best on the bad link. I predicted both forms would recover from a 10 s outage in 0.9 to 1.5 s; the confirmed forms took 2.9 s or stalled for 10 s. I predicted about equal datagram bytes on the phone link; ACKDIFF sent more than four times as much. I predicted UNPACED would wait on more pages than WINDOW on the bad link; they were the same.
- The last line of my predictions said what would make WINDOW not worth it. That is what happened.
