#!/usr/bin/env python3
"""Demand fetch-ahead orchestrator.
Usage: python3 run_demand.py <series> [--reps 5] [--conc 10] [--port-base 40000] [--links phone,cap,good] [--cells CELL,CELL|all] [--rep-offset 0]
One run = relay + sender (dsend) + receiver (drecv). Raw logs per run: send.jsonl recv.jsonl reader.jsonl relay.json meta.json.
Cells are named <variant>-N<n>-T<ms>[-...]; see cells() below."""
import atexit, json, os, signal, subprocess, sys, threading, time
from concurrent.futures import ThreadPoolExecutor

BIN = "/private/tmp/claude-501/research-2026-12-04/exp-demand/target/release/exp-demand"
OUT = os.environ.get("EXP_OUT", "/private/tmp/claude-501/research-2026-12-04/exp-demand/out")
PROCS = []
LOCK = threading.Lock()
NEXT = [40000]
atexit.register(lambda: [p.kill() for p in PROCS if p.poll() is None])

# identical to the priority experiment
LINKS = {
    "good": ({"delay-ms": 25, "loss-pct": 1}, 0),
    "cap": ({"delay-ms": 25, "rate-bps": 1048576, "queue-bytes": 262144}, 1048576),
    "phone": ({"delay-ms": 150, "jitter-ms": 30, "burst-loss-pct": 5, "burst-min": 3, "burst-max": 8, "burst-gap-ms": 100,
               "rate-bps": 262144, "queue-bytes": 65536}, 262144),
}


def cells(link):
    """name -> (sender extra, receiver extra)"""
    c = {}
    for n in ["0", "1", "3", "8", "all"]:
        for t in [500, 150]:
            c["GRID-N%s-T%d" % (n, t)] = ({}, {"scenario": "scroll", "n": n, "t-ms": t})
    if link in ("phone", "cap"):
        for t in [500, 150]:
            c["UNPACED-N3-T%d" % t] = ({"paced": 0}, {"scenario": "scroll", "n": 3, "t-ms": t})
            c["PULL-N3-T%d" % t] = ({"mode": "pull"}, {"scenario": "scroll", "n": 3, "t-ms": t, "mode": "pull"})
            c["ALL3-Nall-T%d" % t] = ({}, {"scenario": "scroll", "n": "all", "t-ms": t, "demand-start": "scroll"})
        for pb in [20000, 100000]:
            c["SIZE%dK-N3-T500" % (pb // 1000)] = ({"page-bytes": pb}, {"scenario": "scroll", "n": 3, "t-ms": 500, "page-bytes": pb})
        for n in ["1", "3", "8", "all"]:
            c["STOP-N%s-T500" % n] = ({}, {"scenario": "scroll", "n": n, "t-ms": 500, "read-pages": 5})
        for n in ["8", "all"]:
            c["MOVE-N%s-T150" % n] = ({}, {"scenario": "move", "n": n, "t-ms": 150, "move-at-page": 6})
        c["HOME"] = ({}, {"scenario": "home"})
    if link == "phone":
        c["OUTAGE-N3-T500"] = ({}, {"scenario": "outage", "n": 3, "t-ms": 500, "outage-at-page": 10})
    c["BASE"] = ({}, {"scenario": "base"})
    return c


def ports():
    with LOCK:
        p = NEXT[0]; NEXT[0] += 2
        if NEXT[0] > 60000: NEXT[0] = 40000
        return p, p + 1


def fl(d):
    o = []
    for k, v in d.items(): o += ["--" + k, str(v)]
    return o


def trio(series, link, cell, rep, send, relay, recv, timeout):
    sp, rp = ports()
    d = os.path.join(OUT, series, link, cell, "run%d" % rep)
    os.makedirs(d, exist_ok=True)
    cert = os.path.join(d, "cert.der"); trig = os.path.join(d, "outage.trigger")
    for f in (cert, trig):
        if os.path.exists(f): os.remove(f)
    s_cmd = [BIN, "dsend", "--listen", "127.0.0.1:%d" % sp, "--cert", cert, "--out", os.path.join(d, "send.jsonl")] + fl(send)
    r_cmd = [BIN, "relay", "--listen", "127.0.0.1:%d" % rp, "--upstream", "127.0.0.1:%d" % sp, "--out", os.path.join(d, "relay.json")] + fl(relay)
    c_cmd = [BIN, "drecv", "--connect", "127.0.0.1:%d" % rp, "--cert", cert, "--out", os.path.join(d, "recv.jsonl"),
             "--reader-out", os.path.join(d, "reader.jsonl")] + fl(recv)
    if recv.get("scenario") == "outage":
        r_cmd += ["--blackout-trigger", trig, "--blackout-ms", "5000"]
        c_cmd += ["--trigger", trig]
    meta = {"series": series, "link": link, "cell": cell, "rep": rep, "start": time.time(), "load_before": os.getloadavg(),
            "send_cmd": s_cmd, "relay_cmd": r_cmd, "recv_cmd": c_cmd}
    err = open(os.path.join(d, "stderr.txt"), "w")
    ps = subprocess.Popen(s_cmd, stderr=err); pr = subprocess.Popen(r_cmd, stderr=err); pc = subprocess.Popen(c_cmd, stderr=err)
    with LOCK: PROCS.extend([ps, pr, pc])
    to = False
    try: pc.wait(timeout=timeout)
    except subprocess.TimeoutExpired:
        to = True; pc.send_signal(signal.SIGTERM)
    try: ps.wait(timeout=10)
    except subprocess.TimeoutExpired: pass
    for p in (ps, pr, pc):
        if p.poll() is None: p.send_signal(signal.SIGTERM)
    for p in (ps, pr, pc):
        try: p.wait(timeout=5)
        except subprocess.TimeoutExpired: p.kill(); p.wait()
    with LOCK:
        for p in (ps, pr, pc):
            if p in PROCS: PROCS.remove(p)
    meta.update({"end": time.time(), "load_after": os.getloadavg(), "timed_out": to})
    json.dump(meta, open(os.path.join(d, "meta.json"), "w"), indent=1)


def main():
    series = sys.argv[1]
    o = dict(zip(sys.argv[2::2], sys.argv[3::2]))
    reps = int(o.get("--reps", 5)); conc = int(o.get("--conc", 10)); NEXT[0] = int(o.get("--port-base", 40000))
    roff = int(o.get("--rep-offset", 0))
    links = o.get("--links", "phone,cap,good").split(",")
    want = o.get("--cells", "all")
    jobs = []
    for li, link in enumerate(links):
        for rep in range(roff, roff + reps):
            relay, cap = LINKS[link]
            relay = dict(relay, seed=3000 + 10 * rep + ["good", "cap", "phone"].index(link))
            for name, (sx, rx) in cells(link).items():
                if want != "all" and not any(name == w or (w.endswith("*") and name.startswith(w[:-1])) for w in want.split(",")):
                    continue
                send = dict({"cc": "bbr", "cap-bps": cap, "max-uni": 1000}, **sx)
                recv = dict({"cc": "bbr", "max-uni": 1000}, **rx)
                jobs.append((series, link, name, rep, send, relay, recv, 180))
    t0 = time.time()
    print("series %s: %d runs, conc %d, load %s" % (series, len(jobs), conc, os.getloadavg()), flush=True)
    done = [0]
    def one(j):
        trio(*j)
        with LOCK:
            done[0] += 1
            if done[0] % 10 == 0 or done[0] == len(jobs):
                print("  %d/%d runs, %.0fs, load %.1f" % (done[0], len(jobs), time.time() - t0, os.getloadavg()[0]), flush=True)
    with ThreadPoolExecutor(max_workers=conc) as ex:
        list(ex.map(one, jobs))
    print("series %s done in %.0fs" % (series, time.time() - t0), flush=True)


if __name__ == "__main__":
    main()
