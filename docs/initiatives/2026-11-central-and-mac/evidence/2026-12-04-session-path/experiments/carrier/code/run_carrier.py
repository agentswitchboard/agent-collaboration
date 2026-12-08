#!/usr/bin/env python3
"""Carrier comparison orchestrator. One run = relay + machine (xsend) + gateway (xrecv).
Usage: python3 run_carrier.py <series> [--seeds 0-9] [--conc 10] [--port-base 43000] [--links phone,clean,deep]
                              [--cells fg,six,outage] [--arms r,r-new,d,d-new,r-ordered,d-hist]
Raw logs per run under $EXP_OUT/<series>/<link>/<cell>/<arm>/seed<k>/: send.jsonl recv.jsonl relay.json meta.json stderr.txt"""
import atexit, json, os, signal, subprocess, sys, threading, time
from concurrent.futures import ThreadPoolExecutor

BIN = "/private/tmp/claude-501/research-2026-12-04/exp-carrier/target/release/exp-carrier"
OUT = os.environ.get("EXP_OUT", "/private/tmp/claude-501/research-2026-12-04/exp-carrier/out")
PROCS = []
LOCK = threading.Lock()
NEXT = [52000]
atexit.register(lambda: [p.kill() for p in PROCS if p.poll() is None])

LINKS = {
    # the edge experiment's phone link, unchanged
    "phone": {"delay-ms": 150, "jitter-ms": 30, "burst-loss-pct": 5, "burst-min": 3, "burst-max": 8, "burst-gap-ms": 100,
              "rate-bps": 262144, "queue-bytes": 65536},
    "clean": {"delay-ms": 25},
    # 20 ms each way, no loss, one FIFO capped at 2 MiB, 2,560 KiB/s falling to 256 KiB/s over 7.0-7.5 s, held to 18.0 s
    "deep": {"delay-ms": 20, "rate-bps": 2621440, "rate-sched": "deep", "queue-bytes": 2097152},
}
LINK_IDX = {"clean": 1, "phone": 2, "deep": 3}


def cell_spec(cell, link):
    """-> (sender extra, relay extra, receiver extra, outage ms)"""
    dur = 28000 if link == "deep" else 24000
    if cell == "fg":
        return {"work": "fg"}, {}, {"work": "fg", "dur-ms": dur}, 0
    if cell == "six":
        return {"work": "six"}, {}, {"work": "six", "dur-ms": dur}, 0
    if cell == "outage":
        return {"work": "six"}, {}, {"work": "six", "dur-ms": dur, "outage-at-ms": 8000, "outage-ms": 5000, "focus-at-ms": 10500}, 5000
    if cell == "fg-outage":
        return {"work": "fg"}, {}, {"work": "fg", "dur-ms": dur, "outage-at-ms": 8000, "outage-ms": 5000, "focus-at-ms": 10500}, 5000
    if cell == "lossmark":
        return {"work": "fg", "lossmark": "firstlast"}, {}, {"work": "fg", "dur-ms": dur}, 0
    if cell == "deep-x":
        # Lead's added cell: an unresponsive bulk flow at 384 KiB/s through the same FIFO from 5 s to 20 s
        return {"work": "fg"}, {"xflood": "5000,20000,393216"}, {"work": "fg", "dur-ms": dur}, 0
    if cell == "revack":
        return {"work": "fg"}, {"rev-extra-ms": 150}, {"work": "fg", "dur-ms": dur}, 0
    raise SystemExit("unknown cell " + cell)


def _free(port):
    import socket
    for kind in (socket.SOCK_DGRAM,):
        s = socket.socket(socket.AF_INET, kind)
        try: s.bind(("127.0.0.1", port))
        except OSError: return False
        finally: s.close()
    return True


def ports():
    """Three consecutive free UDP ports (other experiments share this machine: skip any port in use)."""
    with LOCK:
        while True:
            p = NEXT[0]; NEXT[0] += 3
            if NEXT[0] > 64000: NEXT[0] = 52000
            if all(_free(x) for x in (p, p + 1, p + 2)):
                return p, p + 1, p + 2


def fl(d):
    o = []
    for k, v in d.items(): o += ["--" + k, str(v)]
    return o


def one(series, link, cell, arm, seed, timeout=150):
    sp, rp, cp = ports()
    d = os.path.join(OUT, series, link, cell, arm, "seed%d" % seed)
    os.makedirs(d, exist_ok=True)
    cert = os.path.join(d, "cert.der"); trig = os.path.join(d, "outage.trigger")
    for f in (cert, trig):
        if os.path.exists(f): os.remove(f)
    sx, rlx, rx, outage = cell_spec(cell, link)
    send = dict({"arm": arm, "cc": "bbr"}, **sx)
    if arm in ("d", "d-new"):
        send["dg-send-buf"] = 2048
    relay = dict(LINKS[link], seed=7000 + 10 * seed + LINK_IDX[link], **rlx)
    recv = dict({"arm": arm, "cc": "bbr", "max-uni": 48, "send-window": 2048}, **rx)
    s_cmd = [BIN, "xsend", "--listen", "127.0.0.1:%d" % sp, "--cert", cert, "--out", os.path.join(d, "send.jsonl"),
             "--relay-ctl", "127.0.0.1:%d" % cp] + fl(send)
    r_cmd = [BIN, "relay", "--listen", "127.0.0.1:%d" % rp, "--upstream", "127.0.0.1:%d" % sp, "--out", os.path.join(d, "relay.json"),
             "--ctl-listen", "127.0.0.1:%d" % cp] + fl(relay)
    c_cmd = [BIN, "xrecv", "--connect", "127.0.0.1:%d" % rp, "--cert", cert, "--out", os.path.join(d, "recv.jsonl")] + fl(recv)
    if outage:
        r_cmd += ["--blackout-trigger", trig, "--blackout-ms", str(outage)]
        c_cmd += ["--trigger", trig]
    meta = {"series": series, "link": link, "cell": cell, "arm": arm, "seed": seed, "start": time.time(), "load_before": os.getloadavg(),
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


def seeds(spec):
    out = []
    for part in spec.split(","):
        if "-" in part:
            a, b = part.split("-"); out += list(range(int(a), int(b) + 1))
        else:
            out.append(int(part))
    return out


def main():
    series = sys.argv[1]
    o = dict(zip(sys.argv[2::2], sys.argv[3::2]))
    conc = int(o.get("--conc", 10)); NEXT[0] = int(o.get("--port-base", 52000))
    links = o.get("--links", "phone,clean,deep").split(",")
    cells = o.get("--cells", "fg,six,outage").split(",")
    arms = o.get("--arms", "r,r-new,d,d-new,r-ordered,d-hist").split(",")
    jobs = []
    for seed in seeds(o.get("--seeds", "0-9")):
        for link in links:
            for cell in cells:
                order = arms if seed % 2 == 0 else list(reversed(arms))  # alternate run order across seed pairs
                for arm in order:
                    jobs.append((series, link, cell, arm, seed))
    t0 = time.time()
    print("series %s: %d runs, conc %d, load %s" % (series, len(jobs), conc, os.getloadavg()), flush=True)
    done = [0]
    def run(j):
        one(*j)
        with LOCK:
            done[0] += 1
            if done[0] % 20 == 0 or done[0] == len(jobs):
                print("  %d/%d runs, %.0fs, load %.1f" % (done[0], len(jobs), time.time() - t0, os.getloadavg()[0]), flush=True)
    with ThreadPoolExecutor(max_workers=conc) as ex:
        list(ex.map(run, jobs))
    print("series %s done in %.0fs, load %s" % (series, time.time() - t0, os.getloadavg()), flush=True)


if __name__ == "__main__":
    main()
