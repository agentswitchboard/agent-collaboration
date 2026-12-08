#!/usr/bin/env python3
"""Backfill experiment runner. Usage: run_bf.py <series-name> [--reps N] [--conc C] [--links L1,L2] [--sizes 500000,...] [--treat a,b] [--port-base P]
Jobs are ordered rep-major, then link, size, treatment (control included in every link/size series), and fed to a pool of C slots,
so each treatment runs interleaved in time with its control."""
import json, os, signal, subprocess, sys, threading, time, atexit
from concurrent.futures import ThreadPoolExecutor

HERE = os.path.dirname(os.path.abspath(__file__))
BIN = "/private/tmp/claude-501/research-2026-12-04/exp-backfill/target/release/exp-transport"
OUT = "/private/tmp/claude-501/research-2026-12-04/exp-backfill/out"
MIB = 1 << 20
PROCS = []
LOCK = threading.Lock()
NEXT = [53100]

LINKS = {
    "L1": dict(rtt=50, loss=1, rate=0, queue=0, pace=(MIB, 4 * MIB)),
    "L2": dict(rtt=50, loss=0, rate=MIB, queue=262144, pace=(MIB // 4, MIB // 2)),
    "L3": dict(rtt=150, loss=0, rate=256 * 1024, queue=65536, pace=(64 * 1024, 128 * 1024)),
    "L4": dict(rtt=20, loss=0, rate=0, queue=0, pace=(MIB, 4 * MIB)),
    # phone: RTT 300 ms, per-packet jitter uniform +-30 ms per direction (60 ms spread, FIFO kept),
    # bursty loss in runs of 3..8 packets, burst start chance 0.00948 -> about 5% overall, cap 256 KiB/s, 250 ms queue
    "L5": dict(rtt=300, loss=0, rate=256 * 1024, queue=65536, pace=(64 * 1024, 128 * 1024),
               extra={"jitter-ms": 30, "burst-start-p": 0.00948, "burst-min": 3, "burst-max": 8}),
}


def treatments(link):
    lo, hi = LINKS[link]["pace"]
    return {
        "control": ({"hist-mode": "none"}, {"hist-mode": "none"}),
        "unpaced": ({"hist-mode": "push"}, {"hist-mode": "push"}),
        "pace-lo": ({"hist-mode": "push", "pace-bps": lo}, {"hist-mode": "push"}),
        "pace-hi": ({"hist-mode": "push", "pace-bps": hi}, {"hist-mode": "push"}),
        "pull0": ({"hist-mode": "pull"}, {"hist-mode": "pull", "pull-gap-ms": 0}),
        "pull20": ({"hist-mode": "pull"}, {"hist-mode": "pull", "pull-gap-ms": 20}),
        "smallwin": ({"hist-mode": "push"}, {"hist-mode": "push", "stream-recv-window": 65536}),
        "bbr": ({"hist-mode": "push", "cc": "bbr"}, {"hist-mode": "push"}),
        "bbr-control": ({"hist-mode": "none", "cc": "bbr"}, {"hist-mode": "none"}),
        "bbr-pace-lo": ({"hist-mode": "push", "pace-bps": lo, "cc": "bbr"}, {"hist-mode": "push"}),
    }


def kill_all():
    for p in PROCS:
        if p.poll() is None:
            try:
                p.kill()
            except Exception:
                pass


atexit.register(kill_all)


def flags(d):
    o = []
    for k, v in d.items():
        o += ["--" + k, str(v)]
    return o


def run_job(job):
    series, link, size, tname, rep = job
    with LOCK:
        sport = NEXT[0]; NEXT[0] += 2
    rport = sport + 1
    L = LINKS[link]
    s_extra, r_extra = treatments(link)[tname]
    d = os.path.join(OUT, series, link, "s%d" % size, tname, "rep%d" % rep)
    os.makedirs(d, exist_ok=True)
    cert = os.path.join(d, "cert.der")
    common = {"hist-bytes": size, "chunk": 65536}
    send = dict(common, **{"live-secs": 20 if tname.endswith("control") else 4, "max-secs": 420}, **s_extra)
    recv = dict(common, **{"req-at-ms": 2000}, **r_extra)
    relay = {"delay-ms": L["rtt"] / 2, "loss-pct": L["loss"], "seed": 1000 * rep + size % 997 + hash(tname) % 97}
    relay.update(L.get("extra", {}))
    if L["rate"]:
        relay.update({"rate-bps": L["rate"], "queue-bytes": L["queue"]})
    scmd = [BIN, "bfsend", "--listen", "127.0.0.1:%d" % sport, "--cert", cert, "--out", os.path.join(d, "send.jsonl")] + flags(send)
    rlcmd = [BIN, "relay", "--listen", "127.0.0.1:%d" % rport, "--upstream", "127.0.0.1:%d" % sport, "--out", os.path.join(d, "relay.json")] + flags(relay)
    rcmd = [BIN, "bfrecv", "--connect", "127.0.0.1:%d" % rport, "--cert", cert, "--out", os.path.join(d, "recv.jsonl")] + flags(recv)
    meta = {"series": series, "link": link, "size": size, "treatment": tname, "rep": rep, "start": time.time(), "load_before": os.getloadavg(),
            "send_cmd": scmd, "relay_cmd": rlcmd, "recv_cmd": rcmd}
    err = open(os.path.join(d, "stderr.txt"), "w")
    ps = subprocess.Popen(scmd, stderr=err); pr = subprocess.Popen(rlcmd, stderr=err); pc = subprocess.Popen(rcmd, stderr=err)
    with LOCK:
        PROCS.extend([ps, pr, pc])
    meta["pids"] = [ps.pid, pr.pid, pc.pid]
    to = False
    try:
        pc.wait(timeout=480)
    except subprocess.TimeoutExpired:
        to = True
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
            p.kill(); p.wait()
    meta.update({"end": time.time(), "load_after": os.getloadavg(), "timed_out": to})
    json.dump(meta, open(os.path.join(d, "meta.json"), "w"), indent=1)
    print("done %s %s s%d %s rep%d %.0fs load %.1f/%.1f%s" % (series, link, size, tname, rep, meta["end"] - meta["start"],
          meta["load_before"][0], meta["load_after"][0], " TIMEOUT" if to else ""), flush=True)


def main():
    series = sys.argv[1]
    o = dict(zip(sys.argv[2::2], sys.argv[3::2]))
    reps = int(o.get("--reps", 5)); conc = int(o.get("--conc", 8))
    NEXT[0] = int(o.get("--port-base", 53100))
    links = o.get("--links", "L1,L2,L3,L4").split(",")
    sizes = [int(x) for x in o.get("--sizes", "500000,150000,5500000,18000000").split(",")]
    tsel = o.get("--treat")
    jobs = []
    for rep in range(reps):
        for size in sizes:
            for link in links:
                for t in treatments(link):
                    if tsel and t not in tsel.split(","):
                        continue
                    jobs.append((series, link, size, t, rep))
    if "--cells" in o:
        # explicit cells "LINK:SIZE:TREATMENT,...", interleaved per repeat
        cells = [c.split(":") for c in o["--cells"].split(",")]
        jobs = [(series, l, int(sz), t, rep) for rep in range(reps) for l, sz, t in cells]
    print("jobs", len(jobs), flush=True)
    with ThreadPoolExecutor(max_workers=conc) as ex:
        list(ex.map(run_job, jobs))


if __name__ == "__main__":
    main()
