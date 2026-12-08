#!/usr/bin/env python3
"""Tables for the DG / BBR follow-up series. Cell: median / p99 / worst [stalls>100/stalls>250 summed over runs] wire B per text B.
Marker before p99 vs S-cubic: < every run's p99 below S-cubic's lowest; > above its highest; ~ overlap."""
import glob, json, os, sys, statistics
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from analyze import run_metrics, cell, pct
from phone import one as phone_one

out = sys.argv[1]
SER = sys.argv[2] if len(sys.argv) > 2 else "dg"
WAYS = ["S-cubic", "S-bbr", "DG128-cubic", "DG128-bbr", "DGR128-cubic", "DGR128-bbr", "DG256-cubic", "DG256-bbr"] if SER == "dg" else \
       ["S-cubic", "C50-cubic", "CA-cubic", "CA-bbr", "DGA-cubic", "DGA-bbr"]
f = lambda x: "-" if x is None else "%.0f" % x
cells, extra = {}, {}
for d in sorted(glob.glob(os.path.join(out, SER, "*", "*", "run*"))):
    m = run_metrics(d, 0)
    if not m["final"] and not m["delays"]:
        print("excluded:", d, file=sys.stderr); continue
    cells.setdefault((m["cond"], m["way"]), []).append(m)
    s = [json.loads(l) for l in open(os.path.join(d, "send.jsonl")) if '"closed"' in l or '"dg_stats"' in l or '"adapt_stats"' in l]
    st = next((x for x in s if x.get("k") == "closed"), None)
    dgs = next((x for x in s if x.get("k") in ("dg_stats", "adapt_stats")), None)
    e = extra.setdefault((m["cond"], m["way"]), {"cwnd": [], "lost": [], "sent": [], "dg": [], "rep": [], "reason": []})
    if st:
        e["cwnd"].append(st["stats"]["cwnd"]); e["lost"].append(st["stats"]["lost_packets"]); e["sent"].append(st["stats"]["sent_packets"])
        e["reason"].append(st["reason"][:12])
    if dgs:
        e["dg"].append(dgs.get("sent", dgs.get("dgs"))); e["rep"].append(dgs["repeats"])
        if "tick_med" in dgs:
            e.setdefault("tick", []).append("%d/%d/%d" % (dgs["tick_min"], dgs["tick_med"], dgs["tick_max"]))
    if m["cond"].startswith("phone"):
        p = phone_one(d)
        if p:
            e.setdefault("phone", []).append(p)
res = {k: cell(v) for k, v in cells.items()}
json.dump({"%s|%s" % k: v for k, v in res.items()}, open(os.path.join(out, SER + "-cells.json"), "w"), indent=0)
conds = sorted(set(k[0] for k in cells))
def mark(c, s):
    if c is s or not c["run_p99"] or not s["run_p99"]:
        return ""
    if max(c["run_p99"]) < min(s["run_p99"]): return "<"
    if min(c["run_p99"]) > max(s["run_p99"]): return ">"
    return "~"
print("| way | " + " | ".join(conds) + " |")
print("|---|" + "---|" * len(conds))
for w in WAYS:
    row = []
    for c in conds:
        x = res.get((c, w)); s = res.get((c, "S-cubic"))
        if not x: row.append("-"); continue
        row.append("%s / %s%s / %s [%d/%d] %.1f" % (f(x["median"]), mark(x, s), f(x["p99"]), f(x["worst"]),
                   sum(x["stall100_per_run"]), sum(x["stall250_per_run"]), x["wire"]))
    print("| %s | %s |" % (w, " | ".join(row)))
print("\nper-run p99 (ms):\n")
for c in conds:
    for w in WAYS:
        x = res.get((c, w))
        if x:
            e = extra[(c, w)]
            print("%s %s: p99 %s | worst %s | runs %d | strings ok %d | pkts/s %.0f | end cwnd %s | lost/sent %s | dg sent %s repeats %s | close %s | tick min/med/max %s | load %s" % (
                c, w, " ".join(f(v) for v in x["run_p99"]), " ".join(f(v) for v in x["run_worst"]), x["runs"], x["string_ok"], x["pps"],
                e["cwnd"], ["%d/%d" % (a, b) for a, b in zip(e["lost"], e["sent"])], e["dg"], e["rep"], sorted(set(e["reason"])), e.get("tick", "-"), x["load"]))
print("\nphone: stalls >250 ms outside the outage (count per run, total ms), catch-up after link returns, lag back to <=250 ms; delays outside outage+recovery\n")
print("| cond | way | stalls>250 outside outage per run (total ms) | catch-up ms per run | lag<=250 ms per run | out: median / p99 / worst |")
print("|---|---|---|---|---|---|")
for c in conds:
    if not c.startswith("phone"): continue
    for w in WAYS:
        ps = extra.get((c, w), {}).get("phone")
        if not ps: continue
        ao = [v for p in ps for v in p["delays_out"]]
        print("| %s | %s | %s (%s) | %s | %s | %s / %s / %s |" % (c, w, " ".join(str(p["s250_out"]) for p in ps), f(sum(p["s250_out_ms"] for p in ps)),
              " ".join(f(p["catchup_ms"]) for p in ps), " ".join(f(p["lag250_back_ms"]) for p in ps), f(pct(ao, .5)), f(pct(ao, .99)), f(max(ao) if ao else None)))
