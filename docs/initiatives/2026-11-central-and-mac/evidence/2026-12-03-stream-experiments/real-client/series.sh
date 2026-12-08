#!/bin/zsh
# Runs scenarios round-robin: every scenario once per round, so load changes spread across them.
# Usage: series.sh <results root> <rounds> <timeout seconds> <scenario>...
set -eu
HERE=${0:A:h}
ROOT=$1
ROUNDS=$2
TIMEOUT=$3
shift 3
for round in $(seq 1 $ROUNDS); do
  for name in "$@"; do
    $HERE/run.sh $ROOT $name $TIMEOUT | tail -1
  done
done
