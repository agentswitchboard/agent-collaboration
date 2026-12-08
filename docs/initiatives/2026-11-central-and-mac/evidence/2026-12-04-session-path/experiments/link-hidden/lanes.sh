#!/bin/zsh
# Runs the link-hidden scenarios in four parallel lanes (separate tmux servers), two rounds each.
# Usage: lanes.sh <scratch root>
set -eu
HERE=${0:A:h}
S=$1
typeset -A LANES
LANES=(
  l1 "control-120s shown-120s"
  l2 "hidden-burst-120s hidden-whole-120s"
  l3 "control-3s shown-3s hidden-burst-3s hidden-whole-3s control-30s shown-30s hidden-burst-30s hidden-whole-30s"
  l4 "control-30s-P1 shown-30s-P1 hidden-burst-30s-P1 control-30s-P2 shown-30s-P2 hidden-burst-30s-P2"
)
for lane in ${(k)LANES}; do
  mkdir -p $S/$lane/runs
  ln -sfn $S/bin $S/$lane/bin
  ln -sfn $S/scenarios $S/$lane/scenarios
  ( for round in 1 2; do for name in ${=LANES[$lane]}; do $HERE/run.sh $S/$lane $name 400 | tail -1; done; done > $S/$lane/lane.log 2>&1 ) &
done
wait
echo all lanes done
