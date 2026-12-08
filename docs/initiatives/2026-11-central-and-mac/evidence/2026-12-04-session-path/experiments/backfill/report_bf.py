#!/usr/bin/env python3
"""Aggregate runs.json into tables. Usage: report_bf.py <series>"""
import json, os, sys, statistics as st
from analyze_bf import pct, OUT

SIZES = [150000, 500000, 5500000, 18000000]
TREATS = ["control", "unpaced", "pace-lo", "pace-hi", "pull0", "pull20", "smallwin", "bbr"]
PACE = {"L1": ("1 MiB/s", "4 MiB/s"), "L2": ("256 KiB/s (25%)", "512 KiB/s (50%)"), "L3": ("64 KiB/s (25%)", "128 KiB/s (50%)"), "L4": ("1 MiB/s", "4 MiB/s"), "L5": ("64 KiB/s (25%)", "128 KiB/s (50%)")}


def f(x, n=1):
    return "-" if x is None else ("%." + str(n) + "f") % x


def rng(v, n=1):
    v = [x for x in v if x is not None]
    if not v:
        return "-"
    return "%s..%s" % (f(min(v), n), f(max(v), n))


def main():
    series = sys.argv[1]
    runs = json.load(open(os.path.join(OUT, series, "runs.json")))
    ok = [r for r in runs if not r.get("bad") and not r["errors"] and not r["timed_out"]]
    bad = [r for r in runs if r not in ok]
    print("runs %d ok %d bad %d" % (len(runs), len(ok), len(bad)))
    for r in bad:
        print("  BAD", r["link"], r["size"], r["treatment"], r["rep"], r.get("bad"), r["errors"][:2], r["timed_out"])
    loads = [r["load_before"] for r in runs] + [r["load_after"] for r in runs]
    print("load avg 1-min across runs: %.1f..%.1f median %.1f" % (min(loads), max(loads), st.median(loads)))
    print()
    print("| link | size | treatment | runs | live median ms (pooled; per-run range) | Δ median vs control | live p99 (pooled; per-run range) | Δ p99 | worst | longest arrival gap ms (per-run range) | first 100 KB s (median; range) | all history s (median; range) | relay queue drops (range) | live pieces in window (total) |")
    print("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|")
    for link in ["L4", "L1", "L2", "L3", "L5"]:
        for size in SIZES:
            ctl = [r for r in ok if r["link"] == link and r["size"] == size and r["treatment"] == "control"]
            ctl_all = [r for r in ok if r["link"] == link and r["treatment"] == "control"]
            cdl = [x for r in ctl for x in r["dl"]]
            cmed, cp99 = pct(cdl, 0.5), pct(cdl, 0.99)
            for t in TREATS:
                rs = [r for r in ok if r["link"] == link and r["size"] == size and r["treatment"] == t]
                if not rs:
                    continue
                dl = [x for r in rs for x in r["dl"]]
                med, p99 = pct(dl, 0.5), pct(dl, 0.99)
                name = t
                if t == "pace-lo":
                    name = "paced " + PACE[link][0]
                if t == "pace-hi":
                    name = "paced " + PACE[link][1]
                print("| %s | %s | %s | %d | %s; %s | %s | %s; %s | %s | %s | %s | %s; %s | %s; %s | %s | %d |" % (
                    link, "%.2f MB" % (size / 1e6), name, len(rs), f(med), rng([r["d_median"] for r in rs]),
                    "" if t == "control" else ("%+.1f" % (med - cmed) if med is not None and cmed is not None else "-"),
                    f(p99), rng([r["d_p99"] for r in rs]),
                    "" if t == "control" else ("%+.1f" % (p99 - cp99) if p99 is not None and cp99 is not None else "-"),
                    f(max(dl) if dl else None), rng([r["max_gap_ms"] for r in rs]),
                    f(st.median([r["hist_100k_s"] for r in rs if r.get("hist_100k_s") is not None]) if t != "control" else None, 3),
                    rng([r.get("hist_100k_s") for r in rs], 3),
                    f(st.median([r["hist_all_s"] for r in rs]) if t != "control" else None, 2), rng([r.get("hist_all_s") for r in rs], 2),
                    rng([r.get("relay_queue_drops") for r in rs], 0), len(dl)))




def matched(ctl_run, window_s):
    """Control samples produced in [t_req, t_req + min(window, 15 s)]; and the longest arrival gap there."""
    w = min(max(window_s, 0.0), 15.0)
    sel = [x for x in ctl_run["rel"] if x[0] <= w]
    dl = [x[1] for x in sel]
    rts = sorted(x[2] for x in ctl_run["rel"] if x[2] <= w)
    gaps = [(b - a) * 1000 for a, b in zip(rts, rts[1:])]
    return dl, (max(gaps) if gaps else None)


def matched_table(series):
    runs = json.load(open(os.path.join(OUT, series, "runs.json")))
    ok = [r for r in runs if not r.get("bad") and not r["errors"] and not r["timed_out"]]
    print("| link | size | treatment | runs | live median ms: treatment / matched control (Δ) | p99: treatment / matched control (Δ) | worst: treatment / matched control | per-run medians: treatment range / control range | per-run p99: treatment range / control range | longest arrival gap ms: treatment range / control range | inside control spread? | first 100 KB s median (range) | all history s median (range) | live pieces (treatment) |")
    print("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|")
    verdicts = []
    for link in ["L4", "L1", "L2", "L3", "L5"]:
        for size in SIZES:
            ctl = {r["rep"]: r for r in ok if r["link"] == link and r["size"] == size and r["treatment"] == "control"}
            for t in TREATS[1:]:
                rs = [r for r in ok if r["link"] == link and r["size"] == size and r["treatment"] == t and r["rep"] in ctl]
                if not rs:
                    continue
                dl = [x for r in rs for x in r["dl"]]
                cdl, cmeds, cp99s, cgaps = [], [], [], []
                for r in rs:
                    d, g = matched(ctl[r["rep"]], r["window_s"])
                    cdl += d
                    if d:
                        cmeds.append(pct(d, 0.5)); cp99s.append(pct(d, 0.99))
                    cgaps.append(g)
                med, p99, cmed, cp99 = pct(dl, 0.5), pct(dl, 0.99), pct(cdl, 0.5), pct(cdl, 0.99)
                tmeds = [r["d_median"] for r in rs if r["d_median"] is not None]
                tp99s = [r["d_p99"] for r in rs if r["d_p99"] is not None]
                inside = bool(dl and cmeds and pct(dl, 0.5) <= max(cmeds) and pct(dl, 0.99) <= max(cp99s))
                verdicts.append((link, size, t, inside))
                name = {"pace-lo": "paced " + PACE[link][0], "pace-hi": "paced " + PACE[link][1]}.get(t, t)
                h100 = [r["hist_100k_s"] for r in rs if r.get("hist_100k_s") is not None]
                hall = [r["hist_all_s"] for r in rs]
                print("| %s | %.2f MB | %s | %d | %s / %s (%s) | %s / %s (%s) | %s / %s | %s / %s | %s / %s | %s / %s | %s | %s (%s) | %s (%s) | %d |" % (
                    link, size / 1e6, name, len(rs), f(med), f(cmed), "%+.1f" % (med - cmed) if med is not None and cmed is not None else "-",
                    f(p99), f(cp99), "%+.1f" % (p99 - cp99) if p99 is not None and cp99 is not None else "-",
                    f(max(dl) if dl else None), f(max(cdl) if cdl else None),
                    rng(tmeds), rng(cmeds), rng(tp99s), rng(cp99s), rng([r["max_gap_ms"] for r in rs]), rng(cgaps),
                    "yes" if inside else "no", f(st.median(h100), 3) if h100 else "-", rng(h100, 3), f(st.median(hall), 2), rng(hall, 2), len(dl)))
    return verdicts


if __name__ == "__main__":
    if len(sys.argv) > 2 and sys.argv[2] == "matched":
        matched_table(sys.argv[1])
    else:
        main()
