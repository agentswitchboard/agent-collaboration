# Lead's check of "three ways to hold history back", 4 Dec 2026 22:47 ET

Injected clock, both libraries in one process. I ran the Sol's signed binary (bin/holdback-resume) myself.

Probes, identical to the Sol's logs in every digit that matters:
- Four unread 16 KiB history streams against a 64 KiB connection window: live and control writes both refused in quinn and in quiche; quinn reopens after 8 KiB is read, quiche after 32 KiB + 1 B; with 128 KiB of connection room both admit at once.
- One 16 KiB history stream: the next history byte is refused until the device reads (quinn after 2 KiB, quiche after 8 KiB + 1 B).

Phone link, seed 29, 100 B every 25 ms, each library's BBR. Live typical / worst 1 in 100 in ms, history in s, most history admitted and not yet applied:

| Policy | quinn, mine | quinn, the Sol's | quiche, mine | quiche, the Sol's |
|---|---|---|---|---|
| Nothing held back | 1,068 / 2,217 · 16.84 · 3,562 KiB | the same | 817 / 3,307 · 25.96 · 719 KiB | 832 / 3,294 · 24.91 |
| Measured rate (750 ms, 65%) | 1,240 / 4,054 · 18.86 · 1,984 KiB | the same | not rerun | 6,960 / 45,317 · unfinished |
| Applied position, 64 KiB shared | 172 / 982 · 34.29 · 64 KiB | the same | 206 / 736 · 37.21 · 64 KiB | 187 / 929 · 34.63 |
| QUIC flow control, parallel streams, 64 KiB | 217 / 1,520 · 27.17 · 384 KiB | the same | not rerun | 231 / 855 · 43.92 |
| QUIC flow control, one history lane, 64 KiB | 182 / 867 · 29.69 · 64 KiB | the same | 203 / 833 · 47.41 · 64 KiB | 214 / 804 · 44.33 |

quinn reproduces exactly. quiche differs by run even on the same seed, as the Sol reported (its worse-phone repeats ranged 2.2 to 16.6 s); my quiche numbers are a third sample, and they order the policies the same way.
Not rerun by me: Cubic tables, the worse-phone link, the break cases (rate drop, outage, apply pause, focus move, 32 sessions, lost report), the sweeps of each knob.
What I accept: the applied-position window is the one that holds live text and bounds what is outstanding in both libraries; the measured-rate cap is the worst; QUIC's own flow control works for one history lane on ordinary links and can refuse live text and control when several history streams share the connection's window.
My own guess to the owner (way 3 simplest, way 2 the fallback) was wrong about which to pick.

## Round 2 (pages on demand as the bound), checked 4 Dec 2026 22:58 ET

Reran four cold jump-to-first cells on the phone link with the Sol's signed binary (bin/page-demand-long ... primary), three pages in flight, background off, seed 29. Live typical / worst 1 in 100 in ms, time until the whole older history is on the device, most admitted and not yet staged:

| | Count only, mine | the Sol's | Shared 64 KiB window, mine | the Sol's |
|---|---|---|---|---|
| quinn BBR | 800 / 2,457 · 18.1 s · 1,166 KiB | identical | 175 / 883 · 34.7 s · 64 KiB | identical |
| quiche BBR v2 | 723 / 4,842 · 28.3 s · 529 KiB | 657 / 4,401 · 28.2 s · 485 KiB | 211 / 1,027 · 39.0 s · 64 KiB | 219 / 796 · 39.9 s · 64 KiB |

Not rerun by me: the reading, held-key and fling cells; End and focus changes; fan-out to 32 sessions; heavy pages on the worse link; the rate drop and outage mid-page; the resume probe; the wire-unit sweep.
What I accept: a count of pages in flight does not bound bytes (one 200-message request admitted several hundred KiB); the shared byte window does, and holds live text under a second on this link in both libraries at the cost of roughly doubling the time to fill.
