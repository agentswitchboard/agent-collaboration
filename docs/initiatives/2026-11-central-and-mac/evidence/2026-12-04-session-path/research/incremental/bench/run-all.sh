#!/bin/bash
# Three rounds; within each round every view x implementation runs once, in its own process, one at a time.
cd "$(dirname "$0")/.."
for round in 1 2 3; do
  for v in v2 v3; do
    for i in hand sqlite tsdb ivm; do
      echo "{\"round\":$round,\"load1\":\"$(sysctl -n vm.loadavg | awk '{print $2}')\",\"result\":$(bun bench/run.ts $v $i 30 2>/dev/null | tail -1)}"
    done
  done
done
