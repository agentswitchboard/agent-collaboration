#!/usr/bin/env python3
import json, statistics as st, sys
from collections import defaultdict
rows = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
def q(xs, p):
    s = sorted(xs); return s[min(len(s) - 1, int(p * len(s)))]
loads = [r["load1"] for r in rows if r["k"] == "load"]
print("load averages (1/5/15 min) at start/end of each repeat:", "; ".join(loads))
print("\n## Memory (Bun, objects already parsed). Per repeat median and p99 over 2000 reads; then across 5 repeats: median of medians [min-max of medians], worst p99, worst single\n")
print("| session items | which | mean page bytes | slice only: median [range] / worst p99 / worst | slice + JSON.stringify: median [range] / worst p99 / worst |")
print("|---|---|---|---|---|")
for items in (378, 10206):
    for which in ("newest", "at"):
        rs = [r for r in rows if r["k"] == "mem" and r["items"] == items and r["which"] == which]
        def col(key):
            meds = [r[key]["median"] for r in rs]
            return "%.4f [%.4f-%.4f] / %.3f / %.3f" % (st.median(meds), min(meds), max(meds), max(r[key]["p99"] for r in rs), max(r[key]["max"] for r in rs))
        print("| %d | %s | %d | %s | %s |" % (items, which, st.median([r["mean_page_bytes"] for r in rs]), col("slice_ms"), col("slice_plus_json_ms")))
print("\n## SQLite warm (one open connection, prepared statement, repeated reads), ms\n")
print("| session items | which | mean page bytes | median of medians [range] | worst p99 | worst single |")
print("|---|---|---|---|---|---|")
for items in (378, 10206):
    for which in ("newest", "at"):
        rs = [r for r in rows if r["k"] == "sqlite_warm" and r["items"] == items and r["which"] == which]
        meds = [r["read_ms"]["median"] for r in rs]
        print("| %d | %s | %d | %.3f [%.3f-%.3f] | %.3f | %.3f |" % (items, which, st.median([r["mean_page_bytes"] for r in rs]), st.median(meds), min(meds), max(meds),
              max(r["read_ms"]["p99"] for r in rs), max(r["read_ms"]["max"] for r in rs)))
print("\n## SQLite first read in a fresh process, ms. 'clone' = APFS clone made just before (file data not in the page cache under that file); 'same' = original file (OS cache warm)\n")
print("| file | session items | which | n | open+prepare median | first read median / p99 / worst | open to page median / worst | second read median |")
print("|---|---|---|---|---|---|---|---|")
for src in ("clone", "same"):
    for s, items in ((1, 378), (2, 10206)):
        for which in ("newest", "at"):
            rs = [r for r in rows if r["k"] == "sqlite_cold" and r["src"] == src and r["session"] == s and r["which"] == which]
            fr = [r["first_read_ms"] for r in rs]; op = [r["open_to_page_ms"] for r in rs]
            print("| %s | %d | %s | %d | %.2f | %.2f / %.2f / %.2f | %.2f / %.2f | %.3f |" % (src, items, which, len(rs), st.median([r["open_prepare_ms"] for r in rs]),
                  st.median(fr), q(fr, .99), max(fr), st.median(op), max(op), st.median([r["second_read_ms"] for r in rs])))
print("\n## Keeping the replica current: one item rewritten at the live rate for 5 s, WAL mode. ms. Across 5 repeats\n")
print("| live rate | transaction | durability | changes made (target) | commits | commit median / p99 / worst | busy ms per s (median [range]) | WAL max bytes | newest-page read during writes median / worst |")
print("|---|---|---|---|---|---|---|---|---|")
for sync in ("NORMAL", "FULL", "FULL+fullfsync"):
    for rate in (47, 363):
        for txn in ("per_change", "batch100ms"):
            rs = [r for r in rows if r["k"] == "write" and r["synchronous"] == sync and r["rate"] == rate and r["txn"] == txn]
            if not rs: continue
            busy = [r["busy_ms_per_s"] for r in rs]
            print("| %d/s x %d B | %s | %s | %d (%d) | %d | %.3f / %.3f / %.2f | %.2f [%.2f-%.2f] | %d | %.3f / %.2f |" % (
                rate, rs[0]["piece_bytes"], txn, sync, st.median([r["changes"] for r in rs]), rate * 5, st.median([r["commits"] for r in rs]),
                st.median([r["commit_ms"]["median"] for r in rs]), max(r["commit_ms"]["p99"] for r in rs), max(r["commit_ms"]["max"] for r in rs),
                st.median(busy), min(busy), max(busy), max(r["wal_max_bytes"] for r in rs),
                st.median([r["newest_read_during_ms"]["median"] for r in rs]), max(r["newest_read_during_ms"]["max"] for r in rs)))
gens = [r for r in rows if r["k"] == "gen"]
