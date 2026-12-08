#!/usr/bin/env python3
"""Phone-profile analysis: same measures as analyze.py plus outage recovery and stalls outside the outage."""
import bisect, glob, json, os, sys, statistics
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from analyze import load_jsonl, merge, pct

def one(d):
    s = load_jsonl(os.path.join(d, "send.jsonl")); r = load_jsonl(os.path.join(d, "recv.jsonl"))
    relay = json.load(open(os.path.join(d, "relay.json"))); meta = json.load(open(os.path.join(d, "meta.json")))
    fin = next((e for e in r if e.get("k") == "final"), None)
    if not fin:
        return None
    pieces = [(e["e"], e["t"]) for e in s if e.get("k") == "p"]
    ev = sorted((e["t"], e["n"]) for e in r if e.get("k") == "v" and e["v"] == 0)
    ns = [n for _, n in ev]; ts = [t for t, _ in ev]
    bs, be = relay["blackout_start_us"], relay["blackout_end_us"]
    shown = []
    for e, t in pieces:
        j = bisect.bisect_left(ns, e)
        shown.append(ts[j] if j < len(ns) else None)
    end_t = fin["t"]
    delays = [(sh - t) / 1000 for (e, t), sh in zip(pieces, shown) if sh is not None]
    never = sum(1 for x in shown if x is None)
    out = {"way": meta["way"], "cond": meta["cond"], "load": meta["load_before"][0], "delays": delays, "never": never,
           "string_ok": fin["string_ok"], "relay_late_max": relay["send_to_recv"]["overshoot_us_max"] / 1000}
    # outage-free delays: pieces produced and shown entirely outside [bs, recovery]
    for X in (100, 250):
        iv = merge([[t + X * 1000, (sh if sh is not None else end_t)] for (e, t), sh in zip(pieces, shown) if (sh if sh is not None else end_t) - t > X * 1000])
        out["s%d_all" % X] = len(iv)
        outside = [b - a for a, b in iv if b < bs or a > be]
        out["s%d_out" % X] = len(outside)
        out["s%d_out_ms" % X] = sum(outside) / 1000
        out["s%d_out_longest" % X] = max(outside) / 1000 if outside else 0
        if X == 250:
            # first moment at or after link return when lag <= 250 ms
            t = be
            for a, b in iv:
                if a <= t < b:
                    t = b
            out["lag250_back_ms"] = (t - be) / 1000
    before = [sh for (e, t), sh in zip(pieces, shown) if t < be]
    out["catchup_ms"] = (max(x if x is not None else end_t for x in before) - be) / 1000 if before else None
    rec_end = be + (out["catchup_ms"] or 0) * 1000
    out["delays_out"] = [(sh - t) / 1000 for (e, t), sh in zip(pieces, shown) if sh is not None and (sh < bs or t > rec_end)]
    text = pieces[-1][0]; dur = (pieces[-1][1] - pieces[0][1]) / 1e6
    out["wire"] = relay["send_to_recv"]["bytes_in"] / text
    out["pps"] = relay["send_to_recv"]["pkts_in"] / dur
    out["drops"] = (relay["send_to_recv"]["drop_loss"], relay["send_to_recv"]["drop_queue"], relay["send_to_recv"]["drop_blackout"])
    out["loss_frac"] = relay["send_to_recv"]["drop_loss"] / max(1, relay["send_to_recv"]["pkts_in"])
    return out

def f(x, n=0):
    return "-" if x is None else ("%." + str(n) + "f") % x

def main():
    out = sys.argv[1]
    SER = sys.argv[2] if len(sys.argv) > 2 else "phone"
    cells = {}
    for d in sorted(glob.glob(os.path.join(out, SER, "*", "*", "run*"))):
        try:
            m = one(d)
        except Exception as e:
            print("skip", d, e, file=sys.stderr); continue
        if m is None:
            print("excluded (no final):", d, file=sys.stderr); continue
        cells.setdefault((m["cond"], m["way"]), []).append(m)
    json.dump({"%s|%s" % k: [{kk: vv for kk, vv in r.items() if kk not in ("delays", "delays_out")} for r in v] for k, v in cells.items()},
              open(os.path.join(out, SER + "-runs.json"), "w"), indent=0)
    for cond in sorted(set(k[0] for k in cells)):
        print("\n#### %s\n" % cond)
        print("| way | runs | median | p99 | worst | outside outage+recovery: median / p99 / worst (per-run p99) | per-run p99 | stalls>250 outside outage, per run (total ms) | stalls>100 outside outage per run | catch-up after link returns, ms per run | lag back to <=250 ms, ms per run | wire B/text B | pkts/s | string ok | data loss share s->r | load |")
        print("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|")
        for w in ("S", "S-ack", "D256", "C50", "U256"):
            rs = cells.get((cond, w))
            if not rs: continue
            al = [x for r in rs for x in r["delays"]]
            ao = [x for r in rs for x in r["delays_out"]]
            oo = "%s / %s / %s (%s)" % (f(pct(ao, .5)), f(pct(ao, .99)), f(max(ao)), " ".join(f(pct(r["delays_out"], .99)) for r in rs))
            print("| %s | %d | %s | %s | %s | %s | %s | %s (%s) | %s | %s | %s | %.1f | %.0f | %d/%d | %s | %s |" % (
                w, len(rs), f(pct(al, .5)), f(pct(al, .99)), f(max(al)), oo,
                " ".join(f(pct(r["delays"], .99)) for r in rs),
                " ".join(str(r["s250_out"]) for r in rs), f(sum(r["s250_out_ms"] for r in rs)),
                " ".join(str(r["s100_out"]) for r in rs),
                " ".join(f(r["catchup_ms"]) for r in rs), " ".join(f(r["lag250_back_ms"]) for r in rs),
                statistics.median(r["wire"] for r in rs), statistics.median(r["pps"] for r in rs),
                sum(1 for r in rs if r["string_ok"]), len(rs),
                " ".join("%.3f" % r["loss_frac"] for r in rs), "/".join("%.0f" % r["load"] for r in rs)))


if __name__ == "__main__":
    main()
