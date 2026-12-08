#!/usr/bin/env python3
"""Per-run measures for the carrier comparison, from raw logs only.
Usage: analyze_carrier.py <series dir> [...] --out runs.jsonl
Coverage: a source revision (session, part, end offset, write time) is covered at the first gateway apply ("ap"/"ab")
whose applied length for that part reaches its end offset. Revisions never covered are CENSORED (kept, ranked as
infinite in percentiles). Window: revisions written from 1 s after production start to the end of production."""
import bisect, glob, json, math, os, sys
from multiprocessing import Pool

THR = 250_000
HOLD = 2_000_000


def jl(p):
    out = []
    if os.path.exists(p):
        with open(p) as f:
            for line in f:
                line = line.strip()
                if line:
                    try: out.append(json.loads(line))
                    except Exception: pass
    return out


def pct(v, p):
    """v may contain math.inf (censored)."""
    if not v: return None
    s = sorted(v)
    i = min(len(s) - 1, max(0, math.ceil(p * len(s)) - 1))
    return s[i]


def cover(revs, applies, t_end):
    """revs [(key, e, t)], applies {key: ([t...], [runmax...])} -> [(t_write, t_cover or None)]"""
    out = []
    for key, e, t in revs:
        a = applies.get(key)
        tc = None
        if a:
            j = bisect.bisect_left(a[1], e)
            if j < len(a[1]): tc = a[0][j]
        out.append((t, tc))
    return out


def behind_intervals(cv, t_end):
    iv = sorted([t + THR, (tc if tc is not None else t_end)] for t, tc in cv if (tc if tc is not None else t_end) - t > THR)
    out = []
    for a, b in iv:
        if out and a <= out[-1][1]: out[-1][1] = max(out[-1][1], b)
        else: out.append([a, b])
    return out


def build_applies(evs):
    d = {}
    for t, key, ln in sorted(evs):
        ts, rm = d.setdefault(key, ([], []))
        m = max(ln, rm[-1]) if rm else ln
        ts.append(t); rm.append(m)
    return d


def run_measures(d):
    meta = json.load(open(os.path.join(d, "meta.json"))) if os.path.exists(os.path.join(d, "meta.json")) else {}
    S = jl(os.path.join(d, "send.jsonl")); R = jl(os.path.join(d, "recv.jsonl"))
    try: relay = json.load(open(os.path.join(d, "relay.json")))
    except Exception: relay = {}
    r = {"dir": d, "link": meta.get("link"), "cell": meta.get("cell"), "arm": meta.get("arm"), "seed": meta.get("seed"),
         "load_before": (meta.get("load_before") or [None])[0], "load_after": (meta.get("load_after") or [None])[0], "timed_out": meta.get("timed_out")}
    plan = next((e for e in S if e.get("k") == "plan"), None)
    fin = next((e for e in R if e.get("k") == "final"), None)
    if not plan or not fin:
        r["broken"] = True; r["hard_fail"] = ["no plan or no final"]
        return r
    start_w = plan["start_w"]
    p0 = [e for e in S if e.get("k") == "p" and e["s"] == 0]
    prod_end = max(e["t"] for e in p0) if p0 else start_w
    t_end = fin["t"]
    w0, w1 = start_w + 1_000_000, prod_end
    win_s = (w1 - w0) / 1e6
    r["window_s"] = round(win_s, 2)
    # session 0
    ap0 = build_applies([(e["t"], e["pt"], e["len"]) for e in R if e.get("k") == "ap"])
    revs0 = [(e["pt"], e["e"], e["t"]) for e in p0 if w0 <= e["t"] <= w1]
    cv0 = cover(revs0, ap0, t_end)
    lat0 = [(tc - t) if tc is not None else math.inf for t, tc in cv0]
    r["n_rev"] = len(lat0); r["censored"] = sum(1 for x in lat0 if x == math.inf)
    for q, nm in ((0.5, "p50"), (0.99, "p99"), (1.0, "max")):
        v = pct(lat0, q); r[nm] = None if v is None else (v / 1000 if v != math.inf else "censored")
    # quiet tail: the last revision before each quiet-but-open phase (next revision of the same part >= 0.9 s later)
    tails = []
    for i, (key, e, t) in enumerate(revs0):
        if i + 1 < len(revs0) and revs0[i + 1][0] == key and revs0[i + 1][2] - t >= 900_000:
            tails.append(lat0[i])
    r["tail_n"] = len(tails)
    v = pct(tails, 0.5); r["tail_med"] = None if v is None else (v / 1000 if v != math.inf else "censored")
    v = pct(tails, 1.0); r["tail_max"] = None if v is None else (v / 1000 if v != math.inf else "censored")
    bi0 = behind_intervals(cv0, t_end)
    beh = sum(min(b, w1 + THR) - max(a, w0) for a, b in bi0 if b > w0 and a < w1 + THR)
    r["behind_ms_per20s"] = round(beh / 1000 * 20 / win_s, 1) if win_s > 0 else None
    # sessions 1..3 (six-session cells)
    pb = [e for e in S if e.get("k") == "p" and e["s"] != 0]
    if pb:
        apb = build_applies([(e["t"], e["s"], e["len"]) for e in R if e.get("k") == "ab"])
        revb = [(e["s"], e["e"], e["t"]) for e in pb if w0 <= e["t"] <= w1]
        cvb = cover(revb, apb, t_end)
        latb = [(tc - t) if tc is not None else math.inf for t, tc in cvb]
        r["bg_censored"] = sum(1 for x in latb if x == math.inf)
        bb = []
        for ss in (1, 2, 3):
            cvs = [c for (k, _, _), c in zip(revb, cvb) if k == ss]
            bis = behind_intervals(cvs, t_end)
            bb.append(sum(min(b, w1 + THR) - max(a, w0) for a, b in bis if b > w0 and a < w1 + THR) / 1000 * 20 / win_s)
        r["bg_behind_ms_per20s"] = round(sum(bb) / 3, 1)
        v = pct(latb, 0.5); r["bg_p50"] = v / 1000 if v not in (None, math.inf) else v
        v = pct(latb, 0.99); r["bg_p99"] = v / 1000 if v not in (None, math.inf) else ("censored" if v == math.inf else None)
    # commands and pages
    cw = [e["wait_us"] / 1000 for e in R if e.get("k") == "cmd"]
    r["cmd_n"] = len(cw); r["cmd_p50"] = pct(cw, 0.5); r["cmd_p99"] = pct(cw, 0.99); r["cmd_max"] = pct(cw, 1.0)
    pw = [e["wait_us"] / 1000 for e in R if e.get("k") == "page_wait"]
    if pw:
        r["page_n"] = len(pw); r["page_p50"] = pct(pw, 0.5); r["page_p99"] = pct(pw, 0.99); r["page_max"] = pct(pw, 1.0)
        r["page_over100"] = sum(1 for x in pw if x > 100)
    # outage recovery in three parts
    ret = relay.get("blackout_end_us") or 0
    if ret:
        rxI = next((e["t"] for e in S if e.get("k") == "rx_I" and e.get("g") == 2), None)
        r["ret_to_focus_ms"] = (rxI - ret) / 1000 if rxI else None
        if rxI:
            fu = next((e["t"] for e in sorted((e for e in R if e.get("k") == "ap"), key=lambda e: e["t"])
                       if e["t"] > rxI and (e.get("th", 0) >= rxI or e["src"] == "W")), None)
            r["focus_to_useful_ms"] = (fu - rxI) / 1000 if fu else None
            # everything written before the focus reached the machine is covered (negative: already covered before)
            pf = [tc for t, tc in cover([(e["pt"], e["e"], e["t"]) for e in p0 if e["t"] < rxI], ap0, t_end)]
            r["focus_to_caught_up_ms"] = (max(pf) - rxI) / 1000 if pf and None not in pf else "censored"
        pre = [tc for t, tc in cover([(e["pt"], e["e"], e["t"]) for e in p0 if e["t"] < ret], ap0, t_end)]
        r["ret_to_backlog_covered_ms"] = (max(pre) - ret) / 1000 if pre and None not in pre else "censored"
        # within 250 ms and stays so for 2 s
        allbi = behind_intervals(cover([(e["pt"], e["e"], e["t"]) for e in p0], ap0, t_end), t_end)
        T = ret
        for a, b in allbi:
            if b <= T: continue
            if a < T + HOLD: T = max(T, b)
            else: break
        r["ret_to_within250_hold2s_ms"] = (T - ret) / 1000 if T + HOLD <= t_end else "censored"
        r["blackout_start_us"] = relay.get("blackout_start_us")
    # carrier accounting
    cnt = next((e for e in S if e.get("k") == "cnt"), {})
    for k in ("previews", "pv_delta", "pv_oldest", "pv_newest", "oversize", "nobase", "repairs_sent", "rep_tail", "credit_stall_ticks", "cap_stall_ticks",
              "replaced_unsent", "gate_events", "gated_ticks", "gated_us", "resets_expire", "reset_bytes_expire", "resets_focus", "dg_ok", "dg_err", "dg_bytes",
              "peak_outstanding", "peak_appq", "peak_dgocc", "lossmarks"):
        r[k] = cnt.get(k)
    dh = next((e for e in S if e.get("k") == "dghist_cnt"), None)
    if dh:
        r["dg_ok"] = dh["sent"] + dh["repeats"]; r["gate_events"] = (r.get("gate_events") or 0) + dh["gate_events"]
        r["gated_ticks"] = (r.get("gated_ticks") or 0) + dh["gated_ticks"]; r["lossmarks"] = dh["lossmarks"]
    sd = next((e for e in S if e.get("k") == "sched_done"), {})
    r["bytes"] = sd.get("bytes", {})
    cl = next((e for e in S if e.get("k") == "closed"), None)
    if cl:
        st = cl["stats"]
        r["udp_tx_bytes"] = st["udp_tx_bytes"]; r["lost_bytes"] = st["lost_bytes"]; r["lost_packets"] = st["lost_packets"]
        r["dg_tx_frames"] = st["frame_tx_datagram"]
    rej = fin.get("rej", {}); acc = fin.get("acc", {})
    r["rej"] = rej; r["acc"] = acc
    dsrc = "H" if r["arm"] == "d-hist" else "D"
    r["dg_arrived"] = sum(v for k, v in list(rej.items()) + list(acc.items()) if k.startswith(dsrc + ":"))
    if r.get("dg_ok") is not None and r.get("dg_tx_frames") is not None:
        r["dg_dropped_in_quinn"] = r["dg_ok"] - r["dg_tx_frames"]
    # relay
    dn = relay.get("send_to_recv", {})
    r["relay_drop_queue"] = dn.get("drop_queue"); r["relay_q_peak"] = dn.get("q_peak"); r["relay_drop_ctl"] = dn.get("drop_ctl")
    r["relay_drop_loss"] = dn.get("drop_loss")
    q10 = dn.get("q10") or []
    if q10:
        r["relay_q_p99"] = pct(q10, 0.99)
    # hard failures
    hf = []
    if not fin.get("conv"): hf.append("no final convergence")
    for k in ("bad", "wrong_target", "dup_fact", "gap_fact", "hash_bad", "cmd_dup", "commits_bad", "page_bad"):
        if fin.get(k): hf.append("%s=%s" % (k, fin[k]))
    if fin.get("cmds_answered") != fin.get("cmds_sent"): hf.append("commands unanswered %s/%s" % (fin.get("cmds_answered"), fin.get("cmds_sent")))
    if r["link"] == "deep" and (r.get("relay_drop_queue") or 0) > 0: hf.append("deep queue overflow (%d drops)" % r["relay_drop_queue"])
    if meta.get("timed_out"): hf.append("timed out")
    r["hard_fail"] = hf
    return r


def main():
    a = sys.argv[1:]
    out = a[a.index("--out") + 1] if "--out" in a else None
    roots = [x for i, x in enumerate(a) if x != "--out" and (i == 0 or a[i - 1] != "--out")]
    dirs = []
    for root in roots:
        dirs += sorted(os.path.dirname(p) for p in glob.glob(os.path.join(root, "**", "meta.json"), recursive=True))
    with Pool(8) as pool:
        res = pool.map(run_measures, dirs)
    if out:
        with open(out, "w") as f:
            for r in res: f.write(json.dumps(r) + "\n")
    for r in res:
        print(r["link"], r["cell"], r["arm"], r["seed"], "p50", r.get("p50"), "p99", r.get("p99"), "cens", r.get("censored"), "behind", r.get("behind_ms_per20s"),
              "cmd99", r.get("cmd_p99"), "page99", r.get("page_p99"), "hf", r.get("hard_fail"))


if __name__ == "__main__":
    main()
