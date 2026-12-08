#!/usr/bin/env python3
"""Compact tables: one per RTT and rate, way by loss. Reads <out>/matrix-cells-view0.json (and view1 for D-only views).
Cell: median / p99 / worst ms; [s] stalls >100 ms summed over runs; wire bytes per text byte.
p99 marker vs S in the same condition: '<' every run's p99 below S's lowest run p99; '>' every run above S's highest; '~' ranges overlap (inside the spread)."""
import json, sys, os
out = sys.argv[1]
c0 = json.load(open(os.path.join(out, "matrix-cells-view0.json")))
c1 = json.load(open(os.path.join(out, "matrix-cells-view1.json")))
WAYS = ["S", "S-ack", "D64", "D256", "D1000", "U256", "C20", "C50"]
LOSS = ["loss0", "loss1", "loss3", "loss5", "bursty2", "taildrop"]
def f(x):
    return "-" if x is None else ("%.0f" % x)
def mark(c, s):
    if not c or not s or not c["run_p99"] or not s["run_p99"]:
        return ""
    if max(c["run_p99"]) < min(s["run_p99"]):
        return "<"
    if min(c["run_p99"]) > max(s["run_p99"]):
        return ">"
    return "~"
for rtt in (20, 50, 150):
    for rate in ("r47", "r363", "burst"):
        losses = [l for l in LOSS if ("rtt%d-%s-%s|S" % (rtt, rate, l)) in c0]
        if not losses:
            continue
        print("\n##### RTT %d ms, %s\n" % (rtt, {"r47": "47 pieces/s of 23 B", "r363": "363 pieces/s of 5 B", "burst": "burst: 47 pieces/s of 23 B, 2 s on / 3 s off"}[rate]))
        print("| way | " + " | ".join(losses) + " |")
        print("|---|" + "---|" * len(losses))
        for w in WAYS:
            row = []
            for l in losses:
                k = "rtt%d-%s-%s|%s" % (rtt, rate, l, w)
                c = c0.get(k)
                s = c0.get("rtt%d-%s-%s|S" % (rtt, rate, l))
                if not c:
                    row.append("-")
                    continue
                m = "" if w == "S" else mark(c, s)
                row.append("%s / %s%s / %s [%d/%d] %.1f" % (f(c["median"]), m, f(c["p99"]), f(c["worst"]), sum(c["stall100_per_run"]), sum(c["stall250_per_run"]), c["wire"]))
            print("| %s | %s |" % (w, " | ".join(row)))
        # D-only views derived from D runs
        rows = []
        for w in ("D64", "D256", "D1000"):
            cells = []
            for l in losses:
                c = c1.get("rtt%d-%s-%s|%s" % (rtt, rate, l, w))
                if not c:
                    cells.append("-")
                    continue
                stuck = sum(1 for n in c["never"] if n > 0)
                fs = [x for x in c["first_stuck_s"] if x is not None]
                cells.append("stuck %d/%d%s; %s / %s" % (stuck, c["runs"], (" (never shown: %s)" % ",".join(str(n) for n in c["never"] if n > 0)) if stuck else "", f(c["median"]), f(c["p99"])))
            rows.append("| %s datagram-only view | %s |" % (w, " | ".join(cells)))
        print("\n| D-only view inside the D runs | " + " | ".join(losses) + " |")
        print("|---|" + "---|" * len(losses))
        print("\n".join(rows))
