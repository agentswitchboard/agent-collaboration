#!/usr/bin/env python3
"""Edge experiments orchestrator (A: live text as a difference from the confirmed prefix; B: the window in view).
Usage: python3 run_edge.py <series> [--reps 5] [--conc 8] [--port-base 41000] [--links phone,bad,cap] [--cells CELL,PREFIX*|all] [--rep-offset 0]
One run = relay + sender (esend) + receiver (erecv). Raw logs per run:
  send.jsonl recv.jsonl reader.jsonl relay.json meta.json stderr.txt, and acks.jsonl (merged after the run:
  every confirmation the receiver sent, with the time the sender heard it or null)."""
import atexit, json, os, signal, subprocess, sys, threading, time
from concurrent.futures import ThreadPoolExecutor

BIN = "/private/tmp/claude-501/research-2026-12-04/exp-edge/target/release/exp-edge"
OUT = os.environ.get("EXP_OUT", "/private/tmp/claude-501/research-2026-12-04/exp-edge/out")
PROCS = []
LOCK = threading.Lock()
NEXT = [41000]
atexit.register(lambda: [p.kill() for p in PROCS if p.poll() is None])

# phone and cap identical to the demand experiment; bad is new
LINKS = {
    "cap": ({"delay-ms": 25, "rate-bps": 1048576, "queue-bytes": 262144}, 1048576),
    "phone": ({"delay-ms": 150, "jitter-ms": 30, "burst-loss-pct": 5, "burst-min": 3, "burst-max": 8, "burst-gap-ms": 100,
               "rate-bps": 262144, "queue-bytes": 65536}, 262144),
    "bad": ({"delay-ms": 300, "jitter-ms": 60, "burst-loss-pct": 10, "burst-min": 3, "burst-max": 8, "burst-gap-ms": 100,
             "rate-bps": 131072, "queue-bytes": 65536}, 131072),
}
Q1_BYTES = 1500
LINK_IDX = {"cap": 1, "phone": 2, "bad": 3}

# datagram variants: (sender dg mode, receiver ack interval ms)
VARIANTS = {"R128": ("r128", 0), "ACKDIFF": ("ackdiff", 20), "ACKDIFF50": ("ackdiff", 50), "ACKDIFFNEW": ("ackdiffnew", 20), "STREAM": ("stream", 0)}


def cells(link):
    """name -> (sender extra, receiver extra, outage ms or 0)"""
    c = {}
    for v, (dg, ack) in VARIANTS.items():
        base_r = {"scenario": "live", "dur-ms": 30000, "ack-ms": ack}
        c["A1-FAST-%s" % v] = ({"dg": dg}, dict(base_r), 0)
        c["A1-BURSTY-%s" % v] = ({"dg": dg, "pattern": "bursty"}, dict(base_r), 0)
        c["A2-FAST-%s" % v] = ({"dg": dg}, dict(base_r, **{"outage-at-ms": 10000, "outage-ms": 2000}), 2000)
        c["A3-FAST-%s" % v] = ({"dg": dg}, dict(base_r, **{"outage-at-ms": 10000, "outage-ms": 10000}), 10000)
    # -Q1: quinn datagram send buffer bounded to Q1_BYTES on both ends
    for v in ["R128", "ACKDIFF"]:
        dg, ack = VARIANTS[v]
        base_r = {"scenario": "live", "dur-ms": 30000, "ack-ms": ack, "dg-send-buf": Q1_BYTES}
        c["A1-FAST-%s-Q1" % v] = ({"dg": dg, "dg-send-buf": Q1_BYTES}, dict(base_r), 0)
        c["A2-FAST-%s-Q1" % v] = ({"dg": dg, "dg-send-buf": Q1_BYTES}, dict(base_r, **{"outage-at-ms": 10000, "outage-ms": 2000}), 2000)
        c["A3-FAST-%s-Q1" % v] = ({"dg": dg, "dg-send-buf": Q1_BYTES}, dict(base_r, **{"outage-at-ms": 10000, "outage-ms": 10000}), 10000)
    for t in [500, 150]:
        r = {"scenario": "window", "n": 3, "t-ms": t, "dg-send-buf": Q1_BYTES}
        c["B-WINDOW-T%d-Q1" % t] = ({"dg": "r128", "arr": "window", "paced": 1, "dg-send-buf": Q1_BYTES}, dict(r), 0)
        c["B-UNPACED-T%d-Q1" % t] = ({"dg": "r128", "paced": 0, "dg-send-buf": Q1_BYTES}, dict(r), 0)
    for t in [500, 150]:
        r = {"scenario": "window", "n": 3, "t-ms": t}
        c["B-WINDOW-T%d" % t] = ({"dg": "r128", "arr": "window", "paced": 1}, dict(r), 0)
        c["B-UNPACED-T%d" % t] = ({"dg": "r128", "paced": 0}, dict(r), 0)
        c["B-PACED-T%d" % t] = ({"dg": "r128", "paced": 1}, dict(r), 0)
    return c


def ports():
    with LOCK:
        p = NEXT[0]; NEXT[0] += 2
        if NEXT[0] > 60000: NEXT[0] = 41000
        return p, p + 1


def fl(d):
    o = []
    for k, v in d.items(): o += ["--" + k, str(v)]
    return o


def jl(p):
    out = []
    if os.path.exists(p):
        for line in open(p):
            try: out.append(json.loads(line))
            except Exception: pass
    return out


def merge_acks(d):
    sent = [e for e in jl(os.path.join(d, "recv.jsonl")) if e.get("k") == "ack"]
    heard = {e["seq"]: e for e in jl(os.path.join(d, "send.jsonl")) if e.get("k") == "ackh"}
    if not sent and not heard:
        return
    with open(os.path.join(d, "acks.jsonl"), "w") as f:
        for e in sent:
            h = heard.get(e["seq"])
            f.write(json.dumps({"seq": e["seq"], "off": e["off"], "t_sent": e["t"], "sent_ok": e["ok"], "sz": e["sz"],
                                "t_heard": h["t"] if h else None, "advanced": h["adv"] if h else None}) + "\n")


def trio(series, link, cell, rep, send, relay, recv, outage, timeout):
    sp, rp = ports()
    d = os.path.join(OUT, series, link, cell, "run%d" % rep)
    os.makedirs(d, exist_ok=True)
    cert = os.path.join(d, "cert.der"); trig = os.path.join(d, "outage.trigger")
    for f in (cert, trig):
        if os.path.exists(f): os.remove(f)
    s_cmd = [BIN, "esend", "--listen", "127.0.0.1:%d" % sp, "--cert", cert, "--out", os.path.join(d, "send.jsonl")] + fl(send)
    r_cmd = [BIN, "relay", "--listen", "127.0.0.1:%d" % rp, "--upstream", "127.0.0.1:%d" % sp, "--out", os.path.join(d, "relay.json")] + fl(relay)
    c_cmd = [BIN, "erecv", "--connect", "127.0.0.1:%d" % rp, "--cert", cert, "--out", os.path.join(d, "recv.jsonl"),
             "--reader-out", os.path.join(d, "reader.jsonl")] + fl(recv)
    if outage:
        r_cmd += ["--blackout-trigger", trig, "--blackout-ms", str(outage)]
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
    merge_acks(d)


def main():
    series = sys.argv[1]
    o = dict(zip(sys.argv[2::2], sys.argv[3::2]))
    reps = int(o.get("--reps", 5)); conc = int(o.get("--conc", 8)); NEXT[0] = int(o.get("--port-base", 41000))
    roff = int(o.get("--rep-offset", 0))
    links = o.get("--links", "phone,bad,cap").split(",")
    want = o.get("--cells", "all")
    jobs = []
    for rep in range(roff, roff + reps):
        for link in links:
            relay, cap = LINKS[link]
            relay = dict(relay, seed=5000 + 10 * rep + LINK_IDX[link])
            for name, (sx, rx, outage) in cells(link).items():
                if want != "all" and not any(name == w or (w.endswith("*") and name.startswith(w[:-1])) for w in want.split(",")):
                    continue
                send = dict({"cc": "bbr", "cap-bps": cap, "max-uni": 1000}, **sx)
                recv = dict({"cc": "bbr", "max-uni": 1000}, **rx)
                jobs.append((series, link, name, rep, send, relay, recv, outage, 200))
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
