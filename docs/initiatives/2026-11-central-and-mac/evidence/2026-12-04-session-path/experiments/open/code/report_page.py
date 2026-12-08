#!/usr/bin/env python3
"""Tables for the page-over-the-link runs. Prints markdown; also writes per-page rows as JSONL."""
import glob, json, os, re, statistics, sys
from collections import defaultdict

ROOT = sys.argv[1] if len(sys.argv) > 1 else "/private/tmp/claude-501/research-2026-12-04/exp-open/out/all"
ROWS_OUT = sys.argv[2] if len(sys.argv) > 2 else None


def jl(p):
    out = []
    if os.path.exists(p):
        for line in open(p):
            line = line.strip()
            if line:
                try:
                    out.append(json.loads(line))
                except json.JSONDecodeError:
                    pass
    return out


def q(xs, p):
    s = sorted(xs)
    return s[min(len(s) - 1, int(p * len(s)))] if s else float("nan")


def parse(name):
    m = re.match(r"warm-(\w[\w-]*?)-rtt(\d+)-loss(\d+)-p(\d+)-(r\d+)", name)
    if m:
        return {"kind": "warm", "cc": m.group(1), "rtt": int(m.group(2)), "loss": int(m.group(3)), "page": int(m.group(4)), "rate": m.group(5)}
    m = re.match(r"cold-(\w+)-rtt(\d+)-p(\d+)", name)
    return {"kind": "cold", "variant": m.group(1), "rtt": int(m.group(2)), "page": int(m.group(3))}


rows, cold_rows, bad = [], [], []
for d in sorted(glob.glob(os.path.join(ROOT, "*", "rep*"))):
    name, rep = d.split("/")[-2], int(d.split("rep")[-1])
    c = parse(name)
    meta = json.load(open(os.path.join(d, "meta.json"))) if os.path.exists(os.path.join(d, "meta.json")) else {}
    relay = json.load(open(os.path.join(d, "relay.json"))) if os.path.exists(os.path.join(d, "relay.json")) else {}
    recv, send = jl(os.path.join(d, "recv.jsonl")), jl(os.path.join(d, "send.jsonl"))
    fatal = [e for e in recv if e["k"] == "fatal"]
    if fatal or meta.get("timed_out") or not meta:
        bad.append((name, rep, fatal[:1], meta.get("timed_out")))
    over = max(relay.get("send_to_recv", {}).get("overshoot_us_p99", 0), relay.get("recv_to_send", {}).get("overshoot_us_p99", 0)) / 1000
    overmax = max(relay.get("send_to_recv", {}).get("overshoot_us_max", 0), relay.get("recv_to_send", {}).get("overshoot_us_max", 0)) / 1000
    load = (meta.get("load_before", [0])[0], meta.get("load_after", [0])[0])
    pages = [e for e in recv if e["k"] == "page"]
    served = {e["id"]: e for e in send if e["k"] == "served"}
    if c["kind"] == "cold":
        for p in pages:
            if p["tag"] == "warmup":
                continue
            cold_rows.append(dict(c, rep=rep, ms=p["total_us"] / 1000, connect_ms=p["connect_returned_us"] / 1000,
                                  sent_0rtt=p["sent_0rtt"], accepted=p["zero_rtt_accepted"], relay_p99=over, load=load))
        continue
    live = [(e["p"], e["r"] - e["p"]) for e in recv if e["k"] == "l"]
    byid = {p["id"]: p for p in pages}
    for p in pages:
        base_ref = byid.get(1, p)["t_req"] if p["id"] in (1, 2) else p["t_req"]
        base = [dl for (pp, dl) in live if base_ref - 5_000_000 <= pp < base_ref - 200_000]
        during = [dl for (pp, dl) in live if p["t_req"] <= pp <= p["t_last"]]
        s = served.get(p["id"], {})
        rows.append(dict(c, rep=rep, tag=p["tag"], ms=p["total_us"] / 1000, first_ms=(p["t_first"] - p["t_req"]) / 1000,
                         base_med=statistics.median(base) / 1000 if base else None,
                         base_p99=q(base, 0.99) / 1000 if base else None,
                         during_med=statistics.median(during) / 1000 if during else None,
                         during_max=max(during) / 1000 if during else None, during_n=len(during), during_all=[x / 1000 for x in during],
                         base_all=[x / 1000 for x in base],
                         cwnd_before=s.get("cwnd_before"), cwnd_after=s.get("cwnd_after"), lost=s.get("lost_pkts_during"),
                         relay_p99=over, relay_max=overmax, load=load))

if ROWS_OUT:
    with open(ROWS_OUT, "w") as f:
        for r in rows:
            f.write(json.dumps({k: v for k, v in r.items() if k not in ("during_all", "base_all")}) + "\n")
        for r in cold_rows:
            f.write(json.dumps(r) + "\n")

print("runs with problems:", bad)
print("warm page rows:", len(rows), "cold rows:", len(cold_rows))
loads = [r["load"][0] for r in rows] + [r["load"][1] for r in rows]
print("load avg over warm runs: min %.1f median %.1f max %.1f" % (min(loads), statistics.median(loads), max(loads)))
print("relay lateness p99 per run (ms): median %.2f max %.2f; relay worst single packet max %.1f ms" % (
    statistics.median([r["relay_p99"] for r in rows]), max(r["relay_p99"] for r in rows), max(r["relay_max"] for r in rows)))


def fmt(xs):
    return "%.0f" % statistics.median(xs) if xs else "-"


def cellstats(sel):
    ms = [r["ms"] for r in sel]
    return ms


def group(pred):
    return [r for r in rows if pred(r)]


TAGS = ("after_quiet", "straight_after", "after_second_quiet")
PAGES = (20480, 30720, 102400, 1048576)
PN = {20480: "20 KB", 30720: "30 KB", 102400: "100 KB", 1048576: "1 MB"}

print("\n## Default Cubic: time to have the page, ms: median [min-max] (n runs), both live rates pooled; in brackets median / nominal RTT\n")
for tag in TAGS:
    print("\n### %s\n" % tag)
    print("| RTT | loss | " + " | ".join(PN[p] for p in PAGES) + " |")
    print("|---|---|" + "---|" * len(PAGES))
    for rtt in (20, 50, 150):
        for loss in (0, 1):
            cells = []
            for p in PAGES:
                sel = group(lambda r: r["cc"] == "cubic" and r["rtt"] == rtt and r["loss"] == loss and r["page"] == p and r["tag"] == tag)
                ms = [r["ms"] for r in sel]
                if ms:
                    med = statistics.median(ms)
                    cells.append("%.0f [%.0f-%.0f] (n%d) = %.1f RTT" % (med, min(ms), max(ms), len(ms), med / rtt))
                else:
                    cells.append("-")
            print("| %d | %d%% | %s |" % (rtt, loss, " | ".join(cells)))

print("\n## Default Cubic, live rate split (after_quiet, ms median [min-max])\n")
print("| RTT | loss | page | 47/s x 23 B | 363/s x 5 B |")
print("|---|---|---|---|---|")
for rtt in (20, 50, 150):
    for loss in (0, 1):
        for p in PAGES:
            out = []
            for rate in ("r47", "r363"):
                ms = [r["ms"] for r in group(lambda r: r["cc"] == "cubic" and r["rtt"] == rtt and r["loss"] == loss and r["page"] == p and r["tag"] == "after_quiet" and r["rate"] == rate)]
                out.append("%.0f [%.0f-%.0f]" % (statistics.median(ms), min(ms), max(ms)) if ms else "-")
            print("| %d | %d%% | %s | %s |" % (rtt, loss, PN[p], " | ".join(out)))

print("\n## Server congestion window when the request arrived and after the page was acknowledged (default Cubic, loss 0, median over runs)\n")
print("| RTT | page | tag | cwnd before | cwnd after |")
print("|---|---|---|---|---|")
for rtt in (20, 50, 150):
    for p in PAGES:
        for tag in TAGS:
            sel = group(lambda r: r["cc"] == "cubic" and r["rtt"] == rtt and r["loss"] == 0 and r["page"] == p and r["tag"] == tag and r["cwnd_before"] is not None)
            if sel:
                print("| %d | %s | %s | %d | %d |" % (rtt, PN[p], tag, statistics.median([r["cwnd_before"] for r in sel]), statistics.median([r["cwnd_after"] for r in sel])))

print("\n## Congestion controllers, 100 KB (and 1 MB at RTT 50), live 47/s x 23 B. ms median [min-max]; Cubic default = r47 runs of the main grid\n")
print("| RTT | loss | page | tag | cubic (default) | newreno | bbr | cubic iw=120000 |")
print("|---|---|---|---|---|---|---|---|")
for rtt in (20, 50, 150):
    for loss in (0, 1):
        for p in ((102400, 1048576) if rtt == 50 else (102400,)):
            for tag in TAGS:
                out = []
                for cc in ("cubic", "newreno", "bbr", "cubic-iw"):
                    ms = [r["ms"] for r in group(lambda r: r["cc"] == cc and r["rtt"] == rtt and r["loss"] == loss and r["page"] == p and r["tag"] == tag and r["rate"] == "r47")]
                    out.append("%.0f [%.0f-%.0f] n%d" % (statistics.median(ms), min(ms), max(ms), len(ms)) if ms else "-")
                print("| %d | %d%% | %s | %s | %s |" % (rtt, loss, PN[p], tag, " | ".join(out)))

print("\n## Live text delay during the page vs before it (default Cubic). Pooled frames, ms. 'extra' = worst during minus median before\n")
print("| RTT | loss | page | live rate | before: median / p99 | during: median / p99 / worst | frames during | worst extra per run (median of runs; max) |")
print("|---|---|---|---|---|---|---|---|")
for rtt in (20, 50, 150):
    for loss in (0, 1):
        for p in PAGES:
            for rate in ("r47", "r363"):
                sel = group(lambda r: r["cc"] == "cubic" and r["rtt"] == rtt and r["loss"] == loss and r["page"] == p and r["rate"] == rate)
                b = [x for r in sel for x in r["base_all"]]
                du = [x for r in sel for x in r["during_all"]]
                ex = [r["during_max"] - r["base_med"] for r in sel if r["during_max"] is not None and r["base_med"] is not None]
                if b:
                    print("| %d | %d%% | %s | %s | %.1f / %.1f | %s | %d | %s |" % (
                        rtt, loss, PN[p], rate, statistics.median(b), q(b, 0.99),
                        ("%.1f / %.1f / %.1f" % (statistics.median(du), q(du, 0.99), max(du))) if du else "no frame produced during page",
                        len(du), ("%.1f; %.1f" % (statistics.median(ex), max(ex))) if ex else "-"))

print("\n## Live text delay, other controllers (100 KB pages; 1 MB at RTT 50)\n")
print("| RTT | loss | page | cc | before: median / p99 | during: median / p99 / worst | frames during |")
print("|---|---|---|---|---|---|---|")
for rtt in (20, 50, 150):
    for loss in (0, 1):
        for p in ((102400, 1048576) if rtt == 50 else (102400,)):
            for cc in ("cubic", "newreno", "bbr", "cubic-iw"):
                sel = group(lambda r: r["cc"] == cc and r["rtt"] == rtt and r["loss"] == loss and r["page"] == p and r["rate"] == "r47")
                b = [x for r in sel for x in r["base_all"]]
                du = [x for r in sel for x in r["during_all"]]
                if b and du:
                    print("| %d | %d%% | %s | %s | %.1f / %.1f | %.1f / %.1f / %.1f | %d |" % (rtt, loss, PN[p], cc, statistics.median(b), q(b, 0.99), statistics.median(du), q(du, 0.99), max(du), len(du)))

print("\n## Cold start: brand-new connection, from the connect call to the last page byte, ms (5 processes x 5 connections)\n")
print("| RTT | page | variant | n | median | p99 | worst | min | median / RTT | connect() returned, median ms | 0-RTT sent / accepted |")
print("|---|---|---|---|---|---|---|---|---|---|---|")
for rtt in (20, 50, 150):
    for p in (20480, 102400):
        for v in ("full", "0rtt"):
            sel = [r for r in cold_rows if r["rtt"] == rtt and r["page"] == p and r["variant"] == v]
            if sel:
                ms = [r["ms"] for r in sel]
                print("| %d | %s | %s | %d | %.0f | %.0f | %.0f | %.0f | %.1f | %.1f | %d / %d |" % (
                    rtt, PN[p], v, len(ms), statistics.median(ms), q(ms, 0.99), max(ms), min(ms), statistics.median(ms) / rtt,
                    statistics.median([r["connect_ms"] for r in sel]), sum(1 for r in sel if r["sent_0rtt"]), sum(1 for r in sel if r["accepted"] is True)))
