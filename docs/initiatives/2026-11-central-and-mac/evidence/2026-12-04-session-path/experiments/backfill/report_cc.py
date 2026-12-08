#!/usr/bin/env python3
"""Congestion-control series on L5 (and L4 sanity). Usage: report_cc.py <series>"""
import json, os, sys, statistics as st
from analyze_bf import pct, OUT
from report_bf import matched, f, rng

series = sys.argv[1]
runs = json.load(open(os.path.join(OUT, series, "runs.json")))
CTL = {"bbr": "bbr-control", "bbr-pace-lo": "bbr-control", "unpaced": "control"}
NAMES = {"control": "Cubic, live alone", "bbr-control": "BBR, live alone", "bbr": "BBR + 0.5 MB unpaced",
         "bbr-pace-lo": "BBR + 0.5 MB paced 64 KiB/s", "unpaced": "Cubic + 0.5 MB unpaced (reference)"}


def silence(r):
    j = json.load(open(os.path.join(r["dir"], "relay.json")))
    best = cur = 0
    for x in j["send_to_recv"]["per_sec_pkts"]:
        cur = cur + 1 if x <= 2 else 0
        best = max(best, cur)
    return best, j["send_to_recv"]["drop_loss"] / max(1, j["send_to_recv"]["pkts_in"]) * 100


print("| link | cell | runs ok / run | live median ms pooled (per-run range) | p99 pooled (per-run range) | worst | longest arrival gap ms (per-run range) | Δ median vs own control: pooled / median per run / runs within 50 ms | Δ p99 vs own control (median per run) | first 100 KB s median (range) | all history s median (range) | longest near-silent stretch from far side, s (max) | far-side loss % median |")
print("|---|---|---|---|---|---|---|---|---|---|---|---|---|")
for link in ["L5", "L4"]:
    for t in ["control", "bbr-control", "bbr", "bbr-pace-lo", "unpaced"]:
        allr = [r for r in runs if r["link"] == link and r["treatment"] == t]
        if not allr:
            continue
        ok = [r for r in allr if not r.get("bad") and not r["errors"] and not r["timed_out"]]
        dl = [x for r in ok for x in r["dl"]]
        sil = [silence(r) for r in allr]
        delta = "-"
        dp99 = "-"
        if t in CTL:
            ctl = {r["rep"]: r for r in runs if r["link"] == link and r["treatment"] == CTL[t] and not r.get("bad")}
            cdl, dmed, dp = [], [], []
            for r in ok:
                d, _ = matched(ctl[r["rep"]], r["window_s"])
                cdl += d
                dmed.append(r["d_median"] - pct(d, 0.5))
                dp.append(r["d_p99"] - pct(d, 0.99))
            delta = "%+.0f / %+.0f / %d of %d" % (pct(dl, .5) - pct(cdl, .5), st.median(dmed), sum(1 for x in dmed if x <= 50), len(dmed))
            dp99 = "%+.0f" % st.median(dp)
        h100 = [r["hist_100k_s"] for r in ok if r.get("hist_100k_s") is not None]
        hall = [r["hist_all_s"] for r in ok if r.get("hist_all_s") is not None]
        print("| %s | %s | %d / %d | %s (%s) | %s (%s) | %s | %s | %s | %s | %s | %s | %d | %.1f |" % (
            link, NAMES[t], len(ok), len(allr), f(pct(dl, .5)), rng([r["d_median"] for r in ok]), f(pct(dl, .99)), rng([r["d_p99"] for r in ok]),
            f(max(dl)), rng([r["max_gap_ms"] for r in ok]), delta, dp99,
            ("%s (%s)" % (f(st.median(h100), 2), rng(h100, 2))) if h100 else "-", ("%s (%s)" % (f(st.median(hall), 2), rng(hall, 2))) if hall else "-",
            max(s[0] for s in sil), st.median(s[1] for s in sil)))
bad = [r for r in runs if r.get("bad") or r["errors"] or r["timed_out"]]
print("\nbad runs:", [(r["link"], r["treatment"], r["rep"], r.get("bad"), r["errors"][:1]) for r in bad])
loads = [r["load_before"] for r in runs] + [r["load_after"] for r in runs]
print("load 1-min %.1f..%.1f" % (min(loads), max(loads)))
