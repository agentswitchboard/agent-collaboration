#!/usr/bin/env python3
"""Tables from runs.jsonl (analyze_carrier.py output).
Usage: summarize_carrier.py runs.jsonl [more.jsonl ...] --tables <dir>
Writes <dir>/results-<link>.md, <dir>/paired.md, <dir>/paired.json."""
import json, math, os, random, statistics, sys

ARMS = ["r", "r-new", "r-expire", "d", "d-new", "r-ordered", "d-hist"]
CELLS = ["fg", "six", "outage", "fg-outage", "lossmark", "revack", "deep-x"]
INF = float("inf")


def num(v):
    if v is None: return None
    if v == "censored": return INF
    return float(v)


def med(xs):
    xs = [x for x in xs if x is not None]
    return statistics.median(xs) if xs else None


def f(v, d=0):
    if v is None: return "-"
    if v == INF: return "cens"
    return ("%.*f" % (d, v))


def rng(xs, d=0):
    xs = [x for x in xs if x is not None]
    if not xs: return "-"
    return "%s-%s" % (f(min(xs), d), f(max(xs), d))


def boot_ci(xs, n=2000, lo=0.05, hi=0.95):
    """Percentile bootstrap of the median of paired differences (seeded, so tables are reproducible)."""
    xs = [x for x in xs if x is not None and x not in (INF, -INF)]
    if len(xs) < 3: return None
    rnd = random.Random(12345)
    ms = sorted(statistics.median(rnd.choice(xs) for _ in xs) for _ in range(n))
    return ms[int(lo * n)], ms[int(hi * n) - 1]


def main():
    a = sys.argv[1:]
    tdir = a[a.index("--tables") + 1]
    files = [x for i, x in enumerate(a) if x != "--tables" and (i == 0 or a[i - 1] != "--tables")]
    runs = []
    for fn in files:
        for l in open(fn):
            runs.append(json.loads(l))
    broken = [r for r in runs if r.get("broken") or r["dir"].endswith(".portclash")]
    runs = [r for r in runs if not (r.get("broken") or r["dir"].endswith(".portclash"))]
    print("set aside (broken / port clash):", [(r["dir"], r.get("hard_fail")) for r in broken])
    os.makedirs(tdir, exist_ok=True)
    by = {}
    for r in runs:
        by.setdefault((r["link"], r["cell"], r["arm"]), []).append(r)
    links = sorted({r["link"] for r in runs})
    for link in links:
        L = []
        L.append("# %s link: per-run medians across seeds (spread = min-max across seeds)\n" % link)
        L.append("Source write -> first gateway APPLY covering it (ms). behind = ms more than 250 ms behind per 20 s. cens = censored revisions (sum).\n")
        L.append("| cell | arm | runs | p50 | p99 (spread) | behind/20s (spread) | cens | quiet-tail med/max | cmd p99 | page p99 (>100 ms pages) | bg p99 | bg behind/20s | hard fails |")
        L.append("|---|---|---|---|---|---|---|---|---|---|---|---|---|")
        for cell in CELLS:
            for arm in ARMS:
                rs = by.get((link, cell, arm))
                if not rs: continue
                p99 = [num(r.get("p99")) for r in rs]; beh = [num(r.get("behind_ms_per20s")) for r in rs]
                hf = sum(1 for r in rs if r.get("hard_fail"))
                L.append("| %s | %s | %d | %s | %s (%s) | %s (%s) | %d | %s/%s | %s | %s (%s) | %s | %s | %d |" % (
                    cell, arm, len(rs), f(med([num(r.get("p50")) for r in rs])), f(med(p99)), rng(p99), f(med(beh)), rng(beh),
                    sum(r.get("censored") or 0 for r in rs), f(med([num(r.get("tail_med")) for r in rs])), f(med([num(r.get("tail_max")) for r in rs])),
                    f(med([num(r.get("cmd_p99")) for r in rs])), f(med([num(r.get("page_p99")) for r in rs])),
                    f(sum(r.get("page_over100") or 0 for r in rs)) if any(r.get("page_n") for r in rs) else "-",
                    f(med([num(r.get("bg_p99")) for r in rs])), f(med([num(r.get("bg_behind_ms_per20s")) for r in rs])), hf))
        L.append("\n## Carrier accounting (medians per run)\n")
        L.append("| cell | arm | previews | oversize | repairs | preview B (stream/dg) | repair B | udp tx KB | lost pkts | gate fired | gated s | peak outst | credit/cap stall ticks | resets | dg sent/in pkts/arrived | dg dropped in quinn | peak appq B | peak dgbuf B | relay q peak B |")
        L.append("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|")
        for cell in CELLS:
            for arm in ARMS:
                rs = by.get((link, cell, arm))
                if not rs: continue
                m = lambda k: med([num(r.get(k)) for r in rs])
                pvb = med([num((r.get("bytes") or {}).get("Preview", 0) + (r.get("bytes") or {}).get("Ordered", 0) + (r.get("dg_bytes") or 0)) for r in rs])
                rpb = med([num((r.get("bytes") or {}).get("Repair", 0)) for r in rs])
                L.append("| %s | %s | %s | %s | %s | %s | %s | %s | %s | %s | %s | %s | %s/%s | %s | %s/%s/%s | %s | %s | %s | %s |" % (
                    cell, arm, f(m("previews")), f(m("oversize")), f(m("repairs_sent")), f(pvb), f(rpb), f((m("udp_tx_bytes") or 0) / 1024),
                    f(m("lost_packets")), f(m("gate_events")), f((m("gated_us") or 0) / 1e6, 1), f(m("peak_outstanding")), f(m("credit_stall_ticks")), f(m("cap_stall_ticks")),
                    f((m("resets_expire") or 0) + (m("resets_focus") or 0)), f(m("dg_ok")), f(m("dg_tx_frames")), f(m("dg_arrived")), f(m("dg_dropped_in_quinn")),
                    f(m("peak_appq")), f(m("peak_dgocc")), f(m("relay_q_peak"))))
        oc = [(cell, arm) for cell in ("outage", "fg-outage") for arm in ARMS if (link, cell, arm) in by]
        if oc:
            L.append("\n## Outage recovery (medians, spread across seeds; ms)\n")
            L.append("| cell | arm | link return -> focus received | focus received -> first useful apply | focus received -> all text written before it covered | return -> pre-return backlog covered | return -> within 250 ms held 2 s |")
            L.append("|---|---|---|---|---|---|---|")
            for cell, arm in oc:
                rs = by[(link, cell, arm)]
                cols = []
                for k in ("ret_to_focus_ms", "focus_to_useful_ms", "focus_to_caught_up_ms", "ret_to_backlog_covered_ms", "ret_to_within250_hold2s_ms"):
                    xs = [num(r.get(k)) for r in rs]
                    cols.append("%s (%s)" % (f(med(xs)), rng(xs)))
                L.append("| %s | %s | %s |" % (cell, arm, " | ".join(cols)))
        open(os.path.join(tdir, "results-%s.md" % link), "w").write("\n".join(L) + "\n")

    # paired differences
    P = ["# Paired differences per seed (A minus B); screen: R competitive if median paired p99 gap <= 50 ms, behind gap <= 1,000 ms per 20 s, command and page p99 gaps <= 100 ms\n"]
    pj = []
    pairs = [("r", "d"), ("r-new", "d-new"), ("r-expire", "d"), ("r-ordered", "d"), ("d-hist", "d"), ("r-new", "r"), ("d-new", "d")]
    for link in links:
        for cell in CELLS:
            for A, B in pairs:
                ra = {r["seed"]: r for r in by.get((link, cell, A), [])}; rb = {r["seed"]: r for r in by.get((link, cell, B), [])}
                seeds = sorted(set(ra) & set(rb))
                if not seeds: continue
                rows = []
                for s in seeds:
                    x, y = ra[s], rb[s]
                    def d(k):
                        u, v = num(x.get(k)), num(y.get(k))
                        if u is None or v is None: return None
                        if u == INF and v == INF: return 0.0
                        return u - v
                    rows.append({"seed": s, "p99": d("p99"), "p50": d("p50"), "behind": d("behind_ms_per20s"), "cmd_p99": d("cmd_p99"), "page_p99": d("page_p99"),
                                 "load": x.get("load_before")})
                mp99 = med([q["p99"] for q in rows]); mbeh = med([q["behind"] for q in rows]); mcmd = med([q["cmd_p99"] for q in rows]); mpage = med([q["page_p99"] for q in rows])
                legs = {"p99": mp99 is not None and mp99 <= 50, "behind": mbeh is not None and mbeh <= 1000, "cmd": mcmd is None or mcmd <= 100, "page": mpage is None or mpage <= 100}
                verdict = "PASS" if all(legs.values()) else "FAIL(" + ",".join(k for k, v in legs.items() if not v) + ")"
                # inconclusive if the per-seed p99 or behind differences straddle the threshold
                st = (any((q["p99"] or 0) > 50 for q in rows) and any((q["p99"] or 0) <= 50 for q in rows)) or \
                     (any((q["behind"] or 0) > 1000 for q in rows) and any((q["behind"] or 0) <= 1000 for q in rows))
                pj.append({"link": link, "cell": cell, "A": A, "B": B, "n": len(rows), "med_p99": mp99, "med_p50": med([q["p50"] for q in rows]), "med_behind": mbeh,
                           "med_cmd": mcmd, "med_page": mpage, "verdict": verdict, "straddles": st, "rows": rows})
                if (A, B) in (("r", "d"), ("r-new", "d-new"), ("r-expire", "d"), ("r-ordered", "d"), ("d-hist", "d"), ("r-new", "r"), ("d-new", "d")):
                    P.append("## %s / %s: %s - %s (n=%d) median p99 %s, p50 %s, behind %s, cmd p99 %s, page p99 %s -> %s%s" % (
                        link, cell, A, B, len(rows), f(mp99, 1), f(med([q["p50"] for q in rows]), 1), f(mbeh), f(mcmd, 1), f(mpage, 1),
                        verdict if (A, B) in (("r", "d"), ("r-new", "d-new"), ("r-expire", "d")) else "(no screen: diagnostic)", "; per-seed legs straddle a threshold" if st else ""))
                ci = boot_ci([q["p99"] for q in rows]); cib = boot_ci([q["behind"] for q in rows])
                pos = sum(1 for q in rows if (q["p99"] or 0) > 0)
                pj[-1].update({"ci_p99": ci, "ci_behind": cib, "seeds_A_worse_p99": pos})
                if (A, B) in (("r", "d"), ("r-new", "d-new"), ("r-expire", "d"), ("r-ordered", "d"), ("d-hist", "d"), ("r-new", "r"), ("d-new", "d")):
                    P.append("90%% bootstrap CI of median paired gap: p99 %s, behind %s; seeds where %s has the worse p99: %d of %d" % (
                        "[%s, %s]" % (f(ci[0]), f(ci[1])) if ci else "-", "[%s, %s]" % (f(cib[0]), f(cib[1])) if cib else "-", A, pos, len(rows)))
                    P.append("per seed p99: " + ", ".join("%d:%s" % (q["seed"], f(q["p99"])) for q in rows))
                    P.append("per seed behind: " + ", ".join("%d:%s" % (q["seed"], f(q["behind"])) for q in rows))
                    if any(q["page_p99"] is not None for q in rows):
                        P.append("per seed page p99: " + ", ".join("%d:%s" % (q["seed"], f(q["page_p99"])) for q in rows))
                    P.append("per seed cmd p99: " + ", ".join("%d:%s" % (q["seed"], f(q["cmd_p99"])) for q in rows))
                    P.append("")
    open(os.path.join(tdir, "paired.md"), "w").write("\n".join(P) + "\n")
    json.dump(pj, open(os.path.join(tdir, "paired.json"), "w"), indent=1)
    print("wrote", tdir)


if __name__ == "__main__":
    main()
