#!/usr/bin/env python3
"""Tables for the BBR-vs-Cubic phone series."""
import glob, json, os, statistics as st, sys
ROOT = sys.argv[1]; ROWS_OUT = sys.argv[2] if len(sys.argv) > 2 else None
def jl(p):
    o = []
    if os.path.exists(p):
        for l in open(p):
            try: o.append(json.loads(l))
            except Exception: pass
    return o
def q(xs, p):
    s = sorted(xs); return s[min(len(s) - 1, int(p * len(s)))]
rows, bad, links = [], [], []
for d in sorted(glob.glob(os.path.join(ROOT, "*", "rep*"))):
    name, rep = d.split("/")[-2], int(d.split("rep")[-1])
    meta = json.load(open(d + "/meta.json")) if os.path.exists(d + "/meta.json") else {}
    relay = json.load(open(d + "/relay.json")) if os.path.exists(d + "/relay.json") else {}
    recv, send = jl(d + "/recv.jsonl"), jl(d + "/send.jsonl")
    fatal = [e for e in recv if e["k"] == "fatal"]
    if fatal or meta.get("timed_out") or not meta or meta.get("client_rc"):
        bad.append((name, rep, fatal[:1], meta.get("timed_out")))
    ln = name.split("-")[0]; cc = "bbr" if "-warm-bbr-" in name else "cubic"
    page = int(name.split("-p")[-1].split("-")[0]); rate = name.split("-")[-1]
    if relay:
        for k in ("recv_to_send", "send_to_recv"):
            x = relay[k]; links.append(dict(link=ln, cc=cc, dir=k, pkts=x["pkts_in"], loss=x["drop_loss"], qdrop=x["drop_queue"]))
    load = (meta.get("load_before", [0])[0], meta.get("load_after", [0])[0])
    pages = [e for e in recv if e["k"] == "page"]; served = {e["id"]: e for e in send if e["k"] == "served"}
    live = [(e["p"], e["r"] - e["p"]) for e in recv if e["k"] == "l"]
    byid = {p["id"]: p for p in pages}
    closed = [e for e in send if e["k"] == "closed"]
    for p in pages:
        ref = byid.get(1, p)["t_req"] if p["id"] in (1, 2) else p["t_req"]
        base = [x / 1000 for (pp, x) in live if ref - 5e6 <= pp < ref - 2e5]
        dur = [x / 1000 for (pp, x) in live if p["t_req"] <= pp <= p["t_last"]]
        s = served.get(p["id"], {})
        rows.append(dict(link=ln, cc=cc, page=page, rate=rate, rep=rep, tag=p["tag"], ms=p["total_us"] / 1000, rtt=p["rtt_us"] / 1000,
                         cwnd_before=s.get("cwnd_before"), lost=s.get("lost_pkts_during"), tx=s.get("tx_pkts_during"),
                         base_med=st.median(base) if base else None, dur_med=st.median(dur) if dur else None,
                         dur_p99=q(dur, .99) if dur else None, dur_max=max(dur) if dur else None,
                         base=base, during=dur, load=load))
if ROWS_OUT:
    with open(ROWS_OUT, "w") as f:
        for r in rows: f.write(json.dumps({k: v for k, v in r.items() if k not in ("base", "during")}) + "\n")
print("runs with problems:", bad)
ls = [r["load"][0] for r in rows] + [r["load"][1] for r in rows]
print("load avg over runs: min %.1f median %.1f max %.1f" % (min(ls), st.median(ls), max(ls)))
for ln in ("phone", "rtt300clean"):
    for cc in ("cubic", "bbr"):
        for dr in ("recv_to_send", "send_to_recv"):
            L = [x for x in links if x["link"] == ln and x["cc"] == cc and x["dir"] == dr]
            pk = sum(x["pkts"] for x in L)
            if pk: print("%s %s %s: packets %d, random/burst lost %d (%.2f%%), queue drops %d (%.2f%%), runs with queue drops %d of %d" % (
                ln, cc, dr, pk, sum(x["loss"] for x in L), 100 * sum(x["loss"] for x in L) / pk, sum(x["qdrop"] for x in L), 100 * sum(x["qdrop"] for x in L) / pk,
                sum(1 for x in L if x["qdrop"]), len(L)))
PN = {20480: "20 KB", 51200: "50 KB", 102400: "100 KB"}
TAGS = ("after_quiet", "straight_after", "after_second_quiet")
def cell(ms):
    return "%.0f [%.0f-%.0f; p25-p75 %.0f-%.0f] n%d" % (st.median(ms), min(ms), max(ms), q(ms, .25), q(ms, .75), len(ms)) if ms else "-"
print("\n## Time to have the page, ms: median [min-max; interquartile] n\n")
print("| link | page | live rate | cc | after quiet | straight after | after second quiet | window before page 1 median | srtt median |")
print("|---|---|---|---|---|---|---|---|---|")
for ln in ("phone", "rtt300clean"):
    for page in (20480, 51200, 102400):
        for rate in ("both", "r47", "r363"):
            if ln == "rtt300clean" and rate != "r47": continue
            for cc in ("cubic", "bbr"):
                sel = [r for r in rows if r["link"] == ln and r["cc"] == cc and r["page"] == page and (rate == "both" or r["rate"] == rate)]
                if not sel: continue
                cw = [r["cwnd_before"] for r in sel if r["tag"] == "after_quiet" and r["cwnd_before"]]
                print("| %s | %s | %s | %s | %s | %.0f | %.0f |" % (ln, PN[page], rate, cc, " | ".join(cell([r["ms"] for r in sel if r["tag"] == t]) for t in TAGS),
                      st.median(cw) if cw else 0, st.median([r["rtt"] for r in sel])))
print("\n## Live text during each page vs the 5 s before it (pooled frames; ms). Also per-page 'extra' = during-median minus before-median, median [max] over pages\n")
print("| link | page | live rate | cc | before median / p99 / worst | during median / p99 / worst | per-page extra at median: median [max] | frames during |")
print("|---|---|---|---|---|---|---|---|")
for ln in ("phone", "rtt300clean"):
    for page in (20480, 51200, 102400):
        for rate in ("r47", "r363"):
            for cc in ("cubic", "bbr"):
                sel = [r for r in rows if r["link"] == ln and r["cc"] == cc and r["page"] == page and r["rate"] == rate]
                b = [x for r in sel for x in r["base"]]; du = [x for r in sel for x in r["during"]]
                ex = [r["dur_med"] - r["base_med"] for r in sel if r["dur_med"] is not None and r["base_med"] is not None]
                if b and du:
                    print("| %s | %s | %s | %s | %.0f / %.0f / %.0f | %.0f / %.0f / %.0f | %.0f [%.0f] | %d |" % (ln, PN[page], rate, cc, st.median(b), q(b, .99), max(b),
                          st.median(du), q(du, .99), max(du), st.median(ex), max(ex), len(du)))
print("\n## Server window before each page, phone link (median [min-max])\n")
for cc in ("cubic", "bbr"):
    for t in TAGS:
        cw = [r["cwnd_before"] for r in rows if r["link"] == "phone" and r["cc"] == cc and r["tag"] == t and r["cwnd_before"]]
        if cw: print("%s %s: %d [%d-%d] n%d" % (cc, t, st.median(cw), min(cw), max(cw), len(cw)))
