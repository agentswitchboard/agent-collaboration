#!/usr/bin/env python3
"""Per-run measures for the demand fetch-ahead experiment, from raw logs only.
Usage: analyze_demand.py <series dir> [<series dir> ...] [--json out.json] [--md out.md]
A series dir holds <link>/<cell>/run<k>/{send.jsonl,recv.jsonl,reader.jsonl,relay.json,meta.json}."""
import bisect, glob, json, os, statistics, sys

THR = 250_000  # us
PAGE_KINDS = ("requested", "nearby", "other")


def jl(p):
    out = []
    if not os.path.exists(p):
        return out
    for line in open(p):
        line = line.strip()
        if line:
            try:
                out.append(json.loads(line))
            except Exception:
                pass
    return out


def pct(v, p):
    if not v:
        return None
    v = sorted(v)
    return v[min(len(v) - 1, int(round((len(v) - 1) * p)))]


def merge(iv):
    out = []
    for a, b in sorted(iv):
        if out and a <= out[-1][1]:
            out[-1][1] = max(out[-1][1], b)
        else:
            out.append([a, b])
    return out


def lateness(pieces, ev, t0, t1, end_t):
    """pieces [(end offset, produced t)] produced in [t0, t1); ev [(t, prefix)] sorted. Returns delays (ms) and seconds > 250 ms behind."""
    ns = [n for _, n in ev]
    ts = [t for t, _ in ev]
    # prefix is monotone: arrival = first event with prefix >= end offset
    d, iv = [], []
    for e, t in pieces:
        if not (t0 <= t < t1):
            continue
        j = bisect.bisect_left(ns, e)
        a = ts[j] if j < len(ns) else end_t
        d.append((a - t) / 1000)
        if a - t > THR:
            iv.append([t + THR, a])
    return d, sum(b - a for a, b in merge(iv)) / 1e6


def one(d):
    s = jl(os.path.join(d, "send.jsonl"))
    r = jl(os.path.join(d, "recv.jsonl"))
    rd = jl(os.path.join(d, "reader.jsonl"))
    meta = json.load(open(os.path.join(d, "meta.json")))
    try:
        relay = json.load(open(os.path.join(d, "relay.json")))
    except Exception:
        relay = None
    fin = next((e for e in r if e.get("k") == "final"), None)
    rplan = next((e for e in r if e.get("k") == "plan"), None)
    o = {"dir": d, "link": meta["link"], "cell": meta["cell"], "rep": meta["rep"], "timed_out": meta["timed_out"],
         "load": [round(meta["load_before"][0], 1), round(meta["load_after"][0], 1)], "ok": bool(fin and fin["all_ok"])}
    if fin is None or rplan is None:
        o["failed"] = True
        return o
    end_t = fin["t"]
    T = rplan["t_page_us"]
    scen = rplan["scenario"]
    pieces = {0: [], 1: []}
    for e in s:
        if e.get("k") == "p":
            pieces[e["s"]].append((e["e"], e["t"]))
    ev = {0: [], 1: []}
    for e in r:
        if e.get("k") == "v" and e["s"] in ev:
            ev[e["s"]].append((e["t"], e["n"]))
    for k in ev:
        ev[k].sort()
    rdone = next((e for e in r if e.get("k") == "reader_done"), None)
    mv = next((e for e in r if e.get("k") == "move"), None)
    # scrolling period
    if scen == "base":
        t0, t1 = rplan["scroll"], rdone["t"]
    elif scen == "move":
        t0, t1 = rd[0]["t"], mv["t"]
    elif rd:
        t0, t1 = rd[0]["t"], (rdone["t"] if rdone else end_t)
        if scen == "home":
            t1 = rd[-1]["t_arrived"]
    else:
        t0, t1 = rplan["scroll"], end_t
    o["period_s"] = (t1 - t0) / 1e6
    fd, stall = lateness(pieces[0], ev[0], t0, t1, end_t)
    o["live_med"], o["live_p99"], o["live_max"], o["live_stall_s"] = pct(fd, .5), pct(fd, .99), max(fd) if fd else None, stall
    o["live_n"] = len(fd)
    # reader
    if rd and scen != "home":
        w = [x["wait_ms"] for x in rd]
        big = [x for x in w if x > 100]
        o["pages"] = len(rd)
        o["waits_gt100"] = len(big)
        o["wait_med_gt100"] = statistics.median(big) if big else 0
        o["wait_max"] = max(w)
        o["scroll_total_s"] = (rd[-1]["t_arrived"] + T - rd[0]["t"]) / 1e6
        o["scroll_ideal_s"] = len(rd) * T / 1e6
        o["waits"] = [round(x) for x in w]
    # history bytes: handed to QUIC (payload, header excluded), arrived, never shown
    handed = sum(e["n"] - e.get("hdr", 0) for e in s if e.get("k") == "h" and e["kind"] in PAGE_KINDS)
    arr = [e for e in r if e.get("k") == "a" and e["kind"] in PAGE_KINDS]
    o["hist_handed"] = handed
    o["hist_arrived"] = sum(e["n"] for e in arr)
    last_pg = rd[-1]["pg"] if rd else -1
    if scen == "move":
        o["never_shown"] = sum(e["n"] for e in arr if e["s"] == 0 and e["pg"] > last_pg)
    else:
        o["never_shown"] = sum(e["n"] for e in arr if e["s"] == 0 and e["pg"] > last_pg)
    o["pages_done"] = fin["pages_done"]
    o["promotes"] = sum(1 for e in s if e.get("k") == "promote")
    if relay:
        dn, up = relay["send_to_recv"], relay["recv_to_send"]
        o["drops_queue"] = dn["drop_queue"] + up["drop_queue"]
        o["drops_queue_down"] = dn["drop_queue"]
        o["wire_bytes"] = dn["bytes_in"] + up["bytes_in"]
        o["wire_down"] = dn["bytes_in"]
        o["drops_loss"] = dn["drop_loss"] + up["drop_loss"]
        o["relay_over_p99_us"] = max(dn["overshoot_us_p99"], up["overshoot_us_p99"])
    # MOVE
    if scen == "move":
        smv = next((e for e in s if e.get("k") == "move"), None)
        b1 = next((e for e in r if e.get("k") == "b1_page"), None)
        o["move_client_t"] = mv["t"]
        o["move_rx_delay_ms"] = (smv["t"] - mv["t"]) / 1000 if smv else None
        o["b1_page_ms"] = b1["ms"] if b1 else None
        b1p = sorted(t for _, t in pieces[1])
        if b1p:
            bd, bst = lateness(pieces[1], ev[1], b1p[0], b1p[0] + 3_000_000, end_t)
            o["b1_live_med"], o["b1_live_p99"], o["b1_live_max"], o["b1_live_stall_s"] = pct(bd, .5), pct(bd, .99), max(bd), bst
        o["f_hist_handed_after_rx"] = sum(e["n"] - e.get("hdr", 0) for e in s if e.get("k") == "h" and e["kind"] in PAGE_KINDS and e["s"] == 0 and smv and e["t"] > smv["t"])
        o["f_hist_arrived_after_move"] = sum(e["n"] for e in arr if e["s"] == 0 and e["t"] > mv["t"])
        o["f_hist_arrived_after_rx"] = sum(e["n"] for e in arr if e["s"] == 0 and smv and e["t"] > smv["t"])
    # HOME
    if scen == "home" and rd:
        o["home_total_s"] = (rd[-1]["t_arrived"] - rd[0]["t"]) / 1e6
        o["home_page_s"] = [round(x["wait_ms"] / 1000, 2) for x in rd]
    # OUTAGE: order of arrival after the link returns
    if scen == "outage" and relay:
        b0, b1e = relay["blackout_start_us"], relay["blackout_end_us"]
        o["outage"] = [b0, b1e]
        trig = next((e for e in r if e.get("k") == "outage_trigger"), None)
        # first page after the trigger that the reader waited on
        wp = next((x for x in rd if x["t"] >= trig["t"] and not x["held"]), None)
        o["outage_wait_page"] = wp["pg"] if wp else None
        o["outage_wait_ms"] = wp["wait_ms"] if wp else None
        o["outage_wait_after_return_ms"] = (wp["t_arrived"] - b1e) / 1000 if wp else None
        # live catch-up: every piece produced before the return has arrived
        pre = [(e, t) for e, t in pieces[0] if t < b1e]
        lastpre = max(e for e, _ in pre)
        o["outage_live_caught_ms"] = next(((t - b1e) / 1000 for t, n in ev[0] if n >= lastpre), None)
        pd = {(e["s"], e["pg"]): e["t"] for e in r if e.get("k") == "pd"}
        o["outage_req_done_ms"] = (pd[(0, wp["pg"])] - b1e) / 1000 if wp and (0, wp["pg"]) in pd else None
        nb = [e for e in arr if e["t"] >= b1e and e["kind"] == "nearby"]
        o["outage_first_nearby_ms"] = (nb[0]["t"] - b1e) / 1000 if nb else None
        rq = [e for e in arr if e["t"] >= b1e and e["kind"] == "requested"]
        o["outage_first_req_ms"] = (rq[0]["t"] - b1e) / 1000 if rq else None
        lv = [e for e in r if e.get("k") == "a" and e["kind"] == "live" and e["t"] >= b1e]
        o["outage_first_live_ms"] = (lv[0]["t"] - b1e) / 1000 if lv else None
        # sequence of arrival kinds in the first 3 s after return (collapsed runs)
        seq = []
        for e in sorted([e for e in r if e.get("k") == "a" and b1e <= e["t"] < b1e + 3_000_000], key=lambda e: e["t"]):
            k = e["kind"] + ("" if e["kind"] == "live" else "%d" % e["pg"])
            if not seq or seq[-1][0] != k:
                seq.append([k, round((e["t"] - b1e) / 1000)])
        o["outage_seq"] = seq[:25]
        o["outage_live_late"] = lateness(pieces[0], ev[0], b0, b1e + 5_000_000, end_t)[1]
    return o


def fmt(v, nd=0):
    if v is None:
        return "-"
    if isinstance(v, float) or nd:
        return ("%." + str(nd) + "f") % v
    return str(v)


def agg(rows, k, nd=0, scale=1.0):
    v = [x[k] / scale for x in rows if x.get(k) is not None]
    if not v:
        return "-"
    m = statistics.median(v)
    if min(v) == max(v):
        return fmt(m, nd)
    return "%s (%s..%s)" % (fmt(m, nd), fmt(min(v), nd), fmt(max(v), nd))


def main():
    args = [a for a in sys.argv[1:]]
    out_json = out_md = None
    if "--json" in args:
        i = args.index("--json"); out_json = args[i + 1]; del args[i:i + 2]
    if "--md" in args:
        i = args.index("--md"); out_md = args[i + 1]; del args[i:i + 2]
    runs = []
    for sd in args:
        for d in sorted(glob.glob(os.path.join(sd, "*", "*", "run*"))):
            try:
                runs.append(one(d))
            except Exception as ex:
                runs.append({"dir": d, "failed": True, "err": repr(ex)})
    if out_json:
        json.dump(runs, open(out_json, "w"), indent=0)
    cells = {}
    for x in runs:
        if x.get("failed"):
            continue
        cells.setdefault((x["link"], x["cell"]), []).append(x)
    lines = []
    lines.append("| link | cell | runs ok | waits>100 of pages | med wait>100 ms | worst wait ms | scroll s (ideal) | live med | live p99 | live max | s >250 | hist sent KB | never shown KB | queue drops | wire MB | load |")
    lines.append("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|")
    for (link, cell), rows in sorted(cells.items()):
        ideal = rows[0].get("scroll_ideal_s")
        lines.append("| %s | %s | %d/%d | %s of %s | %s | %s | %s (%s) | %s | %s | %s | %s | %s | %s | %s | %s | %s |" % (
            link, cell, sum(1 for x in rows if x["ok"]), len(rows), agg(rows, "waits_gt100"), agg(rows, "pages"), agg(rows, "wait_med_gt100"), agg(rows, "wait_max"),
            agg(rows, "scroll_total_s", 2), fmt(ideal, 1) if ideal else "-", agg(rows, "live_med"), agg(rows, "live_p99"), agg(rows, "live_max"), agg(rows, "live_stall_s", 2),
            agg(rows, "hist_handed", 0, 1000), agg(rows, "never_shown", 0, 1000), agg(rows, "drops_queue"), agg(rows, "wire_bytes", 2, 1e6),
            "%.0f..%.0f" % (min(min(x["load"]) for x in rows), max(max(x["load"]) for x in rows))))
    special = []
    for (link, cell), rows in sorted(cells.items()):
        if cell.startswith("MOVE"):
            special.append("%s %s: move->machine %s ms | B1 page %s ms | B1 live med %s p99 %s max %s s>250 %s | F hist handed after machine rx %s B | F hist arrived after client move %s B, after machine rx %s B" % (
                link, cell, agg(rows, "move_rx_delay_ms"), agg(rows, "b1_page_ms"), agg(rows, "b1_live_med"), agg(rows, "b1_live_p99"), agg(rows, "b1_live_max"), agg(rows, "b1_live_stall_s", 2),
                agg(rows, "f_hist_handed_after_rx"), agg(rows, "f_hist_arrived_after_move"), agg(rows, "f_hist_arrived_after_rx")))
        if cell == "HOME":
            special.append("%s HOME: total %s s | per page s %s | live med %s p99 %s max %s s>250 %s" % (
                link, agg(rows, "home_total_s", 2), [x.get("home_page_s") for x in rows], agg(rows, "live_med"), agg(rows, "live_p99"), agg(rows, "live_max"), agg(rows, "live_stall_s", 2)))
        if cell.startswith("OUTAGE"):
            special.append("%s %s: wait page %s | wait %s ms | wait after return %s ms | after return: first live %s, live caught %s, first requested byte %s, requested page done %s, first nearby %s ms | live s>250 around outage %s" % (
                link, cell, [x.get("outage_wait_page") for x in rows], agg(rows, "outage_wait_ms"), agg(rows, "outage_wait_after_return_ms"), agg(rows, "outage_first_live_ms"),
                agg(rows, "outage_live_caught_ms"), agg(rows, "outage_first_req_ms"), agg(rows, "outage_req_done_ms"), agg(rows, "outage_first_nearby_ms"), agg(rows, "outage_live_late", 2)))
    txt = "\n".join(lines + [""] + special)
    failed = [x["dir"] for x in runs if x.get("failed") or not x.get("ok")]
    txt += "\n\nruns: %d, failed or not ok: %d %s\n" % (len(runs), len(failed), failed[:10])
    if out_md:
        open(out_md, "w").write(txt)
    print(txt)


if __name__ == "__main__":
    main()
