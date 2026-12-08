# Lead check: transport Sol round 7 (swap QUIC for TCP under a live session, and back)

Written 2026-12-05 01:07 EST by the Lead. The Sol's report is [FINDINGS.md](FINDINGS.md), its tables [tables/RECOMPUTED.md](tables/RECOMPUTED.md); code, binaries and the 640 raw rows stay in `tmp/2026-12-04-experiments/sol-transport/round7/`.

## What I did myself

1. Ran eight cells with `runbin/swap-verified cell <case> <link> 1` (all exit 0): UDP silent mid-page on both links (fresh view at 5.235 s capped, 6.510 s phone for this seed; the page resumed at 20,480 and 32,768 bytes with nothing sent again); a late reply from the old QUIC connection (fresh at 6.290 s, the late reply refused, one effect); an interrupt sent and unanswered at the cut (one effect, the original answer returned on TCP); move back to QUIC when UDP returns; TCP answering with the wrong identity (no view, no effect, nothing sent to it); both silent (no view); the forced cut during the move back.
2. Recomputed the headline medians from the 640 raw rows (16 seeds per cell, lower median): fresh view after a silent UDP cut 5,235 ms capped and 6,405 ms phone with the 5 s trigger; 230 and 1,270 ms when the TCP attempt starts at once; the same with an unanswered interrupt (5,240 / 6,410) and a late old reply (5,235 / 6,265). Equal to the Sol's.
3. From the same rows: every action had exactly one effect (two where the case issues a second interrupt); zero staged bytes sent again in every row; all 32 late old replies refused; no view and no effect in all 32 wrong-identity rows and all 32 both-silent rows.

## Not rerun or not checked

The four removed-guard controls, the nine tests, the "slow link" trigger comparison (1 s, 2.5 s, 5 s), the flap cases, the after-return timing of TCP against QUIC, and the byte costs.

One counter I did not resolve: `wrong_slot_received` is 1 in three rows (two return-move phone runs and one slow phone run). It counts an action that reached the Router on a connection that was no longer the current one; the effect counts in those rows are still right.

## What it means

- A session that is live on QUIC can move to TCP and keep its place, its part-fetched page, and the truth about an action. This is now run, on real QUIC (quinn) and the Mac's own TCP with TLS, with the far side still a test fixture.
- The wait is the detection time. With the 5 s "no response" rule the person waits about 5 to 6.5 s; the TCP connection itself adds 0.2 to 1.3 s.
- Two faults were found and fixed on the way: the old QUIC connection held nearly the whole 64 KiB budget and starved the new TCP one until room was set aside for the handover; and a page that kept arriving on the old connection after the new one was requested had to be re-described at activation or 32 KiB was sent twice.
- Moving back to QUIC when UDP returns bought nothing measurable in these cells and has a failure of its own: a cut between the machine accepting the move and the device hearing of it left the session stopped although TCP still worked. No recovery for that was built.
