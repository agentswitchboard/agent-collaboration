#!/bin/zsh
# Part B: 5 repeats, each = warm reads (one process), 2 cold trials (8 fresh processes each), write test.
H=/private/tmp/claude-501/research-2026-12-04/exp-open/local
DB=$H/history.db
O=$H/results.jsonl
: > $O
for rep in 0 1 2 3 4; do
  echo "{\"k\":\"load\",\"rep\":$rep,\"when\":\"start\",\"load1\":\"$(sysctl -n vm.loadavg)\"}" >> $O
  bun $H/bench.ts warm $DB $rep >> $O
  python3 $H/cold.py 2 | sed "s/\"trial\": /\"rep\": $rep, \"trial\": /" >> $O
  bun $H/bench.ts write $DB $rep >> $O
  echo "{\"k\":\"load\",\"rep\":$rep,\"when\":\"end\",\"load1\":\"$(sysctl -n vm.loadavg)\"}" >> $O
done
echo finished
