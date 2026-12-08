#!/usr/bin/env python3
"""Per-run measures for the priority experiment. Usage: analyze_prio.py <series dir> [--live-secs 20] -> runs.json + table.md on stdout"""
import bisect, glob, json, os, sys, statistics

LIVE = 20.0
CATCH, HIST = 100000, 500000
THR = 250_000  # us


def jl(p):
    out = []
    for line in open(p):
        line = line.strip()
        if not line:
            continue
        try:
            out.append(json.loads(line))
        except Exception:
            pass
    return out


def pct(v, p):
    if not v:
        return None
    v = sorted(v)
    return v[min(len(v) - 1, int(round((len(v) - 1) * p)))]


def merge(iv):
    iv = sorted(iv)
    out = []
    for a, b in iv:
        if out and a <= out[-1][1]:
            out[-1][1] = max(out[-1][1], b)
        else:
            out.append([a, b])
    return out


def arrivals(pieces, ev):
    ns = [n for _, n in ev]
    ts = [t for t, _ in ev]
    # prefix is monotone per session; arrival = first event with n >= e
    out = []
    for e, t in pieces:
        j = bisect.bisect_left(ns, e)
        out.append(ts[j] if j < len(ns) else None)
    return out


def current_time(start, pieces, arr, end_t):
    """first t >= start not inside a stale interval [p+250ms, arrival)"""
    iv = merge([[t + THR, (a if a is not None else end_t)] for (e, t), a in zip(pieces, arr) if (a if a is not None else end_t) > t + THR])
    t = start
    for a, b in iv:
        if a <= t < b:
            t = b
    return t


def one(d):
    s = jl(os.path.join(d, "send.jsonl"))
    r = jl(os.path.join(d, "recv.jsonl"))
    meta = json.load(open(os.path.join(d, "meta.json")))
    relay = json.load(open(os.path.join(d, "relay.json")))
    plan = next(e for e in s if e.get("k") == "plan")
    fin = next((e for e in r if e.get("k") == "final"), None)
    if fin is None:
        return None
    tr = plan["tr"]
    sw = plan["switch"] or None
    to = plan["switch_to"]
    treat = plan["treat"]
    end_t = fin["t"]
    pieces = {i: [] for i in range(6)}
    for e in s:
        if e.get("k") == "p":
            pieces[e["s"]].append((e["e"], e["t"]))
    ev = {i: [] for i in range(6)}
    for e in r:
        if e.get("k") == "v":
            ev[e["s"]].append((e["t"], e["n"]))
    for i in ev:
        ev[i].sort()
    arr = {i: arrivals(pieces[i], ev[i]) for i in range(6)}
    bd = [e for e in r if e.get("k") == "bd"]
    br = [e for e in r if e.get("k") == "br"]
    done = {}
    for e in bd:
        done.setdefault((e["s"], e["kind"]), []).append(e)
    o = {"dir": d, "treat": meta["treat"], "cc": meta["cc"], "link": meta["link"], "scen": meta["scenario"], "rep": meta["rep"],
         "load": (meta["load_before"][0], meta["load_after"][0]), "all_ok": fin["all_ok"], "timed_out": meta["timed_out"]}
    # exactly once: one complete copy per expected (s, kind), right length, no bad bytes
    exp = [(0, "C"), (0, "H"), (1, "C"), (1, "H")] if treat == "status" else [(i, k) for i in range(6) for k in "CH"]
    eo = True
    for key in exp:
        L = done.get(key, [])
        n_ok = [e for e in L if e["n"] == (CATCH if key[1] == "C" else HIST) and e["bad"] == 0]
        if len(L) != 1 or len(n_ok) != 1:
            eo = False
    o["exactly_once"] = eo and fin["bulk_bad"] == 0 and all(x["bad"] == 0 for x in fin["sess"])
    o["resets"] = [(e["s"], e["kind"], e["got"]) for e in br]
    live_end = tr + LIVE * 1e6
    f_until = (sw - 1_000_000) if (treat == "status" and sw) else live_end
    # F live delay in [tr, tr+20 s] (status: until the switch, after which F is background and held)
    fd, fiv = [], []
    for (e, t), a in zip(pieces[0], arr[0]):
        if tr <= t < f_until:
            aa = a if a is not None else end_t
            fd.append((aa - t) / 1000)
            if aa - t > THR:
                fiv.append([t + THR, aa])
    o["f_delays"] = fd
    o["f_stall_ms"] = sum(b - a for a, b in merge(fiv)) / 1000
    cds = [e["t"] for e in bd if e["kind"] == "C"]
    t_bgc = max(cds) if cds else tr
    o["f_phase"] = {"catch": [], "after": []}
    for (e, t), a in zip(pieces[0], arr[0]):
        if tr <= t < f_until and a is not None:
            o["f_phase"]["catch" if t < t_bgc else "after"].append((a - t) / 1000)
    o["f_never"] = sum(1 for (e, t), a in zip(pieces[0], arr[0]) if tr <= t < f_until and a is None)
    # background live delay (sessions 1..3) in the window, when they are sent
    bdl = []
    for i in (1, 2, 3):
        for (e, t), a in zip(pieces[i], arr[i]):
            if tr <= t < live_end and a is not None:
                if treat == "status" and not (i == to and sw and t >= sw):
                    continue
                bdl.append((a - t) / 1000)
    o["b_delays"] = bdl
    # catch-up and current, measured from tr
    def cdone(i):
        L = [e["t"] for e in done.get((i, "C"), []) if e["n"] == CATCH]
        return min(L) if L else None
    o["catch_ms"] = {}
    o["current_ms"] = {}
    for i in range(6):
        c = cdone(i)
        o["catch_ms"][i] = None if c is None else (c - tr) / 1000
        if c is None:
            o["current_ms"][i] = None
        else:
            o["current_ms"][i] = (current_time(c, pieces[i], arr[i], end_t) - tr) / 1000
    def hdone(i):
        L = [e["t"] for e in done.get((i, "H"), []) if e["n"] == HIST]
        return min(L) if L else None
    o["f_hist_ms"] = None if hdone(0) is None else (hdone(0) - tr) / 1000
    hs = [hdone(i) for i in range(6) if (i, "H") in dict.fromkeys(exp)]
    o["all_hist_ms"] = None if (not hs or None in hs) else (max(hs) - tr) / 1000
    # switch: from switch to newly viewed session current
    if sw:
        c = cdone(to)
        if c is None:
            o["switch_ms"] = None
        else:
            o["switch_ms"] = (current_time(max(c, sw), pieces[to], arr[to], end_t) - sw) / 1000
            o["switch_catch_ms"] = (max(c, sw) - sw) / 1000
            o["switch_catch_done_before"] = c < sw
        swe = next((e for e in s if e.get("k") == "switch"), None)
        o["switch_mid"] = swe["mid"] if swe else None
    # bytes
    sr = relay["send_to_recv"]
    o["bytes_total"] = sr["bytes_in"]
    if meta["scenario"] == "reconnect":
        first = relay["first_pkt_us"]
        k = int(round((tr - first) / 1e6))
        o["bytes_after"] = sum(sr["per_sec_bytes_in"][k:])
        o["bytes_10s"] = sum(sr["per_sec_bytes_in"][k:k + 10])
    else:
        o["bytes_after"] = sr["bytes_in"]
    o["relay_late_p99_ms"] = sr["overshoot_us_p99"] / 1000
    o["relay_late_max_ms"] = sr["overshoot_us_max"] / 1000
    o["drops"] = (sr["drop_loss"], sr["drop_queue"], sr["drop_blackout"])
    o["tr_minus_first_s"] = (tr - relay["first_pkt_us"]) / 1e6
    clo = next((e for e in s if e.get("k") == "closed"), None)
    o["sender_lost_pkts"] = clo["stats"]["lost_packets"] if clo else None
    return o


def f(x, n=0):
    return "-" if x is None else ("%." + str(n) + "f") % x


def med(v):
    v = [x for x in v if x is not None]
    return statistics.median(v) if v else None


def rng(v, n=0):
    v = [x for x in v if x is not None]
    if not v:
        return "-"
    return "%s (%s..%s)" % (f(statistics.median(v), n), f(min(v), n), f(max(v), n))


ORDER = ["EQUAL", "PRIO", "SCHED", "SCHED+DG", "STATUS", "SWITCH-leave", "SWITCH-reset", "SWITCHE-leave", "SWITCHE-reset", "ALONE-S", "ALONE-DG"]


def main():
    root = sys.argv[1]
    runs = []
    for d in sorted(glob.glob(os.path.join(root, "*", "*", "*", "run*"))):
        try:
            o = one(d)
        except Exception as e:
            print("skip", d, repr(e), file=sys.stderr)
            continue
        if o is None:
            print("excluded (no final):", d, file=sys.stderr)
            continue
        runs.append(o)
    json.dump([{k: v for k, v in o.items() if k not in ("f_delays", "b_delays", "f_phase")} for o in runs], open(os.path.join(root, "runs.json"), "w"), indent=0)
    cells = {}
    for o in runs:
        cells.setdefault((o["scen"], o["link"]), {}).setdefault("%s-%s" % (o["treat"], o["cc"]), []).append(o)
    for (scen, link) in sorted(cells):
        print("\n### %s, %s\n" % (scen, link))
        print("Per-run values: median (min..max) over runs. F live pooled over runs. Times in ms from the link returning (T_r).\n")
        print("| treatment | runs ok | F catch-up done | F current | F live median / p99 / worst (pooled) | F live p99 per run | F stalled >250 ms, ms per run | background current, last of B1..B5 | background live median / p99 (pooled) | F history done | all history done | switch: new view current after | bytes after T_r (MB) | bytes in first 10 s after T_r (MB) | exactly once | load |")
        print("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|")
        keys = sorted(cells[(scen, link)], key=lambda k: (k.endswith("cubic"), ORDER.index(k.rsplit("-", 1)[0]) if k.rsplit("-", 1)[0] in ORDER else 99))
        for k in keys:
            rs = sorted(cells[(scen, link)][k], key=lambda o: o["rep"])
            fd = [x for o in rs for x in o["f_delays"]]
            bdl = [x for o in rs for x in o["b_delays"]]
            bg_cur = []
            for o in rs:
                v = [o["current_ms"][i] for i in range(1, 6)]
                bg_cur.append(None if (None in v or o["treat"] == "STATUS") else max(v))
            sw = [o.get("switch_ms") for o in rs]
            print("| %s | %d/%d | %s | %s | %s / %s / %s | %s | %s | %s | %s / %s | %s | %s | %s | %s | %s | %d/%d | %s |" % (
                k, sum(1 for o in rs if o["all_ok"]), len(rs),
                rng([o["catch_ms"][0] for o in rs]), rng([o["current_ms"][0] for o in rs]),
                f(pct(fd, .5)), f(pct(fd, .99)), f(max(fd) if fd else None),
                " ".join(f(pct(o["f_delays"], .99)) for o in rs),
                " ".join(f(o["f_stall_ms"]) for o in rs),
                rng(bg_cur), f(pct(bdl, .5)), f(pct(bdl, .99)),
                rng([o["f_hist_ms"] for o in rs]), rng([o["all_hist_ms"] for o in rs]),
                rng(sw) if any(x is not None for x in sw) else "-",
                rng([o["bytes_after"] / 1e6 for o in rs], 2),
                rng([o["bytes_10s"] / 1e6 if o.get("bytes_10s") is not None else None for o in rs], 2),
                sum(1 for o in rs if o["exactly_once"]), len(rs),
                "%.1f..%.1f" % (min(min(o["load"]) for o in rs), max(max(o["load"]) for o in rs))))


if __name__ == "__main__":
    main()
