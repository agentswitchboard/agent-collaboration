#!/usr/bin/env python3
"""Tables for the phone-link series."""
import glob, json, os, statistics as st, sys
ROOT = sys.argv[1]
ROWS_OUT = sys.argv[2] if len(sys.argv) > 2 else None
def jl(p):
    o = []
    if os.path.exists(p):
        for l in open(p):
            try: o.append(json.loads(l))
            except Exception: pass
    return o
def q(xs, p):
    s = sorted(xs); return s[min(len(s) - 1, int(p * len(s)))]
rows, cold, bad, links = [], [], [], []
for d in sorted(glob.glob(os.path.join(ROOT, "*", "rep*"))):
    name, rep = d.split("/")[-2], int(d.split("rep")[-1])
    meta = json.load(open(d + "/meta.json")) if os.path.exists(d + "/meta.json") else {}
    relay = json.load(open(d + "/relay.json")) if os.path.exists(d + "/relay.json") else {}
    recv, send = jl(d + "/recv.jsonl"), jl(d + "/send.jsonl")
    fatal = [e for e in recv if e["k"] == "fatal"]
    if fatal or meta.get("timed_out") or not meta or meta.get("client_rc"):
        bad.append((name, rep, fatal[:1], meta.get("timed_out")))
    linkname = name.split("-")[0]
    if relay:
        for k in ("recv_to_send", "send_to_recv"):
            x = relay[k]
            links.append(dict(link=linkname, dir=k, pkts=x["pkts_in"], loss=x["drop_loss"], bursts=x.get("bursts", 0), qdrop=x["drop_queue"]))
    load = (meta.get("load_before", [0])[0], meta.get("load_after", [0])[0])
    pages = [e for e in recv if e["k"] == "page"]
    served = {e["id"]: e for e in send if e["k"] == "served"}
    page = int(name.split("-p")[-1].split("-")[0])
    if "-cold-" in name:
        v = "full" if "-full-" in name else "0rtt"
        for p in pages:
            if p["tag"] != "warmup":
                cold.append(dict(name=name, variant=v, page=page, rep=rep, ms=p["total_us"] / 1000, connect_ms=p["connect_returned_us"] / 1000,
                                 sent=p["sent_0rtt"], acc=p["zero_rtt_accepted"], rtt=p["rtt_us"] / 1000, load=load))
        continue
    rate = name.split("-")[-1]
    live = [(e["p"], e["r"] - e["p"]) for e in recv if e["k"] == "l"]
    byid = {p["id"]: p for p in pages}
    for p in pages:
        ref = byid.get(1, p)["t_req"] if p["id"] in (1, 2) else p["t_req"]
        base = [x / 1000 for (pp, x) in live if ref - 5e6 <= pp < ref - 2e5]
        dur = [x / 1000 for (pp, x) in live if p["t_req"] <= pp <= p["t_last"]]
        s = served.get(p["id"], {})
        rows.append(dict(link=linkname, page=page, rate=rate, rep=rep, tag=p["tag"], ms=p["total_us"] / 1000, first_ms=(p["t_first"] - p["t_req"]) / 1000,
                         rtt=p["rtt_us"] / 1000, cwnd_before=s.get("cwnd_before"), cwnd_after=s.get("cwnd_after"), lost=s.get("lost_pkts_during"),
                         base=base, during=dur, load=load))
if ROWS_OUT:
    with open(ROWS_OUT, "w") as f:
        for r in rows: f.write(json.dumps({k: v for k, v in r.items() if k not in ("base", "during")}) + "\n")
        for r in cold: f.write(json.dumps(r) + "\n")
print("runs with problems:", bad)
ls = [r["load"][0] for r in rows + cold] + [r["load"][1] for r in rows + cold]
print("load avg over runs: min %.1f median %.1f max %.1f" % (min(ls), st.median(ls), max(ls)))
for ln in ("phone",):
    for dr in ("recv_to_send", "send_to_recv"):
        L = [x for x in links if x["link"] == ln and x["dir"] == dr]
        pk = sum(x["pkts"] for x in L); lo = sum(x["loss"] for x in L); b = sum(x["bursts"] for x in L)
        print("%s %s: packets %d lost %d (%.2f%%) bursts %d (mean %.1f pkts) queue drops %d" % (ln, dr, pk, lo, 100 * lo / pk, b, lo / max(b, 1), sum(x["qdrop"] for x in L)))
PN = {20480: "20 KB", 30720: "30 KB", 102400: "100 KB"}
print("\n## Time to have the page, ms: median [min-max], p-ish = worst; n runs. quinn's smoothed RTT at the end of the page in brackets\n")
print("| link | page | live rate | after quiet | straight after | after second quiet | window before page 1 (median) | srtt median ms |")
print("|---|---|---|---|---|---|---|---|")
for ln in ("phone", "rtt300clean"):
    for page in (20480, 30720, 102400):
        for rate in ("r47", "r363", "both"):
            sel = [r for r in rows if r["link"] == ln and r["page"] == page and (rate == "both" or r["rate"] == rate)]
            if not sel or (ln == "rtt300clean" and rate != "r47"): continue
            cells = []
            for tag in ("after_quiet", "straight_after", "after_second_quiet"):
                ms = [r["ms"] for r in sel if r["tag"] == tag]
                cells.append("%.0f [%.0f-%.0f] n%d" % (st.median(ms), min(ms), max(ms), len(ms)) if ms else "-")
            cw = [r["cwnd_before"] for r in sel if r["tag"] == "after_quiet" and r["cwnd_before"]]
            print("| %s | %s | %s | %s | %s | %s |" % (ln, PN[page], rate, " | ".join(cells), st.median(cw) if cw else "-", "%.0f" % st.median([r["rtt"] for r in sel])))
print("\n## Share of page-1 requests that found the window at the floor (2 x MTU), phone link\n")
for page in (20480, 30720, 102400):
    for tag in ("after_quiet", "after_second_quiet"):
        cw = [r["cwnd_before"] for r in rows if r["link"] == "phone" and r["page"] == page and r["tag"] == tag and r["cwnd_before"]]
        if cw: print("%s %s: n%d, at floor (<=2904) %d, median %d, max %d" % (PN[page], tag, len(cw), sum(1 for x in cw if x <= 2904), st.median(cw), max(cw)))
print("\n## Live text during the page vs the 5 s before it, phone link (pooled frames, ms)\n")
print("| page | live rate | before median / p99 / worst | during median / p99 / worst | frames during |")
print("|---|---|---|---|---|")
for ln in ("phone", "rtt300clean"):
    for page in (20480, 30720, 102400):
        for rate in ("r47", "r363"):
            sel = [r for r in rows if r["link"] == ln and r["page"] == page and r["rate"] == rate]
            b = [x for r in sel for x in r["base"]]; du = [x for r in sel for x in r["during"]]
            if b and du:
                print("| %s %s | %s | %.0f / %.0f / %.0f | %.0f / %.0f / %.0f | %d |" % (ln, PN[page], rate, st.median(b), q(b, .99), max(b), st.median(du), q(du, .99), max(du), len(du)))
print("\n## Brand-new connection, from connect() to last byte of the first page, phone link, ms\n")
print("| page | variant | n | median | p90 | worst | min | 0-RTT sent / accepted |")
print("|---|---|---|---|---|---|---|---|")
for page in (20480, 102400):
    for v in ("full", "0rtt"):
        sel = [r for r in cold if r["page"] == page and r["variant"] == v]
        if sel:
            ms = [r["ms"] for r in sel]
            print("| %s | %s | %d | %.0f | %.0f | %.0f | %.0f | %d / %d |" % (PN[page], v, len(ms), st.median(ms), q(ms, .9), max(ms), min(ms), sum(1 for r in sel if r["sent"]), sum(1 for r in sel if r["acc"] is True)))
