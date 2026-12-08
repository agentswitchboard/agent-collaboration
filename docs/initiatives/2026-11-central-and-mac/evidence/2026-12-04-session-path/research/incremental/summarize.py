import json, sys, collections
rows = collections.defaultdict(list)
for path in sys.argv[1:]:
    for line in open(path):
        line = line.strip()
        if not line.startswith('{'): continue
        d = json.loads(line); r = d['result']
        mode = d.get('mode', 'dev' if r['impl'] == 'tsdb' else 'n/a')
        if path.endswith('results.jsonl') and r['impl'] == 'tsdb' and d['round'] == 1: mode = 'dev-NO-SUBSCRIBER(invalid)'
        rows[(r['view'], r['impl'], mode)].append(r)
def rng(xs, f='%.3f'): return (f % min(xs)) + '–' + (f % max(xs)) if len(xs) > 1 else f % xs[0]
print('| view | impl | mode | runs | changes/run | median ms | p99 ms | worst ms | heap MB after load | RSS MB after load | correct |')
print('|---|---|---|---|---|---|---|---|---|---|---|')
for k in sorted(rows):
    rs = rows[k]
    heap = [r['heapMB'] for r in rs if 'heapMB' in r]; rss = [r['rssMB'] for r in rs if 'rssMB' in r]
    print('| %s | %s | %s | %d | %d | %s | %s | %s | %s | %s | %s |' % (k[0], k[1], k[2], len(rs), rs[0]['n'], rng([r['median_ms'] for r in rs], '%.4f'), rng([r['p99_ms'] for r in rs]), rng([r['max_ms'] for r in rs], '%.2f'), rng(heap, '%.1f') if heap else '-', rng(rss, '%.1f') if rss else '-', '/'.join(str(r['correct']) for r in rs)))
