#!/usr/bin/env python3
"""Re-run the runs of a series that never started (port taken by another experiment), into the same directories."""
import json, sys, os
from concurrent.futures import ThreadPoolExecutor
import run_bf
series = sys.argv[1]
runs = json.load(open(os.path.join(run_bf.OUT, series, "runs.json")))
jobs = [(series, r["link"], r["size"], r["treatment"], r["rep"]) for r in runs if r.get("bad") or r["errors"] or r["timed_out"]]
run_bf.NEXT[0] = int(sys.argv[2]) if len(sys.argv) > 2 else 58700
print("rerun", jobs, flush=True)
with ThreadPoolExecutor(max_workers=len(jobs)) as ex:
    list(ex.map(run_bf.run_job, jobs))
