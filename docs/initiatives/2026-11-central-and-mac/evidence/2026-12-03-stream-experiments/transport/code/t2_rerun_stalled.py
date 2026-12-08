"""Repeat of the capped 1%-loss batch with the same seed as repetition 1 (108), after fixing the logger.
Reason: in repetition 1 of arrangement b the sender's writer task stalled about 160 ms inside the experiment's own
log flush (three frames queued 120 to 160 ms behind an idle writer). That run is kept in out-trial/t2-logger-stall/."""
import run
run.NEXT_PORT[0] = 51200
MIB = 1 << 20
jobs = [("t2", "cap1MiB-loss1-%s" % n, 4, {"mode": m, "live-secs": 20, "max-secs": 400}, run.link(50, 1, 108, MIB, MIB // 4), {"mode": m}, 460)
        for n, m in (("a", "t2a"), ("b", "t2b"), ("c", "t2c"))]
run.batch(jobs, 3)
