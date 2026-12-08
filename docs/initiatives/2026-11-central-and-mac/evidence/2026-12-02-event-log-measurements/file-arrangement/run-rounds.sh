#!/bin/sh
# Runs the 8 configurations x 3 interleaved rounds; one fresh data dir per run, deleted after the run is recorded.
W=$(cd "$(dirname "$0")" && pwd)
BIN=$W/target/release/file_arrangement
ORDER="A:full B:full C:full D:full A:ff B:ff C:ff D:ff"
REVERSED="D:ff C:ff B:ff A:ff D:full C:full B:full A:full"
for round in 1 2 3; do
  if [ $round = 2 ]; then list=$REVERSED; else list=$ORDER; fi
  for cfg in $list; do
    arr=${cfg%%:*}; sync=${cfg##*:}
    load=$(sysctl -n vm.loadavg | awk '{print $2}')
    data=$W/data-r$round-$arr-$sync
    rm -rf "$data"
    line=$("$BIN" "$arr" "$sync" "$W/events" "$data" "$round")
    end_load=$(sysctl -n vm.loadavg | awk '{print $2}')
    echo "{\"load1_start\":$load,\"load1_end\":$end_load,${line#\{}" >> "$W/results.jsonl"
    rm -rf "$data"
  done
done
echo ALL-DONE >> "$W/results.jsonl"
