#!/usr/bin/env python3
"""Per-run metrics for the backfill experiment. Usage: analyze_bf.py <series> -> writes <OUT>/<series>/runs.json and prints a summary."""
import glob, json, os, sys

OUT = "/private/tmp/claude-501/research-2026-12-04/exp-backfill/out"


def pct(v, p):
    if not v:
        return None
    v = sorted(v)
    return v[min(len(v) - 1, int(round((len(v) - 1) * p)))]


def load(path):
    out = []
    for line in open(path):
        line = line.strip()
        if line:
            try:
                out.append(json.loads(line))
            except Exception:
                pass
    return out


def run_metrics(d):
    meta = json.load(open(os.path.join(d, "meta.json")))
    R = load(os.path.join(d, "recv.jsonl"))
    S = load(os.path.join(d, "send.jsonl"))
    relay = json.load(open(os.path.join(d, "relay.json"))) if os.path.exists(os.path.join(d, "relay.json")) else {}
    ev = {}
    live = []
    for e in R:
        if e["k"] == "l":
            live.append(e)
        else:
            ev.setdefault(e["k"], e)
    m = dict(link=meta["link"], size=meta["size"], treatment=meta["treatment"], rep=meta["rep"], load_before=meta["load_before"][0],
             load_after=meta["load_after"][0], timed_out=meta["timed_out"], dir=d)
    errs = [e for e in R + S if e["k"] in ("fatal", "stream_err", "conn_err")]
    m["errors"] = [e.get("e") for e in errs]
    t_req = ev.get("req", {}).get("t")
    if t_req is None:
        m["bad"] = "no req"
        return m
    if meta["treatment"].endswith("control"):
        t_end = t_req + 15_000_000
    else:
        if "hist_done" not in ev:
            m["bad"] = "no hist_done"
            return m
        t_end = ev["hist_done"]["t"]
        m["hist_all_s"] = (t_end - t_req) / 1e6
        m["hist_100k_s"] = (ev["h100k"]["t"] - t_req) / 1e6 if "h100k" in ev else None
    m["window_s"] = (t_end - t_req) / 1e6
    seqs = sorted(e["seq"] for e in live)
    m["live_count"] = len(live)
    m["live_missing"] = (seqs[-1] + 1 - len(set(seqs))) if seqs else None
    before = [(e["r"] - e["p"]) / 1000 for e in live if e["p"] < t_req - 200_000 and e["p"] > t_req - 1_800_000]
    during = sorted(live, key=lambda e: e["seq"])
    win = [e for e in during if t_req <= e["p"] <= t_end]
    dl = [(e["r"] - e["p"]) / 1000 for e in win]
    m["before_median"] = pct(before, 0.5)
    m["n_during"] = len(dl)
    m["d_median"] = pct(dl, 0.5)
    m["d_p99"] = pct(dl, 0.99)
    m["d_worst"] = max(dl) if dl else None
    # longest gap between consecutive live arrivals (by receive time) inside [t_req, t_end + 0], for pieces received in window
    rts = sorted(e["r"] for e in live if t_req <= e["r"] <= max(t_end, t_req + 1))
    gaps = [(b - a) / 1000 for a, b in zip(rts, rts[1:])]
    m["max_gap_ms"] = max(gaps) if gaps else None
    # same for production gaps (what the producer did)
    pts = sorted(e["p"] for e in live if t_req <= e["p"] <= max(t_end, t_req + 1))
    pg = [(b - a) / 1000 for a, b in zip(pts, pts[1:])]
    m["max_prod_gap_ms"] = max(pg) if pg else None
    m["share_late_10ms"] = (sum(1 for x in dl if x > m["before_median"] + 10) / len(dl)) if dl and m["before_median"] is not None else None
    sd = relay.get("send_to_recv", {})
    m["relay_queue_drops"] = sd.get("drop_queue")
    m["relay_loss_drops"] = sd.get("drop_loss")
    m["relay_late_p99_ms"] = sd.get("overshoot_us_p99", 0) / 1000 if sd else None
    m["relay_late_max_ms"] = sd.get("overshoot_us_max", 0) / 1000 if sd else None
    for e in S:
        if e["k"] == "live_done":
            m["max_live_write_block_ms"] = e["max_live_write_block_us"] / 1000
        if e["k"] == "closed":
            m["sender_lost_pkts"] = e["stats"]["lost_packets"]
    m["dl"] = dl
    if meta["treatment"].endswith("control"):
        m["rel"] = [((e["p"] - t_req) / 1e6, (e["r"] - e["p"]) / 1000, (e["r"] - t_req) / 1e6) for e in live if e["p"] >= t_req]
    return m


def main():
    series = sys.argv[1]
    runs = []
    for d in sorted(glob.glob(os.path.join(OUT, series, "*", "*", "*", "rep*"))):
        if os.path.exists(os.path.join(d, "meta.json")):
            runs.append(run_metrics(d))
    json.dump(runs, open(os.path.join(OUT, series, "runs.json"), "w"))
    for m in runs:
        print("%s s%-8d %-9s r%d bad=%s err=%s win=%.2fs n=%s before=%s med=%s p99=%s worst=%s gap=%s/%s 100k=%s all=%s qdrop=%s lost=%s load=%.1f" % (
            m["link"], m["size"], m["treatment"], m["rep"], m.get("bad"), len(m["errors"]), m.get("window_s", 0), m.get("n_during"),
            f(m.get("before_median")), f(m.get("d_median")), f(m.get("d_p99")), f(m.get("d_worst")), f(m.get("max_gap_ms")), f(m.get("max_prod_gap_ms")),
            f(m.get("hist_100k_s"), 3), f(m.get("hist_all_s"), 2), m.get("relay_queue_drops"), m.get("sender_lost_pkts"), m["load_before"]))


def f(x, n=1):
    return "-" if x is None else ("%." + str(n) + "f") % x


if __name__ == "__main__":
    main()
