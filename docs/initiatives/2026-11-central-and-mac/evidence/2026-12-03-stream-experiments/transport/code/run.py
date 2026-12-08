#!/usr/bin/env python3
"""Orchestrates sender + relay + receiver trios for the transport experiment.
Usage: python3 run.py <scenario> [--reps N] [--port-base P]
Scenarios: t1 t2 t2x t3 t3sweep t4a t4a-sweep t4a-long t4b idle
Each run gets its own directory under out/<scenario>/<condition>/."""
import atexit, json, os, signal, subprocess, sys, threading, time
from concurrent.futures import ThreadPoolExecutor

HERE = os.path.dirname(os.path.abspath(__file__))
BIN = os.environ.get("EXP_BIN", os.path.join(HERE, "target/release/exp-transport"))
OUT = os.path.join(HERE, "out")
PROCS = []
PORT_LOCK = threading.Lock()
NEXT_PORT = [47000]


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
        return p, p + 1


def flags(d):
    out = []
    for k, v in d.items():
        out += ["--" + k, str(v)]
    return out


def run_trio(scenario, cond, rep, send, relay, recv, timeout):
    """send/relay/recv are dicts of extra flags. Returns the run directory."""
    sport, rport = ports()
    d = os.path.join(OUT, scenario, cond, "run%d-%s" % (rep, time.strftime("%H%M%S")))
    os.makedirs(d, exist_ok=True)
    cert = os.path.join(d, "cert.der")
    send_cmd = [BIN, "send", "--listen", "127.0.0.1:%d" % sport, "--cert", cert, "--out", os.path.join(d, "send.jsonl")] + flags(send)
    relay_cmd = [BIN, "relay", "--listen", "127.0.0.1:%d" % rport, "--upstream", "127.0.0.1:%d" % sport, "--out", os.path.join(d, "relay.json")] + flags(relay)
    recv_cmd = [BIN, "recv", "--connect", "127.0.0.1:%d" % rport, "--cert", cert, "--out", os.path.join(d, "recv.jsonl")] + flags(recv)
    meta = {"scenario": scenario, "cond": cond, "rep": rep, "start": time.time(), "load_before": os.getloadavg(),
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
    meta.update({"end": time.time(), "load_after": os.getloadavg(), "timed_out": timed_out})
    json.dump(meta, open(os.path.join(d, "meta.json"), "w"), indent=1)
    print("done %s/%s rep%d %.0fs load %.1f%s" % (scenario, cond, rep, meta["end"] - meta["start"], meta["load_after"][0], " TIMEOUT" if timed_out else ""), flush=True)
    return d


def link(rtt_ms, loss, seed, rate=0, queue=0):
    r = {"delay-ms": rtt_ms / 2, "loss-pct": loss, "seed": seed}
    if rate:
        r.update({"rate-bps": rate, "queue-bytes": queue})
    return r


def batch(jobs, concurrency):
    with ThreadPoolExecutor(max_workers=concurrency) as ex:
        list(ex.map(lambda j: run_trio(*j), jobs))


MIB = 1 << 20


def main():
    sc = sys.argv[1]
    opts = dict(zip(sys.argv[2::2], sys.argv[3::2]))
    reps = int(opts.get("--reps", 3))
    NEXT_PORT[0] = int(opts.get("--port-base", 47000))
    if sc == "t1":
        for rep in range(reps):
            for rtt in (0, 50, 150):
                batch([("t1", "rtt%d-loss%d" % (rtt, loss), rep, {"mode": "t1", "live-secs": 20},
                        link(rtt, loss, 100 * rep + rtt + loss), {"mode": "t1"}, 60) for loss in (0, 1, 5)], 3)
    elif sc in ("t2", "t2x"):
        # t2: the three asked-for arrangements with quinn defaults.
        # t2x: extra arrangements with a small connection send window on the sender.
        arrs = [("a", "t2a", {}), ("b", "t2b", {}), ("c", "t2c", {})] if sc == "t2" else \
               [("a-sw64k", "t2a", {"send-window": 65536}), ("c-sw64k", "t2c", {"send-window": 65536}), ("c-bbr", "t2c", {"cc": "bbr"})]
        for rep in range(reps):
            for capped in (False, True):
                for loss in (0, 1):
                    rate, queue = (MIB, MIB // 4) if capped else (0, 0)
                    jobs = [("t2", "%s-loss%d-%s" % ("cap1MiB" if capped else "nocap", loss, name), rep,
                             dict({"mode": mode, "live-secs": 20, "max-secs": 400}, **extra),
                             link(50, loss, 100 * rep + 7 * loss + (1 if capped else 0), rate, queue), {"mode": mode}, 460)
                            for name, mode, extra in arrs]
                    batch(jobs, 3 if capped or sc == "t2x" else 1)
    elif sc in ("t3", "t3sweep"):
        variants = [("i", "t3i", {}), ("ii", "t3ii", {}), ("iii-sw8k", "t3iii", {"send-window": 8192}), ("iii-default", "t3iii", {})] if sc == "t3" else \
                   [("iii-sw2k", "t3iii", {"send-window": 2048}), ("iii-sw32k", "t3iii", {"send-window": 32768})]
        jobs = [("t3", name, rep, dict({"mode": mode}, **extra), link(50, 0, rep + 1, 20000, 15000), {"mode": mode}, 1500)
                for rep in range(reps) for name, mode, extra in variants]
        batch(jobs, len(jobs))
    elif sc == "t4a":
        jobs = []
        for rtt in (50, 0, 150):
            for rep, at in enumerate((5000, 5370, 5710)[:reps] if rtt != 50 else (5000, 5370, 5710, 6130, 6490, 6850)):
                r = link(rtt, 0, rep + 1)
                r.update({"blackout-at-ms": at, "blackout-ms": 3000})
                jobs.append(("t4a", "rtt%d-blackout3s" % rtt, rep, {"mode": "t1", "live-secs": 20}, r, {"mode": "t1"}, 90))
        batch(jobs, 3)
    elif sc == "t4a-sweep":
        # one run per blackout length: where on the probe back-off schedule the link returns
        jobs = []
        for ms in (1000, 2000, 2500, 3500, 3900, 4200, 6000, 10000):
            r = link(50, 0, 1)
            r.update({"blackout-at-ms": 5000, "blackout-ms": ms})
            jobs.append(("t4a", "rtt50-sweep-blackout%05dms" % ms, 0, {"mode": "t1", "live-secs": 30}, r, {"mode": "t1"}, 90))
        batch(jobs, 4)
    elif sc == "t4a-long":
        jobs = []
        for rep in range(reps):
            r = link(50, 0, rep + 1)
            r.update({"blackout-at-ms": 5000 + 300 * rep, "blackout-ms": 35000})
            jobs.append(("t4a", "rtt50-blackout35s", rep, {"mode": "t1", "live-secs": 60}, r, {"mode": "t1"}, 120))
        batch(jobs, 3)
    elif sc == "t4b":
        jobs = []
        for rep in range(reps):
            for rtt in (0, 50, 150):
                for variant in ("full", "0rtt"):
                    jobs.append(("t4b", "rtt%d-%s" % (rtt, variant), rep, {"mode": "resume"}, link(rtt, 0, rep + 1),
                                 {"mode": "resume", "resume-variant": variant, "reps": 5, "dwell-ms": 1500}, 120))
        batch(jobs, 6)
    elif sc == "idle":
        jobs = []
        for rep in range(reps):
            jobs.append(("idle", "defaults", rep, {"mode": "idle"}, link(50, 0, 1), {"mode": "idle", "idle-wait-ms": 45000}, 90))
            jobs.append(("idle", "recv-keepalive5s", rep, {"mode": "idle"}, link(50, 0, 1), {"mode": "idle", "idle-wait-ms": 45000, "keep-alive-ms": 5000}, 90))
            jobs.append(("idle", "send-keepalive5s", rep, {"mode": "idle", "keep-alive-ms": 5000}, link(50, 0, 1), {"mode": "idle", "idle-wait-ms": 45000}, 90))
        batch(jobs, len(jobs))
    else:
        sys.exit("unknown scenario " + sc)


if __name__ == "__main__":
    main()
