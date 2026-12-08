"""One more uncapped 0%-loss repetition per T2 arrangement, run alone.
Reason: repetition 2 of this condition overlapped with a 30-process T4b batch (load average 19 to 23)."""
import run
run.NEXT_PORT[0] = 50600
jobs = [("t2", "nocap-loss0-%s" % n, 3, {"mode": m, "live-secs": 20, "max-secs": 400}, run.link(50, 0, 300), {"mode": m}, 200)
        for n, m in (("a", "t2a"), ("b", "t2b"), ("c", "t2c"))]
run.batch(jobs, 1)
