#!/usr/bin/env python3
"""Cold first reads. Each trial runs in a fresh bun process. 'clone': the file is first copied with
`cp -c` (APFS clone: new file, shared blocks, nothing of it in the page cache under the new vnode),
'same': the original file, already in the OS cache. Order rotates per trial."""
import json, os, subprocess, sys, random
HERE = os.path.dirname(os.path.abspath(__file__))
DB = os.path.join(HERE, "history.db")
trials = int(sys.argv[1]) if len(sys.argv) > 1 else 10
rng = random.Random(7)
cells = [(src, s, w) for src in ("clone", "same") for s in (1, 2) for w in ("newest", "at")]
for t in range(trials):
    rng.shuffle(cells)
    for src, s, w in cells:
        pos = rng.randrange(0, (378 if s == 1 else 10206) - 20)
        path = DB
        if src == "clone":
            path = os.path.join(HERE, "clone-%d.db" % t)
            subprocess.run(["cp", "-c", DB, path], check=True)
        la = os.getloadavg()[0]
        r = subprocess.run(["bun", os.path.join(HERE, "bench.ts"), "cold", path, str(s), w, str(pos)], capture_output=True, text=True)
        d = json.loads(r.stdout.strip().splitlines()[-1])
        d.update({"src": src, "trial": t, "load": la})
        print(json.dumps(d), flush=True)
        if src == "clone":
            for suf in ("", "-wal", "-shm"):
                if os.path.exists(path + suf):
                    os.remove(path + suf)
