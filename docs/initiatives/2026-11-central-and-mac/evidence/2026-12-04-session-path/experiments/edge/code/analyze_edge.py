#!/usr/bin/env python3
"""Per-run measures for the edge experiments, from raw logs only.
Usage: analyze_edge.py <series dir> [...] [--json out.json] [--md out.md]
Lateness is per BYTE: production time of the piece holding the byte (send.jsonl "p") -> first receiver prefix
advance ("v" in recv.jsonl) whose new prefix covers the byte. Steady statistics use bytes produced from 1 s after
the sender's start to the end of production (A) or the windows named below (B)."""
import bisect, glob, json, os, statistics, sys

THR = 250_000  # us
HOLD = 2_000_000
ALT = 550_000  # helper's addition for the bad link (one-way 300 ms + 250 ms): the 250 ms line is below its one-way delay


def jl(p):
    out = []
    if os.path.exists(p):
        for line in open(p):
            line = line.strip()
            if line:
                try: out.append(json.loads(line))
                except Exception: pass
    return out


def segs(pieces, ev, t0, t1, end_t):
    """pieces [(o, e, t)]; ev sorted [(t, n)]. Returns [(lat_us, count, produced, arrival)] for pieces produced in [t0, t1)."""
    ns = [n for _, n in ev]; ts = [t for t, _ in ev]
    out = []
    for o, e, t in pieces:
        if not (t0 <= t < t1):
            continue
        cur = o
        j = bisect.bisect_right(ns, o)
        while cur < e:
            if j >= len(ns):
                out.append((end_t - t, e - cur, t, end_t)); break
            nxt = min(ns[j], e)
            if nxt > cur:
                out.append((ts[j] - t, nxt - cur, t, ts[j]))
                cur = nxt
            j += 1
    return out


def wpct(sg, p):
    if not sg: return None
    s = sorted((l, c) for l, c, _, _ in sg)
    tot = sum(c for _, c in s); target = p * tot; acc = 0
    for l, c in s:
        acc += c
        if acc >= target: return l / 1000
    return s[-1][0] / 1000


def stall_iv(sg, thr=THR):
    iv = sorted([t + thr, a] for l, c, t, a in sg if l > thr)
    out = []
    for a, b in iv:
        if out and a <= out[-1][1]: out[-1][1] = max(out[-1][1], b)
        else: out.append([a, b])
    return out


def recovery(iv, t_ret, end_t):  # iv from stall_iv with the threshold wanted
    """first tau >= t_ret with no >250 ms interval touching [tau, tau + 2 s]; returns ms after t_ret, or None if not within the run."""
    tau = t_ret
    for a, b in iv:
        if b <= tau: continue
        if a < tau + HOLD: tau = b
        else: break
    if tau + HOLD > end_t: return None
    return (tau - t_ret) / 1000


def lat_stats(o, pre, sg):
    o[pre + "med"] = wpct(sg, .5); o[pre + "p99"] = wpct(sg, .99)
    o[pre + "max"] = max(l for l, *_ in sg) / 1000 if sg else None
    o[pre + "s250"] = sum(b - a for a, b in stall_iv(sg)) / 1e6
    o[pre + "s550"] = sum(b - a for a, b in stall_iv(sg, ALT)) / 1e6


def one(d):
    s = jl(os.path.join(d, "send.jsonl")); r = jl(os.path.join(d, "recv.jsonl")); rd = jl(os.path.join(d, "reader.jsonl"))
    meta = json.load(open(os.path.join(d, "meta.json")))
    try: relay = json.load(open(os.path.join(d, "relay.json")))
    except Exception: relay = None
    fin = next((e for e in r if e.get("k") == "final"), None)
    rplan = next((e for e in r if e.get("k") == "plan"), None)
    splan = next((e for e in s if e.get("k") == "plan"), None)
    o = {"dir": d, "link": meta["link"], "cell": meta["cell"], "rep": meta["rep"], "timed_out": meta["timed_out"],
         "load": [round(meta["load_before"][0], 1), round(meta["load_after"][0], 1)], "ok": bool(fin and fin["all_ok"])}
    if fin is None or rplan is None or splan is None:
        o["failed"] = True; return o
    end_t = fin["t"]
    pieces = [(e["o"], e["e"], e["t"]) for e in s if e.get("k") == "p"]
    bursts = [(e["o"], e["e"], e["t"]) for e in s if e.get("k") == "p" and e.get("b") == 1]
    ev = sorted((e["t"], e["n"]) for e in r if e.get("k") == "v" and e["s"] == 0)
    s0 = splan["t"]
    rdone = next(e for e in r if e.get("k") == "reader_done")
    # bytes
    dg = [e for e in s if e.get("k") == "dg"]
    o["dg_down_n"] = len(dg); o["dg_down_payload"] = sum(e["n"] for e in dg); o["dg_down_bytes"] = sum(e["sz"] for e in dg)
    o["dg_down_fail"] = sum(1 for e in dg if not e["ok"])
    o["dg_tail_n"] = sum(1 for e in s if e.get("k") == "dgtail")
    o["dg_down_arrived"] = sum(1 for e in r if e.get("k") == "a" and e.get("src") == "d")
    ack = [e for e in r if e.get("k") == "ack"]
    o["dg_up_n"] = len(ack); o["dg_up_bytes"] = sum(e["sz"] for e in ack)
    o["dg_up_heard"] = sum(1 for e in s if e.get("k") == "ackh")
    hs = [e for e in s if e.get("k") == "h"]
    for kind in ("live", "status", "requested", "nearby"):
        o["stream_" + kind] = sum(e["n"] - e.get("hdr", 0) for e in hs if e["kind"] == kind)
    cl = next((e for e in s if e.get("k") == "closed"), None)
    if cl:
        o["quic_dg_frames_tx"] = cl["stats"].get("frame_tx_datagram"); o["quic_lost_packets"] = cl["stats"]["lost_packets"]
        o["quic_tx_bytes"] = cl["stats"]["udp_tx_bytes"]
    s0f = fin["sess"][0]
    tot_first = s0f["first_dg"] + s0f["first_st"]
    o["first_by_dg_pct"] = 100.0 * s0f["first_dg"] / tot_first if tot_first else None
    adv = {"d": 0, "s": 0}
    for e in r:
        if e.get("k") == "v" and e["s"] == 0: adv[e["src"]] += e["n"] - e["from"]
    o["adv_by_dg_pct"] = 100.0 * adv["d"] / max(1, adv["d"] + adv["s"])
    o["text_total"] = s0f["total"]
    o["dg_bytes_new_pct"] = 100.0 * s0f["first_dg"] / max(1, s0f["first_dg"] + s0f["dup_dg"])
    if relay:
        dn, up = relay["send_to_recv"], relay["recv_to_send"]
        for nm, x in (("down", dn), ("up", up)):
            o["relay_%s_pkts" % nm] = x["pkts_in"]; o["relay_%s_bytes" % nm] = x["bytes_in"]
            o["relay_%s_loss" % nm] = x["drop_loss"]; o["relay_%s_queue" % nm] = x["drop_queue"]; o["relay_%s_blackout" % nm] = x["drop_blackout"]
        o["relay_over_p99_us"] = max(dn["overshoot_us_p99"], up["overshoot_us_p99"])
    scen = rplan["scenario"]
    if scen == "live":
        t0, t1 = s0 + 1_000_000, rdone["t"]
        sg = segs(pieces, ev, t0, t1, end_t)
        lat_stats(o, "live_", sg)
        o["dur_s"] = (t1 - t0) / 1e6
        if relay and relay["blackout_end_us"]:
            b0, b1 = relay["blackout_start_us"], relay["blackout_end_us"]
            o["outage"] = [(b0 - s0) / 1e6, (b1 - b0) / 1e6]
            allsg = segs(pieces, ev, s0, end_t, end_t)
            o["recovery_ms"] = recovery(stall_iv(allsg), b1, end_t)
            o["recovery550_ms"] = recovery(stall_iv(allsg, ALT), b1, end_t)
            # backlog at return: produced bytes not yet in the prefix
            prod = max([e for _, e, t in pieces if t <= b1] or [0])
            j = bisect.bisect_right([t for t, _ in ev], b1)
            pref = ev[j - 1][1] if j else 0
            o["backlog_at_return_B"] = prod - pref
            nxt = next(((t - b1) / 1000 for t, n in ev if t > b1), None)
            o["first_adv_after_return_ms"] = nxt
            o["dg_sent_in_outage"] = sum(1 for e in dg if b0 <= e["t"] < b1)
            rates = [e for e in s if e.get("k") == "rate" and b0 <= e["t"] < b1 + 3_000_000]
            sc = meta["send_cmd"]
            bufsz = int(sc[sc.index("--dg-send-buf") + 1]) if "--dg-send-buf" in sc else 1048576
            o["dg_send_buf"] = bufsz
            o["dgbuf_queued_max_B"] = (bufsz - 32 - min(e["dgbuf"] for e in rates)) if rates else None
            # age of the newest byte of every datagram arriving in the first 2 s after the return
            po = [p[0] for p in pieces]
            ages = []
            for e in r:
                if e.get("k") == "a" and e.get("src") == "d" and b1 <= e["t"] < b1 + 2_000_000:
                    nb = e["o"] + e["n"] - 1
                    j = bisect.bisect_right(po, nb) - 1
                    ages.append({"t_rel_ms": round((e["t"] - b1) / 1000, 1), "o": e["o"], "n": e["n"], "newest_age_ms": round((e["t"] - pieces[j][2]) / 1000, 1), "new_bytes": e["new"]})
            with open(os.path.join(d, "dg_age_after_return.jsonl"), "w") as f:
                for x in ages:
                    f.write(json.dumps(x) + "\n")
            ag = [x["newest_age_ms"] for x in ages]
            o["age_n"] = len(ag)
            o["age_first"] = ag[0] if ag else None
            o["age_med"] = statistics.median(ag) if ag else None
            o["age_max"] = max(ag) if ag else None
            o["age_gt1s"] = sum(1 for x in ag if x > 1000)
            o["age_first5"] = ag[:5]
            o["age_first_fresh_ms"] = next((x["t_rel_ms"] for x in ages if x["newest_age_ms"] <= 500), None)
            ad = [e for e in r if e.get("k") == "a" and e.get("src") == "d" and b1 <= e["t"] < b1 + 2_000_000]
            o["dg_arr_2s_after_return"] = len(ad); o["dg_arr_2s_after_return_new_B"] = sum(e["new"] for e in ad)
        if bursts:
            bt = []
            for bo, be, bt0 in bursts:
                a = next((t for t, n in ev if n >= be), end_t)
                bt.append((a - bt0) / 1000)
            o["burst_ms"] = bt; o["burst_med"] = statistics.median(bt); o["burst_max"] = max(bt)
            # lateness of the FAST bytes only (bursts excluded)
            fast = [(po, pe, pt) for po, pe, pt in pieces if (po, pe, pt) not in set(bursts)]
            lat_stats(o, "fastonly_", segs(fast, ev, t0, t1, end_t))
    elif scen == "window":
        leave = next(e for e in r if e.get("k") == "leave"); jump = next(e for e in r if e.get("k") == "jump")
        T = rplan["t_page_us"]
        rows = [x for x in rd if "pg" in x]
        w = [x["wait_ms"] for x in rows]; big = [x for x in w if x > 100]
        o["pages"] = len(rows); o["waits_gt100"] = len(big); o["wait_med_gt100"] = statistics.median(big) if big else 0
        o["wait_med_all"] = statistics.median(w); o["wait_max"] = max(w)
        o["scroll_total_s"] = (rows[-1]["t_arrived"] + T - rows[0]["t"]) / 1e6; o["scroll_ideal_s"] = len(rows) * T / 1e6
        o["waits"] = [round(x) for x in w]
        lat_stats(o, "tail_before_", segs(pieces, ev, s0 + 1_000_000, leave["t"], end_t))
        lat_stats(o, "away_", segs(pieces, ev, leave["t"], jump["t"], end_t))
        lat_stats(o, "after_", segs(pieces, ev, jump["t"], jump["t"] + 10_000_000, end_t))
        tj = jump["t"]
        prod = [(po, pe, pt) for po, pe, pt in pieces if pt <= tj]
        produced = max(pe for _, pe, _ in prod)
        o["behind_bytes"] = produced - jump["prefix"]
        miss = next((pt for po, pe, pt in prod if po <= jump["prefix"] < pe), None)
        o["behind_s"] = (tj - miss) / 1e6 if miss is not None else 0.0
        allsg = segs(pieces, ev, s0, end_t, end_t)
        o["return_ms"] = recovery(stall_iv(allsg), tj, min(end_t, rdone["t"]))
        o["return550_ms"] = recovery(stall_iv(allsg, ALT), tj, min(end_t, rdone["t"]))
        o["jump_rel_s"] = (tj - s0) / 1e6
        o["demand_tx"] = sum(1 for e in r if e.get("k") == "tx_ctl" and e["what"] != "end")
        o["demand_rx"] = sum(1 for e in s if e.get("k") == "rx_D")
        rxj = [e for e in s if e.get("k") == "rx_D" and e["at_tail"] and e["t"] >= tj]
        o["jump_msg_ms"] = (rxj[0]["t"] - tj) / 1000 if rxj else None
    return o


def fmt(v, nd=0):
    if v is None: return "-"
    return ("%." + str(nd) + "f") % v


def agg(rows, k, nd=0, scale=1.0):
    raw = [x.get(k) for x in rows]
    v = [x / scale for x in raw if x is not None]
    nn = sum(1 for x in raw if x is None)
    if not v: return "-" if not nn else "none %d/%d" % (nn, len(raw))
    m = statistics.median(v)
    s = fmt(m, nd) if min(v) == max(v) else "%s (%s..%s)" % (fmt(m, nd), fmt(min(v), nd), fmt(max(v), nd))
    if nn: s += " [%d none]" % nn
    return s


def main():
    args = sys.argv[1:]; out_json = out_md = None
    if "--json" in args: i = args.index("--json"); out_json = args[i + 1]; del args[i:i + 2]
    if "--md" in args: i = args.index("--md"); out_md = args[i + 1]; del args[i:i + 2]
    runs = []
    for sd in args:
        for d in sorted(glob.glob(os.path.join(sd, "*", "*", "run*"))):
            try: runs.append(one(d))
            except Exception as ex: runs.append({"dir": d, "failed": True, "err": repr(ex)})
    if out_json: json.dump(runs, open(out_json, "w"), indent=0)
    cells = {}
    for x in runs:
        if not x.get("failed"): cells.setdefault((x["link"], x["cell"]), []).append(x)
    L = []
    L.append("## A: lateness per byte (ms), seconds >250 ms behind, recovery after outage (ms)")
    L.append("| link | cell | ok | median | p99 | max | s>250 | recovery | s>550 | recovery550 | backlog at return B | first adv after return ms | load |")
    L.append("|---|---|---|---|---|---|---|---|---|---|---|---|---|")
    for (link, cell), rows in sorted(cells.items()):
        if not cell.startswith("A"): continue
        L.append("| %s | %s | %d/%d | %s | %s | %s | %s | %s | %s | %s | %s | %s | %.0f..%.0f |" % (link, cell, sum(x["ok"] for x in rows), len(rows),
            agg(rows, "live_med"), agg(rows, "live_p99"), agg(rows, "live_max"), agg(rows, "live_s250", 2), agg(rows, "recovery_ms"),
            agg(rows, "live_s550", 2), agg(rows, "recovery550_ms"),
            agg(rows, "backlog_at_return_B"), agg(rows, "first_adv_after_return_ms"),
            min(min(x["load"]) for x in rows), max(max(x["load"]) for x in rows)))
    L.append("")
    L.append("## A: bytes and sources (per run totals; dg = QUIC datagram payload incl. our 10-byte header; stream = live text handed to the stream)")
    L.append("| link | cell | dg down n | dg down KB | dg arrived n | dg QUIC frames tx | acks up n | acks up KB | acks heard | stream live KB | relay down loss/queue/blackout pkts | relay up loss/queue | wire down KB | wire up KB | first by dg % | prefix adv by dg % | dg bytes new % |")
    L.append("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|")
    for (link, cell), rows in sorted(cells.items()):
        if not cell.startswith("A"): continue
        L.append("| %s | %s | %s | %s | %s | %s | %s | %s | %s | %s | %s / %s / %s | %s / %s | %s | %s | %s | %s | %s |" % (link, cell,
            agg(rows, "dg_down_n"), agg(rows, "dg_down_bytes", 0, 1000), agg(rows, "dg_down_arrived"), agg(rows, "quic_dg_frames_tx"),
            agg(rows, "dg_up_n"), agg(rows, "dg_up_bytes", 0, 1000), agg(rows, "dg_up_heard"), agg(rows, "stream_live", 0, 1000),
            agg(rows, "relay_down_loss"), agg(rows, "relay_down_queue"), agg(rows, "relay_down_blackout"), agg(rows, "relay_up_loss"), agg(rows, "relay_up_queue"),
            agg(rows, "relay_down_bytes", 0, 1000), agg(rows, "relay_up_bytes", 0, 1000), agg(rows, "first_by_dg_pct", 1), agg(rows, "adv_by_dg_pct", 1), agg(rows, "dg_bytes_new_pct", 1)))
    L.append("")
    L.append("## A outages: QUIC datagram buffer and datagram arrivals after return")
    L.append("| link | cell | outage s | dg sent during outage | max bytes queued in QUIC dg buffer | dg arrivals in 2 s after return | new bytes they carried |")
    L.append("|---|---|---|---|---|---|---|")
    for (link, cell), rows in sorted(cells.items()):
        if not (cell.startswith("A2") or cell.startswith("A3")): continue
        L.append("| %s | %s | %s | %s | %s | %s | %s |" % (link, cell, rows[0].get("outage", [0, 0])[1], agg(rows, "dg_sent_in_outage"), agg(rows, "dgbuf_queued_max_B"), agg(rows, "dg_arr_2s_after_return"), agg(rows, "dg_arr_2s_after_return_new_B")))
    L.append("")
    L.append("## A outages: age of the newest byte of each datagram arriving in the first 2 s after the return (ms)")
    L.append("| link | cell | dg send buf B | dg arrived | first arrival age | median age | max age | arrivals older than 1 s | first arrival <= 500 ms old at (ms after return) | first 5 ages, run0 |")
    L.append("|---|---|---|---|---|---|---|---|---|---|")
    for (link, cell), rows in sorted(cells.items()):
        if not (cell.startswith("A2") or cell.startswith("A3")) or ("R128" not in cell and "ACKDIFF" not in cell) or "ACKDIFF50" in cell or "NEW" in cell: continue
        r0 = sorted(rows, key=lambda x: x["rep"])[0]
        L.append("| %s | %s | %s | %s | %s | %s | %s | %s | %s | %s |" % (link, cell, rows[0].get("dg_send_buf"), agg(rows, "age_n"), agg(rows, "age_first"), agg(rows, "age_med"), agg(rows, "age_max"), agg(rows, "age_gt1s"), agg(rows, "age_first_fresh_ms"), r0.get("age_first5")))
    L.append("")
    L.append("## A BURSTY: burst completion (ms; per run median and max over its bursts) and FAST-bytes-only lateness")
    L.append("| link | cell | burst med | burst max | fast-only median | fast-only p99 | fast-only s>250 |")
    L.append("|---|---|---|---|---|---|---|")
    for (link, cell), rows in sorted(cells.items()):
        if "BURSTY" not in cell: continue
        L.append("| %s | %s | %s | %s | %s | %s | %s |" % (link, cell, agg(rows, "burst_med"), agg(rows, "burst_max"), agg(rows, "fastonly_med"), agg(rows, "fastonly_p99"), agg(rows, "fastonly_s250", 2)))
    L.append("")
    L.append("## B: window in view")
    L.append("| link | cell | ok | waits>100 of pages | med wait>100 | worst wait | scroll s (ideal) | return to live ms | return550 ms | behind at jump B | behind at jump s | tail-before med/p99 | after-return med/p99 | away med/p99 | load |")
    L.append("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|")
    for (link, cell), rows in sorted(cells.items()):
        if not cell.startswith("B"): continue
        L.append("| %s | %s | %d/%d | %s of %s | %s | %s | %s (%s) | %s | %s | %s | %s | %s / %s | %s / %s | %s / %s | %.0f..%.0f |" % (link, cell, sum(x["ok"] for x in rows), len(rows),
            agg(rows, "waits_gt100"), agg(rows, "pages"), agg(rows, "wait_med_gt100"), agg(rows, "wait_max"), agg(rows, "scroll_total_s", 2), fmt(rows[0]["scroll_ideal_s"], 1),
            agg(rows, "return_ms"), agg(rows, "return550_ms"), agg(rows, "behind_bytes"), agg(rows, "behind_s", 2), agg(rows, "tail_before_med"), agg(rows, "tail_before_p99"),
            agg(rows, "after_med"), agg(rows, "after_p99"), agg(rows, "away_med"), agg(rows, "away_p99"),
            min(min(x["load"]) for x in rows), max(max(x["load"]) for x in rows)))
    L.append("")
    L.append("| link | cell | stream KB live/status/requested/nearby | dg down n / tail n | relay queue drops down/up | relay loss down | jump msg -> machine ms | demand tx/rx |")
    L.append("|---|---|---|---|---|---|---|---|")
    for (link, cell), rows in sorted(cells.items()):
        if not cell.startswith("B"): continue
        L.append("| %s | %s | %s / %s / %s / %s | %s / %s | %s / %s | %s | %s | %s / %s |" % (link, cell, agg(rows, "stream_live", 0, 1000), agg(rows, "stream_status", 1, 1000),
            agg(rows, "stream_requested", 0, 1000), agg(rows, "stream_nearby", 0, 1000), agg(rows, "dg_down_n"), agg(rows, "dg_tail_n"),
            agg(rows, "relay_down_queue"), agg(rows, "relay_up_queue"), agg(rows, "relay_down_loss"), agg(rows, "jump_msg_ms"), agg(rows, "demand_tx"), agg(rows, "demand_rx")))
    failed = [(x["dir"], x.get("err")) for x in runs if x.get("failed") or not x.get("ok")]
    L.append("\nruns: %d, failed or not ok: %d %s" % (len(runs), len(failed), failed[:10]))
    txt = "\n".join(L)
    if out_md: open(out_md, "w").write(txt)
    print(txt)


if __name__ == "__main__":
    main()
