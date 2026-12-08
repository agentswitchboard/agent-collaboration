#!/usr/bin/env python3
"""Reads out/ and prints one markdown table per scenario. Usage: python3 report.py [t1|t2|t3|t4a|t4b|idle]..."""
import glob, json, os, statistics, sys

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "out")


def jl(path):
    out = []
    if os.path.exists(path):
        for line in open(path):
            try:
                out.append(json.loads(line))
            except Exception:
                pass
    return out


def pct(v, p):
    if not v:
        return float("nan")
    v = sorted(v)
    return v[round((len(v) - 1) * p)]


def runs(scenario):
    """{cond: [run dict]} for every finished run directory."""
    out = {}
    for meta_path in sorted(glob.glob(os.path.join(OUT, scenario, "*", "run*", "meta.json"))):
        d = os.path.dirname(meta_path)
        meta = json.load(open(meta_path))
        relay = json.load(open(os.path.join(d, "relay.json"))) if os.path.exists(os.path.join(d, "relay.json")) else {}
        out.setdefault(meta["cond"], []).append({"dir": d, "meta": meta, "send": jl(os.path.join(d, "send.jsonl")), "recv": jl(os.path.join(d, "recv.jsonl")), "relay": relay})
    return out


def f(x, nd=1):
    return "nan" if x != x else ("%." + str(nd) + "f") % x


def load(rs):
    return "/".join("%.1f" % r["meta"]["load_before"][0] for r in rs)


def first(evs, k):
    for e in evs:
        if e["k"] == k:
            return e
    return None


def relay_over(rs):
    o = [r["relay"].get("send_to_recv", {}) for r in rs]
    return "%s / %s" % (f(max(x.get("overshoot_us_p50", 0) for x in o) / 1000, 2), f(max(x.get("overshoot_us_max", 0) for x in o) / 1000, 1))


def sender_stats(r):
    c = first(r["send"], "closed")
    return c["stats"] if c else {}


def t1():
    print("### T1 baseline live stream (100-byte frames, 50/s, 20 s, one stream)\n")
    print("Delay = receiver holds full frame minus frame production time, ms. Pooled over runs; per-run p99 and worst listed.\n")
    print("| RTT ms | loss % | runs | frames got/sent | median | p99 | worst | per-run p99 | per-run worst | sender lost pkts | relay overshoot p50 / max ms | load avg at start |")
    print("|---|---|---|---|---|---|---|---|---|---|---|---|")
    R = runs("t1")
    for rtt in (0, 50, 150):
        for loss in (0, 1, 5):
            rs = R.get("rtt%d-loss%d" % (rtt, loss), [])
            if not rs:
                continue
            pooled, p99s, worsts, got, sent, lost = [], [], [], 0, 0, []
            for r in rs:
                d = [(e["r"] - e["p"]) / 1000 for e in r["recv"] if e["k"] == "l"]
                pooled += d
                p99s.append(pct(d, 0.99))
                worsts.append(max(d) if d else float("nan"))
                got += len(d)
                sent += sum(1 for e in r["send"] if e["k"] == "lw")
                lost.append(str(sender_stats(r).get("lost_packets", "?")))
            print("| %d | %d | %d | %d/%d | %s | %s | %s | %s | %s | %s | %s | %s |" % (
                rtt, loss, len(rs), got, sent, f(pct(pooled, 0.5)), f(pct(pooled, 0.99)), f(max(pooled)),
                " ".join(f(x) for x in p99s), " ".join(f(x) for x in worsts), " ".join(lost), relay_over(rs), load(rs)))
    print()


def t2():
    print("### T2 live stream while 16 MiB of history is sent (RTT 50 ms)\n")
    print("Live delay is for frames produced between history start and the receiver holding the last history byte. ms. Pooled over runs.\n")
    print("| link | loss % | arrangement | runs | history time s (median; each run) | live median | live p99 | live worst | per-run worst | live median before history | longest wait from production until the stream accepted the live frame, ms (each run) | sender lost pkts | relay queue drops | relay lateness p99 ms (each run) | load avg at start |")
    print("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|")
    R = runs("t2")
    for capname in ("nocap", "cap1MiB"):
        for loss in (0, 1):
            for arr in ("a", "b", "c", "a-sw64k", "c-sw64k", "c-bbr"):
                rs = R.get("%s-loss%d-%s" % (capname, loss, arr), [])
                if not rs:
                    continue
                pooled, before, worsts, hts, blocks, lost, qd = [], [], [], [], [], [], []
                for r in rs:
                    hd = first(r["recv"], "hist_done")
                    hs = first(r["send"], "hist_start")
                    if not hd or not hs:
                        hts.append(float("nan"))
                        continue
                    hts.append((hd["r"] - hd["start"]) / 1e6)
                    live = [e for e in r["recv"] if e["k"] == "l"]
                    d = [(e["r"] - e["p"]) / 1000 for e in live if hs["t"] <= e["p"] <= hd["r"]]
                    pooled += d
                    worsts.append(max(d) if d else float("nan"))
                    before += [(e["r"] - e["p"]) / 1000 for e in live if e["p"] < hs["t"]]
                    blocks.append(max([(e["w1"] - e["p"]) / 1000 for e in r["send"] if e["k"] == "lw"] or [0]))
                    lost.append(str(sender_stats(r).get("lost_packets", "?")))
                    qd.append(str(r["relay"].get("send_to_recv", {}).get("drop_queue", "?")))
                late = " ".join(f(r["relay"].get("send_to_recv", {}).get("overshoot_us_p99", 0) / 1000) for r in rs)
                print("| %s | %d | %s | %d | %s; %s | %s | %s | %s | %s | %s | %s | %s | %s | %s | %s |" % (
                    "1 MiB/s cap" if capname != "nocap" else "no cap", loss, arr, len(rs), f(statistics.median(hts), 2), " ".join(f(x, 2) for x in hts),
                    f(pct(pooled, 0.5)), f(pct(pooled, 0.99)), f(max(pooled) if pooled else float("nan")), " ".join(f(x) for x in worsts),
                    f(pct(before, 0.5)), " ".join(f(x) for x in blocks), " ".join(lost), " ".join(qd), late, load(rs)))
    print()


def t3_run(r):
    prod = {e["idx"]: e["t"] for e in r["send"] if e["k"] == "p"}
    got = [(e["idx"], e["r"]) for e in r["recv"] if e["k"] == "s"]
    if not prod or not got:
        return None
    n = max(prod)
    lags, gi = {}, 0
    for k in range(1, n + 1):
        while gi < len(got) and got[gi][0] < k:
            gi += 1
        if gi == len(got):
            break
        lags[k] = (got[gi][1] - prod[k]) / 1e6
    w = first(r["send"], "t3_written")
    final = [t for i, t in got if i == n]
    t0 = prod[1]
    at = {}
    for sec in (2, 5, 10, 15, 20, 24):
        k = max((i for i in prod if (prod[i] - t0) / 1e6 <= sec), default=None)
        at[sec] = lags.get(k, float("nan"))
    return {"lags": list(lags.values()), "at": at, "stream_bytes": w["stream_bytes"] if w else float("nan"),
            "udp_bytes": r["relay"].get("send_to_recv", {}).get("bytes_in", float("nan")), "states": len(got),
            "final_since_start": (final[0] - t0) / 1e6 if final else float("nan"),
            "final_since_last": (final[0] - prod[n]) / 1e6 if final else float("nan"),
            "prod_secs": (prod[n] - t0) / 1e6, "queue_drops": r["relay"].get("send_to_recv", {}).get("drop_queue", "?")}


def t3():
    print("### T3 slow reader: link capped at 20,000 bytes/s, reply grows to 26,000 bytes in 23-byte pieces, 47 pieces/s (about 24 s of production)\n")
    print("Lag = time from a state being produced until the reader holds that state or a newer one, seconds. Pooled over runs.\n")
    print("| way | runs | stream bytes written (each run) | UDP bytes sender→relay (each run) | messages the reader got | lag median | lag p99 | lag worst | lag for the state produced at 2 / 5 / 10 / 15 / 20 / 24 s (median of runs) | reader holds final text, s after production started (each run) | ...s after the final piece was produced | relay queue drops | load avg at start |")
    print("|---|---|---|---|---|---|---|---|---|---|---|---|---|")
    R = runs("t3")
    for name in ("i", "ii", "iii-sw2k", "iii-sw8k", "iii-sw32k", "iii-default"):
        rs = R.get(name, [])
        res = [x for x in (t3_run(r) for r in rs) if x]
        if not res:
            continue
        pooled = [l for x in res for l in x["lags"]]
        print("| %s | %d | %s | %s | %s | %s | %s | %s | %s | %s | %s | %s | %s |" % (
            name, len(res), " ".join(str(x["stream_bytes"]) for x in res), " ".join(str(x["udp_bytes"]) for x in res),
            " ".join(str(x["states"]) for x in res), f(pct(pooled, 0.5), 2), f(pct(pooled, 0.99), 2), f(max(pooled), 2),
            " / ".join(f(statistics.median(x["at"][s] for x in res), 2) for s in (2, 5, 10, 15, 20, 24)),
            " ".join(f(x["final_since_start"], 1) for x in res), " ".join(f(x["final_since_last"], 2) for x in res),
            " ".join(str(x["queue_drops"]) for x in res), load(rs)))
    print()


def t4a():
    print("### T4a relay drops everything for a while, then recovers (live stream 50/s)\n")
    print("| condition | run | blackout starts at s | connection survived | frames got/sent | blackout length s | first frame after recovery, ms after blackout end | worst frame delay ms | caught up (delay back under baseline+20 ms), ms after blackout end | error | load avg |")
    print("|---|---|---|---|---|---|---|---|---|---|---|")
    R = runs("t4a")
    for cond in sorted(R):
        for i, r in enumerate(R[cond]):
            rel = r["relay"]
            bs, be = rel.get("blackout_start_us", 0), rel.get("blackout_end_us", 0)
            live = [e for e in r["recv"] if e["k"] == "l"]
            sent = sum(1 for e in r["send"] if e["k"] == "lw")
            errs = [e for e in r["recv"] if e["k"] in ("stream_err", "fatal", "accept_err")]
            base = pct([(e["r"] - e["p"]) / 1000 for e in live if e["r"] < bs], 0.5)
            before = [e for e in live if e["r"] <= be]
            after = [e for e in live if e["r"] > be]
            caught = next((e for e in after if (e["r"] - e["p"]) / 1000 < base + 20), None)
            err = "; ".join("%s at %.1f s after blackout start" % (e["e"], (e["t"] - bs) / 1e6) for e in errs)
            print("| %s | %d | %.2f | %s | %d/%d | %s | %s | %s | %s | %s | %.1f |" % (
                cond, i, (bs - rel.get("first_pkt_us", 0)) / 1e6, "yes" if not errs and first(r["recv"], "stream_end") else "NO", len(live), sent,
                f((be - bs) / 1e6), f((after[0]["r"] - be) / 1000) if after else "none",
                f(max((e["r"] - e["p"]) / 1000 for e in live)) if live else "-", f((caught["r"] - be) / 1000) if caught else "never", err or "-", r["meta"]["load_before"][0]))
    print()


def t4b():
    print("### T4b close, reconnect, continue from a frame number\n")
    print("Time from calling connect until the first resumed frame is held, ms. 5 reconnects per process.\n")
    print("| RTT ms | handshake | samples | 0-RTT data sent / accepted | median | p99 | worst | best | load avg at start |")
    print("|---|---|---|---|---|---|---|---|---|")
    R = runs("t4b")
    for rtt in (0, 50, 150):
        for variant in ("initial", "full", "0rtt"):
            if variant == "initial":
                rs = R.get("rtt%d-full" % rtt, []) + R.get("rtt%d-0rtt" % rtt, [])
            else:
                rs = R.get("rtt%d-%s" % (rtt, variant), [])
            ev = [e for r in rs for e in r["recv"] if e["k"] == "reconnect" and e["variant"] == variant]
            if not ev:
                continue
            d = [e["first_frame_us"] / 1000 for e in ev]
            sent0 = sum(1 for e in ev if e["sent_0rtt"])
            acc = sum(1 for e in ev if e["zero_rtt_accepted"] is True)
            fatal = sum(1 for r in rs for e in r["recv"] if e["k"] == "fatal")
            print("| %d | %s | %d%s | %d / %d | %s | %s | %s | %s | %s |" % (
                rtt, {"initial": "first connection of the process (full)", "full": "full (fresh client state)", "0rtt": "0-RTT resumption"}[variant],
                len(d), " (+%d fatal)" % fatal if fatal else "", sent0, acc, f(pct(d, 0.5)), f(pct(d, 0.99)), f(max(d)), f(min(d)), load(rs)))
    print()


def idle():
    print("### Idle timeout and keep-alive (RTT 50 ms, no application data after the hello)\n")
    print("| condition | run | receiver saw | after s | reason | sender saw close after s (since hello) | relay packets per second after the first 2 s, receiver→sender | sender→receiver |")
    print("|---|---|---|---|---|---|---|---|")
    R = runs("idle")
    for cond in sorted(R):
        for i, r in enumerate(R[cond]):
            c = first(r["recv"], "idle_closed") or first(r["recv"], "idle_still_open") or {"k": "?", "after_us": 0}
            sc, sh = first(r["send"], "closed"), first(r["send"], "hello")
            def tl(d):
                v = r["relay"].get(d, {}).get("per_sec_pkts", [])
                return " ".join("%d@%ds" % (n, s) for s, n in enumerate(v) if n and s >= 2) or "none"
            print("| %s | %d | %s | %.2f | %s | %s | %s | %s |" % (cond, i, c["k"], c["after_us"] / 1e6, c.get("reason", "-"),
                  "%.2f (%s)" % ((sc["t"] - sh["t"]) / 1e6, sc["reason"][:40]) if sc and sh else "-", tl("recv_to_send"), tl("send_to_recv")))
    print()


if __name__ == "__main__":
    which = sys.argv[1:] or ["t1", "t2", "t3", "t4a", "t4b", "idle"]
    for w in which:
        globals()[w]()
