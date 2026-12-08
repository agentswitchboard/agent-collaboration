#!/usr/bin/env python3
"""Per-run metrics and per-cell tables for the carriage experiment.
python3 analyze.py <out_dir> <series> [--view 0|1|2] > table.md ; also writes <out_dir>/<series>-cells.json"""
import bisect, json, os, sys, glob, statistics

def pct(v, p):
    if not v:
        return None
    v = sorted(v)
    return v[min(len(v) - 1, int(round((len(v) - 1) * p)))]

def load_jsonl(p):
    out = []
    try:
        for line in open(p):
            line = line.strip()
            if line:
                try:
                    out.append(json.loads(line))
                except Exception:
                    pass
    except FileNotFoundError:
        pass
    return out

def merge(iv):
    iv.sort()
    out = []
    for a, b in iv:
        if out and a <= out[-1][1]:
            out[-1][1] = max(out[-1][1], b)
        else:
            out.append([a, b])
    return out

def run_metrics(d, view=0):
    s = load_jsonl(os.path.join(d, "send.jsonl"))
    r = load_jsonl(os.path.join(d, "recv.jsonl"))
    try:
        relay = json.load(open(os.path.join(d, "relay.json")))
    except Exception:
        relay = None
    meta = json.load(open(os.path.join(d, "meta.json")))
    pieces = [(e["e"], e["t"]) for e in s if e.get("k") == "p"]
    fin = next((e for e in r if e.get("k") == "final"), None)
    closed = next((e for e in s if e.get("k") == "closed"), None)
    ev = [(e["t"], e["n"]) for e in r if e.get("k") == "v" and e["v"] == view]
    ev.sort()
    ns = [n for _, n in ev]
    ts = [t for t, _ in ev]
    # prefix is monotone per view; delay for piece = first event with n >= end
    delays = []
    never = 0
    end_t = fin["t"] if fin else (ts[-1] if ts else 0)
    stall_iv = {100: [], 250: []}
    first_stuck = None
    for e, t in pieces:
        j = bisect.bisect_left(ns, e)
        if j < len(ns):
            dl = (ts[j] - t) / 1000.0
            delays.append(dl)
            shown_at = ts[j]
        else:
            never += 1
            shown_at = end_t
            if first_stuck is None:
                first_stuck = t
        for X in (100, 250):
            if shown_at - t > X * 1000:
                stall_iv[X].append((t + X * 1000, shown_at))
    stalls = {}
    for X in (100, 250):
        m = merge([list(x) for x in stall_iv[X]])
        stalls[X] = [(b - a) / 1000.0 for a, b in m]
    text_bytes = pieces[-1][0] if pieces else 0
    dur = (pieces[-1][1] - pieces[0][1]) / 1e6 if len(pieces) > 1 else 0
    out = {
        "dir": d, "way": meta["way"], "cond": meta["cond"], "rep": meta["rep"],
        "load_before": meta["load_before"][0], "load_after": meta["load_after"][0], "timed_out": meta["timed_out"],
        "pieces": len(pieces), "never": never, "delays": delays,
        "stall100": stalls[100], "stall250": stalls[250],
        "string_ok": bool(fin and fin.get("string_ok")), "final": fin is not None,
        "first_stuck_s": ((first_stuck - pieces[0][1]) / 1e6) if first_stuck else None,
        "cpu_send_ms": closed["cpu_us"] / 1000 if closed else None,
        "cpu_recv_ms": fin["cpu_us"] / 1000 if fin else None,
        "text_bytes": text_bytes, "dur": dur,
    }
    if relay:
        s2r = relay["send_to_recv"]
        r2s = relay["recv_to_send"]
        out.update({
            "wire_per_text": s2r["bytes_in"] / text_bytes if text_bytes else None,
            "ack_wire_per_text": r2s["bytes_in"] / text_bytes if text_bytes else None,
            "pps": s2r["pkts_in"] / dur if dur else None,
            "ack_pps": r2s["pkts_in"] / dur if dur else None,
            "drop_loss": s2r["drop_loss"] + r2s["drop_loss"], "drop_tail": s2r.get("drop_tail", 0),
            "drop_queue": s2r["drop_queue"] + r2s["drop_queue"],
            "relay_late_p99_ms": s2r["overshoot_us_p99"] / 1000, "relay_late_max_ms": s2r["overshoot_us_max"] / 1000,
        })
    # queueing condition: split by transfer window
    ts0 = next((e for e in s if e.get("k") == "transfer_written"), None)
    td = next((e for e in r if e.get("k") == "transfer_done"), None)
    if ts0 and td:
        a, b = ts0["t0"], td["t"]
        dur_in = [dl for (e, t), dl in zip(pieces, delays) if a <= t <= b] if never == 0 else []
        out["during_transfer"] = dur_in
        out["transfer_s"] = (b - a) / 1e6
    return out

def fmt(x, nd=1):
    if x is None:
        return "-"
    if isinstance(x, float):
        return ("%." + str(nd) + "f") % x
    return str(x)

def cell(runs):
    alld = [x for r in runs for x in r["delays"]]
    p99s = [pct(r["delays"], 0.99) for r in runs if r["delays"]]
    worsts = [max(r["delays"]) for r in runs if r["delays"]]
    meds = [pct(r["delays"], 0.5) for r in runs if r["delays"]]
    c = {
        "runs": len(runs),
        "median": pct(alld, 0.5), "p99": pct(alld, 0.99), "worst": max(alld) if alld else None,
        "run_medians": meds, "run_p99": p99s, "run_worst": worsts,
        "stall100_per_run": [len(r["stall100"]) for r in runs],
        "stall250_per_run": [len(r["stall250"]) for r in runs],
        "stall100_longest": max([max(r["stall100"]) for r in runs if r["stall100"]] or [0]),
        "stall100_total_ms": sum(sum(r["stall100"]) for r in runs),
        "wire": statistics.median([r["wire_per_text"] for r in runs if r.get("wire_per_text")] or [0]),
        "ack_wire": statistics.median([r["ack_wire_per_text"] for r in runs if r.get("ack_wire_per_text")] or [0]),
        "pps": statistics.median([r["pps"] for r in runs if r.get("pps")] or [0]),
        "ack_pps": statistics.median([r["ack_pps"] for r in runs if r.get("ack_pps")] or [0]),
        "cpu_send": statistics.median([r["cpu_send_ms"] for r in runs if r.get("cpu_send_ms")] or [0]),
        "cpu_recv": statistics.median([r["cpu_recv_ms"] for r in runs if r.get("cpu_recv_ms")] or [0]),
        "string_ok": sum(1 for r in runs if r["string_ok"]),
        "never": [r["never"] for r in runs], "first_stuck_s": [r["first_stuck_s"] for r in runs],
        "load": [round(r["load_before"], 1) for r in runs],
        "relay_late_max": max([r.get("relay_late_max_ms", 0) for r in runs] or [0]),
        "drops": [r.get("drop_loss", 0) for r in runs], "tail_drops": [r.get("drop_tail", 0) for r in runs],
        "queue_drops": [r.get("drop_queue", 0) for r in runs],
    }
    dt = [x for r in runs for x in r.get("during_transfer", [])]
    if dt:
        c.update({"xfer_median": pct(dt, 0.5), "xfer_p99": pct(dt, 0.99), "xfer_worst": max(dt),
                  "xfer_s": [round(r.get("transfer_s", 0), 2) for r in runs]})
    return c

def main():
    out_dir, series = sys.argv[1], sys.argv[2]
    view = int(sys.argv[sys.argv.index("--view") + 1]) if "--view" in sys.argv else 0
    cells = {}
    for d in sorted(glob.glob(os.path.join(out_dir, series, "*", "*", "run*"))):
        try:
            m = run_metrics(d, view)
        except Exception as e:
            print("skip", d, e, file=sys.stderr)
            continue
        if not m["final"] and not m["delays"]:
            print("excluded (no data, see stderr):", d, file=sys.stderr)
            continue
        cells.setdefault((m["cond"], m["way"]), []).append(m)
    res = {"%s|%s" % k: cell(v) for k, v in cells.items()}
    json.dump(res, open(os.path.join(out_dir, "%s-cells-view%d.json" % (series, view)), "w"), indent=0)
    order = ["S", "S-ack", "D64", "D256", "D1000", "U256", "C20", "C50", "Donly64", "Donly256"]
    conds = sorted(set(k[0] for k in cells))
    for c in conds:
        print("\n#### %s (view %d)\n" % (c, view))
        print("| way | runs | median | p99 | worst | per-run p99 | per-run worst | stalls>100ms per run | longest stall ms | stalls>250ms per run | wire B / text B (acks) | pkts/s (acks) | cpu send/recv ms | string ok | load |")
        print("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|")
        for w in order:
            if (c, w) not in cells:
                continue
            x = res["%s|%s" % (c, w)]
            print("| %s | %d | %s | %s | %s | %s | %s | %s | %s | %s | %s (%s) | %s (%s) | %s/%s | %d/%d | %s |" % (
                w, x["runs"], fmt(x["median"]), fmt(x["p99"]), fmt(x["worst"]),
                " ".join(fmt(v, 0) for v in x["run_p99"]), " ".join(fmt(v, 0) for v in x["run_worst"]),
                " ".join(str(v) for v in x["stall100_per_run"]), fmt(x["stall100_longest"], 0),
                " ".join(str(v) for v in x["stall250_per_run"]),
                fmt(x["wire"], 2), fmt(x["ack_wire"], 2), fmt(x["pps"], 0), fmt(x["ack_pps"], 0),
                fmt(x["cpu_send"], 0), fmt(x["cpu_recv"], 0), x["string_ok"], x["runs"],
                "/".join(str(v) for v in x["load"])))
            if "xfer_median" in x:
                print("| %s during transfer | | %s | %s | %s | transfer s: %s | | | | | | | | | |" % (w, fmt(x["xfer_median"]), fmt(x["xfer_p99"]), fmt(x["xfer_worst"]), x["xfer_s"]))

if __name__ == "__main__":
    main()
