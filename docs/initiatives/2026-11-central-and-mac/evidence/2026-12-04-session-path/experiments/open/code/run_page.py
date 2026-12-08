#!/usr/bin/env python3
"""Page-over-the-link runs. Round-robin: every round runs every cell once, in a shuffled order,
so treatments and their controls are interleaved in time. Usage: run_page.py <series> [--reps N] [--par K]"""
import json, os, random, signal, subprocess, sys, threading, time
from concurrent.futures import ThreadPoolExecutor

HERE = os.path.dirname(os.path.abspath(__file__))
BIN = os.environ.get("EXP_BIN", "/private/tmp/claude-501/research-2026-12-04/exp-open/target/release/exp-transport")
OUT = os.environ.get("EXP_OUT", "/private/tmp/claude-501/research-2026-12-04/exp-open/out")
PROCS, LOCK, NEXT = [], threading.Lock(), [49000]
RATES = {"r47": (47, 23), "r363": (363, 5)}


def free(p):
    import socket
    for kind in (socket.SOCK_DGRAM,):
        x = socket.socket(socket.AF_INET, kind)
        try:
            x.bind(("127.0.0.1", p))
        except OSError:
            return False
        finally:
            x.close()
    return True


def ports():
    # other experiments on this machine use nearby ports: skip any pair that is taken
    with LOCK:
        while True:
            p = NEXT[0]; NEXT[0] += 2
            if free(p) and free(p + 1):
                return p, p + 1


def flags(d):
    o = []
    for k, v in d.items():
        o += ["--" + k, str(v)]
    return o


def run_cell(series, cell, rep):
    name, srv, rel, cli, timeout = cell
    sport, rport = ports()
    d = os.path.join(OUT, series, name, "rep%d" % rep)
    os.makedirs(d, exist_ok=True)
    cert = os.path.join(d, "cert.der")
    s_cmd = [BIN, "page-serve", "--listen", "127.0.0.1:%d" % sport, "--cert", cert, "--out", os.path.join(d, "send.jsonl")] + flags(srv)
    r_cmd = [BIN, "relay", "--listen", "127.0.0.1:%d" % rport, "--upstream", "127.0.0.1:%d" % sport, "--out", os.path.join(d, "relay.json")] + flags(rel)
    c_cmd = [BIN, "page-recv", "--connect", "127.0.0.1:%d" % rport, "--cert", cert, "--out", os.path.join(d, "recv.jsonl")] + flags(cli)
    meta = {"series": series, "cell": name, "rep": rep, "start": time.time(), "load_before": os.getloadavg(), "cmds": [s_cmd, r_cmd, c_cmd]}
    err = open(os.path.join(d, "stderr.txt"), "w")
    ps = subprocess.Popen(s_cmd, stderr=err); pr = subprocess.Popen(r_cmd, stderr=err); pc = subprocess.Popen(c_cmd, stderr=err)
    with LOCK:
        PROCS.extend([ps, pr, pc])
    to = False
    try:
        pc.wait(timeout=timeout)
    except subprocess.TimeoutExpired:
        to = True
        pc.send_signal(signal.SIGTERM)
    time.sleep(0.3)
    for p in (ps, pr, pc):
        if p.poll() is None:
            p.send_signal(signal.SIGTERM)
    for p in (ps, pr, pc):
        try:
            p.wait(timeout=5)
        except subprocess.TimeoutExpired:
            p.kill(); p.wait()
    meta.update({"end": time.time(), "load_after": os.getloadavg(), "timed_out": to, "client_rc": pc.returncode})
    json.dump(meta, open(os.path.join(d, "meta.json"), "w"), indent=1)
    print("done %s rep%d %.0fs load %.1f rc=%s%s" % (name, rep, meta["end"] - meta["start"], meta["load_after"][0], pc.returncode, " TIMEOUT" if to else ""), flush=True)


def link(rtt, loss, seed):
    return {"delay-ms": rtt / 2, "loss-pct": loss, "seed": seed}


def warm(rtt, loss, page, cc, rate, seed, extra=None):
    lr, lb = RATES[rate]
    t = {} if cc == "cubic" else {"cc": cc}
    t.update(extra or {})
    name = "warm-%s-rtt%d-loss%d-p%d-%s" % (cc, rtt, loss, page, rate)
    return (name, dict({"live-rate": lr, "live-bytes": lb}, **t), link(rtt, loss, seed),
            dict({"mode": "warm", "page-bytes": page}, **t), 400)


def cold(rtt, page, variant, seed):
    return ("cold-%s-rtt%d-p%d" % (variant, rtt, page), {}, link(rtt, 0, seed),
            {"mode": "cold", "variant": variant, "page-bytes": page, "reps": 5}, 120)


PAGES = (20480, 30720, 102400, 1048576)

# Phone-grade link: one-way 120 ms + uniform 0..60 ms jitter each direction (mean RTT 300 ms, order kept),
# bursty loss of 3..8 packets per burst at ~5% overall, capped at 256 KiB/s with a 64 KiB (250 ms) queue.
BURST_P = 1 / 105.5   # loss fraction = 5.5 / ((1-p)/p + 5.5) = 0.05


def phone_link(seed):
    return {"delay-ms": 120, "jitter-ms": 60, "burst-p": BURST_P, "burst-min": 3, "burst-max": 8,
            "rate-bps": 262144, "queue-bytes": 65536, "seed": seed}


def with_link(cell, newname, lk):
    name, srv, rel, cli, to = cell
    return (newname, srv, lk, cli, to)


def cells(series, rep):
    s = 1000 * rep
    c = []
    if series in ("main", "all"):
        for rtt in (20, 50, 150):
            for loss in (0, 1):
                for page in PAGES:
                    for rate in ("r47", "r363"):
                        c.append(warm(rtt, loss, page, "cubic", rate, s + rtt + loss + page % 997))
    if series in ("cc", "all"):
        for rtt in (20, 50, 150):
            for loss in (0, 1):
                pages = (102400, 1048576) if rtt == 50 else (102400,)
                for page in pages:
                    for cc, extra in (("newreno", None), ("bbr", None), ("cubic-iw", {"initial-window": 120000})):
                        c.append(warm(rtt, loss, page, cc, "r47", s + rtt + loss + 7 + page % 991, extra))
    if series == "phone":
        for page in (20480, 30720, 102400):
            for rate in ("r47", "r363"):
                w = warm(300, 0, page, "cubic", rate, 0)
                c.append(with_link(w, "phone-" + w[0], phone_link(s + page % 997 + (1 if rate == "r363" else 0))))
            # control: same mean round trip, no jitter, no loss, no cap
            w = warm(300, 0, page, "cubic", "r47", 0)
            c.append(with_link(w, "rtt300clean-" + w[0], link(300, 0, s + 5)))
        for page in (20480, 102400):
            for v in ("full", "0rtt"):
                cc = cold(300, page, v, 0)
                c.append(with_link(cc, "phone-" + cc[0], phone_link(s + 11 + page % 991 + (1 if v == "0rtt" else 0))))
    if series == "bbrphone":
        # phone link vs clean 300 ms, Cubic vs BBR (both ends), same rounds
        for page in (20480, 51200, 102400):
            for cc in ("cubic", "bbr"):
                for rate in ("r47", "r363"):
                    w = warm(300, 0, page, cc, rate, 0)
                    c.append(with_link(w, "phone-" + w[0], phone_link(s + page % 997 + (1 if rate == "r363" else 0) + (2 if cc == "bbr" else 0))))
                w = warm(300, 0, page, cc, "r47", 0)
                c.append(with_link(w, "rtt300clean-" + w[0], link(300, 0, s + 5)))
    if series in ("cold", "all"):
        for rtt in (20, 50, 150):
            for page in (20480, 102400):
                for v in ("full", "0rtt"):
                    c.append(cold(rtt, page, v, s + rtt + 3))
    return c


def main():
    series = sys.argv[1]
    o = dict(zip(sys.argv[2::2], sys.argv[3::2]))
    reps, par = int(o.get("--reps", 5)), int(o.get("--par", 8))
    first = int(o.get("--first-rep", 0))
    NEXT[0] = int(o.get("--port-base", 49000))
    jobs = []
    rng = random.Random(42)
    for rep in range(first, first + reps):
        cs = cells(series, rep)
        rng.shuffle(cs)
        jobs += [(series, c, rep) for c in cs]
    print("jobs", len(jobs), flush=True)
    with ThreadPoolExecutor(max_workers=par) as ex:
        list(ex.map(lambda j: run_cell(*j), jobs))


if __name__ == "__main__":
    try:
        main()
    finally:
        for p in PROCS:
            if p.poll() is None:
                p.kill()
