#!/bin/bash
# Follow-up: one more TanStack DB round in default (development) mode, three in production mode,
# then the 235 KB sensitivity run for every implementation, three rounds of 10 seconds.
cd "$(dirname "$0")/.."
for v in v2 v3; do echo "{\"round\":4,\"mode\":\"dev\",\"result\":$(bun bench/run.ts $v tsdb 30 2>/dev/null | tail -1)}"; done
for round in 1 2 3; do for v in v2 v3; do echo "{\"round\":$round,\"mode\":\"production\",\"result\":$(NODE_ENV=production bun bench/run.ts $v tsdb 30 2>/dev/null | tail -1)}"; done; done
for round in 1 2 3; do for i in hand sqlite ivm; do echo "{\"round\":$round,\"mode\":\"n/a\",\"result\":$(bun bench/run-big.ts $i 10 2>/dev/null | tail -1)}"; done
  echo "{\"round\":$round,\"mode\":\"production\",\"result\":$(NODE_ENV=production bun bench/run-big.ts tsdb 10 2>/dev/null | tail -1)}"; done
