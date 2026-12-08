#!/usr/bin/env python3
"""Priority-on-reconnect orchestrator.
Usage: python3 run_prio.py <series> [--reps N] [--conc C] [--port-base P] [--scenario reconnect|cold] [--links good,cap,phone]
Every group = one link x one repeat x every treatment, launched together (control interleaved with every treatment, same relay seed)."""
import atexit, json, os, signal, subprocess, sys, threading, time
from concurrent.futures import ThreadPoolExecutor

BIN = "/private/tmp/claude-501/research-2026-12-04/exp-priority/target/release/exp-priority"
OUT = os.environ.get("EXP_OUT", "/private/tmp/claude-501/research-2026-12-04/exp-priority/out")
PROCS = []
LOCK = threading.Lock()
NEXT = [47000]
atexit.register(lambda: [p.kill() for p in PROCS if p.poll() is None])

LINKS = {
    "good": ({"delay-ms": 25, "loss-pct": 1}, 0),
    "cap": ({"delay-ms": 25, "rate-bps": 1048576, "queue-bytes": 262144}, 1048576),
    "phone": ({"delay-ms": 150, "jitter-ms": 30, "burst-loss-pct": 5, "burst-min": 3, "burst-max": 8, "burst-gap-ms": 100,
               "rate-bps": 262144, "queue-bytes": 65536}, 262144),
}
TREATS = {
    "EQUAL": {"treat": "equal"},
    "PRIO": {"treat": "prio"},
    "SCHED": {"treat": "sched"},
    "SCHED+DG": {"treat": "schedg"},
    "STATUS": {"treat": "status"},
    "SWITCH-leave": {"treat": "switch", "switch-mode": "leave"},
    "SWITCH-reset": {"treat": "switch", "switch-mode": "reset"},
    "SWITCHE-leave": {"treat": "switch", "switch-mode": "leave"},
    "SWITCHE-reset": {"treat": "switch", "switch-mode": "reset"},
    # no-contention controls in this harness: same live text and outage, no catch-up and no history
    "ALONE-S": {"treat": "sched", "catch-bytes": 0, "hist-bytes": 0},
    "ALONE-DG": {"treat": "schedg", "catch-bytes": 0, "hist-bytes": 0},
}
# early switch (inside the background catch-up on every link), ms after T_r
EARLY = {"good": 150, "cap": 250, "phone": 1200}
CUBIC_PHONE = ["EQUAL", "SCHED", "SCHED+DG", "STATUS"]


def ports():
    with LOCK:
        p = NEXT[0]; NEXT[0] += 2
        if NEXT[0] > 60000: NEXT[0] = 47000
        return p, p + 1


def fl(d):
    o = []
    for k, v in d.items(): o += ["--" + k, str(v)]
    return o


def trio(series, scen, link, tname, cc, rep, send, relay, recv, timeout):
    sp, rp = ports()
    d = os.path.join(OUT, series, scen, link, "%s-%s" % (tname, cc), "run%d" % rep)
    os.makedirs(d, exist_ok=True)
    cert = os.path.join(d, "cert.der"); first = os.path.join(d, "relay.first")
    for f in (cert, first):
        if os.path.exists(f): os.remove(f)
    s_cmd = [BIN, "psend", "--listen", "127.0.0.1:%d" % sp, "--cert", cert, "--out", os.path.join(d, "send.jsonl"), "--relay-first", first] + fl(send)
    r_cmd = [BIN, "relay", "--listen", "127.0.0.1:%d" % rp, "--upstream", "127.0.0.1:%d" % sp, "--out", os.path.join(d, "relay.json"), "--first-file", first] + fl(relay)
    c_cmd = [BIN, "precv", "--connect", "127.0.0.1:%d" % rp, "--cert", cert, "--out", os.path.join(d, "recv.jsonl")] + fl(recv)
    meta = {"series": series, "scenario": scen, "link": link, "treat": tname, "cc": cc, "rep": rep, "start": time.time(), "load_before": os.getloadavg(),
            "send_cmd": s_cmd, "relay_cmd": r_cmd, "recv_cmd": c_cmd}
    err = open(os.path.join(d, "stderr.txt"), "w")
    ps = subprocess.Popen(s_cmd, stderr=err); pr = subprocess.Popen(r_cmd, stderr=err); pc = subprocess.Popen(c_cmd, stderr=err)
    with LOCK: PROCS.extend([ps, pr, pc])
    to = False
    try: pc.wait(timeout=timeout)
    except subprocess.TimeoutExpired:
        to = True; pc.send_signal(signal.SIGTERM)
    try: ps.wait(timeout=5)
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
    reps = int(o.get("--reps", 5)); conc = int(o.get("--conc", 12)); NEXT[0] = int(o.get("--port-base", 47000))
    scen = o.get("--scenario", "reconnect")
    links = o.get("--links", "good,cap,phone").split(",")
    treats = o.get("--treats", ",".join(TREATS)).split(",")
    live = float(o.get("--live-secs", 20))
    groups = []
    for rep in range(reps):
        for li, link in enumerate(links):
            relay, cap = LINKS[link]
            relay = dict(relay, seed=2000 + 10 * rep + li)
            if scen == "reconnect":
                relay.update({"blackout-at-ms": 4000, "blackout-ms": 5000})
            g = []
            ccs = [("bbr", treats)]
            if link == "phone" and series != "smoke":
                ccs.append(("cubic", [t for t in CUBIC_PHONE if t in treats]))
            for cc, ts in ccs:
                for t in ts:
                    extra = {"switch-at-ms": EARLY[link]} if t.startswith("SWITCHE") else {}
                    send = dict(TREATS[t], **extra, scenario=scen, cc=cc, **{"cap-bps": cap, "live-secs": live, "blackout-at-ms": 4000, "blackout-ms": 5000})
                    recv = {"cc": cc, "drain-ms": 60000}
                    g.append((series, scen, link, t, cc, rep, send, relay, recv, 150))
            groups.append(g)
    flat = [j for g in groups for j in g]
    t0 = time.time()
    print("series %s %s: %d groups, %d trios, conc %d, load %s" % (series, scen, len(groups), len(flat), conc, os.getloadavg()), flush=True)
    done = [0]
    def one(j):
        trio(*j)
        with LOCK:
            done[0] += 1
            if done[0] % 20 == 0:
                print("  %d/%d trios, %.0fs, load %.1f" % (done[0], len(flat), time.time() - t0, os.getloadavg()[0]), flush=True)
    with ThreadPoolExecutor(max_workers=conc) as ex:
        list(ex.map(one, flat))
    print("series %s done in %.0fs" % (series, time.time() - t0), flush=True)


if __name__ == "__main__":
    main()
