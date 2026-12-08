#!/usr/bin/env python3
"""Carriage experiment orchestrator. Usage: python3 run.py <series> [--reps N] [--conc C] [--port-base P] [--rtts 50,20]
Every condition runs all ways of that series side by side (same start, same load, same relay seed per rep):
the control S is interleaved with every treatment."""
import atexit, json, os, signal, subprocess, sys, threading, time
from concurrent.futures import ThreadPoolExecutor

HERE = os.path.dirname(os.path.abspath(__file__))
BIN = os.environ.get("EXP_BIN", "/private/tmp/claude-501/research-2026-12-04/exp-carriage/target/release/exp-carriage")
OUT = os.environ.get("EXP_OUT", os.path.join(HERE, "..", "out"))
PROCS = []
PORT_LOCK = threading.Lock()
NEXT_PORT = [48000]


def kill_all():
    for p in PROCS:
        if p.poll() is None:
            try:
                p.kill()
            except Exception:
                pass


atexit.register(kill_all)


def ports():
    with PORT_LOCK:
        p = NEXT_PORT[0]
        NEXT_PORT[0] += 2
        if NEXT_PORT[0] > 60000:
            NEXT_PORT[0] = 48000
        return p, p + 1


def flags(d):
    out = []
    for k, v in d.items():
        out += ["--" + k, str(v)]
    return out


def run_trio(series, cond, way, rep, send, relay, recv, timeout):
    sport, rport = ports()
    d = os.path.join(OUT, series, cond, way, "run%d" % rep)
    os.makedirs(d, exist_ok=True)
    cert = os.path.join(d, "cert.der")
    send_cmd = [BIN, "csend", "--listen", "127.0.0.1:%d" % sport, "--cert", cert, "--out", os.path.join(d, "send.jsonl")] + flags(send)
    relay_cmd = [BIN, "relay", "--listen", "127.0.0.1:%d" % rport, "--upstream", "127.0.0.1:%d" % sport, "--out", os.path.join(d, "relay.json")] + flags(relay)
    recv_cmd = [BIN, "crecv", "--connect", "127.0.0.1:%d" % rport, "--cert", cert, "--out", os.path.join(d, "recv.jsonl")] + flags(recv)
    meta = {"series": series, "cond": cond, "way": way, "rep": rep, "start": time.time(), "load_before": os.getloadavg(),
            "send_cmd": send_cmd, "relay_cmd": relay_cmd, "recv_cmd": recv_cmd}
    err = open(os.path.join(d, "stderr.txt"), "w")
    ps = subprocess.Popen(send_cmd, stderr=err)
    pr = subprocess.Popen(relay_cmd, stderr=err)
    pc = subprocess.Popen(recv_cmd, stderr=err)
    PROCS.extend([ps, pr, pc])
    timed_out = False
    try:
        pc.wait(timeout=timeout)
    except subprocess.TimeoutExpired:
        timed_out = True
        pc.send_signal(signal.SIGTERM)
    try:
        ps.wait(timeout=3)
    except subprocess.TimeoutExpired:
        pass
    for p in (ps, pr, pc):
        if p.poll() is None:
            p.send_signal(signal.SIGTERM)
    for p in (ps, pr, pc):
        try:
            p.wait(timeout=5)
        except subprocess.TimeoutExpired:
            p.kill()
            p.wait()
    for p in (ps, pr, pc):
        if p in PROCS:
            PROCS.remove(p)
    meta.update({"end": time.time(), "load_after": os.getloadavg(), "timed_out": timed_out})
    json.dump(meta, open(os.path.join(d, "meta.json"), "w"), indent=1)
    return d


WAYS = {
    "S": ({"way": "s"}, {}),
    "S-ack": ({"way": "s", "ackfreq": 1}, {}),
    "D64": ({"way": "d", "k": 64}, {}),
    "D256": ({"way": "d", "k": 256}, {}),
    "D1000": ({"way": "d", "k": 1000}, {}),
    "U256": ({"way": "u", "k": 256, "max-uni": 1024}, {"max-uni": 1024}),
    "C20": ({"way": "c", "coalesce-ms": 20}, {}),
    "C50": ({"way": "c", "coalesce-ms": 50}, {}),
}
DONLY = {
    "Donly64": ({"way": "donly", "k": 64}, {"drain-ms": 1500}),
    "Donly256": ({"way": "donly", "k": 256}, {"drain-ms": 1500}),
    "S": WAYS["S"],
}
RATES = {
    "r47": {"rate": 47, "piece": 23, "pattern": "steady", "secs": 20},
    "r363": {"rate": 363, "piece": 5, "pattern": "steady", "secs": 20},
    "burst": {"rate": 47, "piece": 23, "pattern": "burst", "secs": 25},
}
LOSSES = [("loss0", {"loss-pct": 0}), ("loss1", {"loss-pct": 1}), ("loss3", {"loss-pct": 3}), ("loss5", {"loss-pct": 5}),
          ("bursty2", {"burst-loss-pct": 2})]
# burst pattern: last piece at 93/47 s = 1978.7 ms into each 5 s cycle; drop data-direction packets in [1972, 2008) ms
TAIL = ("taildrop", {"tail-drop": "5000,1972,2008"})


def jobs_for(series, cond, rep, ways, sendx, relayx, timeout, seed):
    out = []
    for wname, (s, r) in ways.items():
        relay = dict(relayx, seed=seed)
        out.append((series, cond, wname, rep, dict(sendx, **s), relay, r, timeout))
    return out


def main():
    series = sys.argv[1]
    opts = dict(zip(sys.argv[2::2], sys.argv[3::2]))
    reps = int(opts.get("--reps", 5))
    conc = int(opts.get("--conc", 16))
    NEXT_PORT[0] = int(opts.get("--port-base", 48000))
    rtts = [int(x) for x in opts.get("--rtts", "50").split(",")]
    rates = opts.get("--rates", "r47,r363,burst").split(",")
    groups = []  # each group = one condition, all ways side by side
    if series == "matrix":
        for rep in range(reps):
            for rtt in rtts:
                for rname in rates:
                    rp = RATES[rname]
                    losses = LOSSES + ([TAIL] if rname == "burst" else [])
                    for lname, lx in losses:
                        relay = dict(lx, **{"delay-ms": rtt / 2})
                        cond = "rtt%d-%s-%s" % (rtt, rname, lname)
                        groups.append(jobs_for("matrix", cond, rep, WAYS, rp, relay, rp["secs"] + 25, 1000 * rep + rtt + len(groups) % 7))
    elif series == "queue":
        for rep in range(reps):
            for rname in rates:
                rp = dict(RATES[rname], **{"transfer-bytes": 1_000_000, "transfer-at-ms": 8000})
                if rname == "burst":
                    rp["transfer-at-ms"] = 9000  # 1 s before the end of the second burst... starts in the silence before burst 3
                relay = {"delay-ms": 25, "loss-pct": 0, "rate-bps": 262144, "queue-bytes": 65536}
                groups.append(jobs_for("queue", "rtt50-cap256k-%s" % rname, rep, WAYS, rp, relay, rp["secs"] + 40, 7 + rep))
    elif series == "donly":
        for rep in range(reps):
            for rtt in rtts:
                rp = dict(RATES["r363"], secs=60)
                relay = {"delay-ms": rtt / 2, "loss-pct": 5}
                groups.append(jobs_for("donly", "rtt%d-r363-loss5-60s" % rtt, rep, DONLY, rp, relay, 100, 500 + rep + rtt))
    elif series in ("phone", "phone2"):
        # phone profile: RTT 300 (150 ms each way) +-30 ms uniform jitter per packet per direction (FIFO),
        # bursty loss ~5% in runs of 3..8, cap 256 KiB/s with a 64 KiB queue, 2 s outage at 15 s after the first packet
        ways = {k: WAYS[k] for k in ("S", "S-ack", "D256", "C50", "U256")}
        for rep in range(reps):
            for rname in ("r47", "r363"):
                rp = dict(RATES[rname], secs=30)
                relay = {"delay-ms": 150, "jitter-ms": 30, "burst-loss-pct": 5, "burst-min": 3, "burst-max": 8,
                         "rate-bps": 262144, "queue-bytes": 65536, "blackout-at-ms": 15000, "blackout-ms": 2000}
                if series == "phone2":
                    relay["burst-gap-ms"] = 100
                g = jobs_for(series, "phone-%s" % rname, rep, ways, rp, relay, 120, 900 + rep)
                groups.append([j[:6] + (dict(j[6], **{"drain-ms": 30000}),) + j[7:] for j in g])
    elif series in ("ad", "adsmoke"):
        ws = {
            "S-cubic": ({"way": "s", "cc": "cubic"}, {"cc": "cubic"}),
            "C50-cubic": ({"way": "c", "coalesce-ms": 50, "cc": "cubic"}, {"cc": "cubic"}),
        }
        for cc in ("cubic", "bbr"):
            ws["CA-%s" % cc] = ({"way": "ca", "cc": cc}, {"cc": cc})
            ws["DGA-%s" % cc] = ({"way": "dga", "k": 128, "cc": cc}, {"cc": cc})
        phone = {"delay-ms": 150, "jitter-ms": 30, "burst-loss-pct": 5, "burst-min": 3, "burst-max": 8, "burst-gap-ms": 100,
                 "rate-bps": 262144, "queue-bytes": 65536, "blackout-at-ms": 15000, "blackout-ms": 2000}
        conds = []
        for rname in ("r47", "r363"):
            conds.append(("rtt50-%s-loss1" % rname, RATES[rname], {"delay-ms": 25, "loss-pct": 1}, 60, {}))
            conds.append(("rtt150-%s-loss5" % rname, RATES[rname], {"delay-ms": 75, "loss-pct": 5}, 60, {}))
            conds.append(("phone-%s" % rname, dict(RATES[rname], secs=30), phone, 120, {"drain-ms": 30000}))
        if series == "adsmoke":
            conds = [("smoke-r363", dict(RATES["r363"], secs=4), {"delay-ms": 25, "loss-pct": 1}, 40, {})]
            reps = 1
        for rep in range(reps):
            for i, (cond, rp, relay, to, rx) in enumerate(conds):
                g = jobs_for(series, cond, rep, ws, rp, relay, to, 1700 + 10 * rep + i)
                groups.append([j[:6] + (dict(j[6], **rx),) + j[7:] for j in g])
    elif series in ("dg", "dgsmoke"):
        def w(base, cc):
            snd, rcv = base
            return (dict(snd, cc=cc), dict(rcv, cc=cc))
        S_ = ({"way": "s"}, {})
        DG = lambda k, rep: ({"way": "dg", "k": k, "repeat": rep, "dg-tick-ms": 20}, {})
        def ways_for(rname):
            ws = {}
            for cc in ("cubic", "bbr"):
                ws["S-%s" % cc] = w(S_, cc)
                ws["DG128-%s" % cc] = w(DG(128, 0), cc)
                ws["DGR128-%s" % cc] = w(DG(128, 1), cc)
                if rname == "r363":
                    ws["DG256-%s" % cc] = w(DG(256, 0), cc)
            return ws
        phone = {"delay-ms": 150, "jitter-ms": 30, "burst-loss-pct": 5, "burst-min": 3, "burst-max": 8, "burst-gap-ms": 100,
                 "rate-bps": 262144, "queue-bytes": 65536, "blackout-at-ms": 15000, "blackout-ms": 2000}
        conds = []
        for rname in ("r47", "r363"):
            conds.append(("rtt50-%s-loss1" % rname, RATES[rname], {"delay-ms": 25, "loss-pct": 1}, rname, 60, {}))
            conds.append(("rtt150-%s-loss5" % rname, RATES[rname], {"delay-ms": 75, "loss-pct": 5}, rname, 60, {}))
            conds.append(("phone-%s" % rname, dict(RATES[rname], secs=30), phone, rname, 120, {"drain-ms": 30000}))
        for rtt in (50, 150):
            conds.append(("rtt%d-burst-taildrop" % rtt, RATES["burst"], {"delay-ms": rtt / 2, "tail-drop": "5000,1972,2008"}, "burst", 60, {}))
        if series == "dgsmoke":
            conds = [("smoke-r363", dict(RATES["r363"], secs=4), {"delay-ms": 25, "loss-pct": 1}, "r363", 40, {})]
            reps = 1
        for rep in range(reps):
            for i, (cond, rp, relay, rname, to, rx) in enumerate(conds):
                g = jobs_for(series, cond, rep, ways_for(rname), rp, relay, to, 1300 + 10 * rep + i)
                groups.append([j[:6] + (dict(j[6], **rx),) + j[7:] for j in g])
    elif series == "smoke":
        rp = dict(RATES[opts.get("--rate", "r47")], secs=5)
        relay = {"delay-ms": 25, "loss-pct": float(opts.get("--loss", 1))}
        groups.append(jobs_for("smoke", "smoke", 0, WAYS, rp, relay, 40, 3))
    else:
        sys.exit("unknown series")
    # run groups; several groups in flight as long as the total trio count stays under conc
    flat = []
    for g in groups:
        flat.extend(g)
    t0 = time.time()
    print("series %s: %d groups, %d trios, conc %d, load %s" % (series, len(groups), len(flat), conc, os.getloadavg()), flush=True)
    done = [0]
    lock = threading.Lock()

    def one(j):
        run_trio(*j)
        with lock:
            done[0] += 1
            if done[0] % 40 == 0:
                print("  %d/%d trios, %.0fs, load %.1f" % (done[0], len(flat), time.time() - t0, os.getloadavg()[0]), flush=True)
    with ThreadPoolExecutor(max_workers=conc) as ex:
        list(ex.map(one, flat))
    print("series %s done in %.0fs" % (series, time.time() - t0), flush=True)


if __name__ == "__main__":
    main()
