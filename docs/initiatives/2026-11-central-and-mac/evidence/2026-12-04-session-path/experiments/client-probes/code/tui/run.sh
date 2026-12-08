#!/bin/zsh
# Run one probe scenario in an isolated tmux server at 140x45 with a separate pane watcher.
# Usage: run.sh <out root (holds bin-probe)> <scenario> [timeout s]
set -eu
zmodload zsh/datetime
HERE=${0:A:h}
ROOT=$1; NAME=$2; TIMEOUT=${3:-120}
TMUX_BIN=/opt/homebrew/bin/tmux
cd $ROOT
SOCK=./tmux.sock
OUT=$ROOT/runs/$NAME-$(date +%H%M%S)
mkdir -p $OUT/home $OUT/tmp
TARGET="probe-$NAME"
echo "start $(sysctl -n vm.loadavg) $(date +%H:%M:%S)" > $OUT/loadavg.txt
bun $HERE/pane-watch.ts $TMUX_BIN $ROOT $SOCK $TARGET $OUT 2>>$OUT/watch.log &
WATCH=$!
sleep 0.4
$TMUX_BIN -f /dev/null -S $SOCK new-session -d -s $TARGET -x 140 -y 45 \
  "/usr/bin/env -i HOME=$OUT/home TMPDIR=$OUT/tmp PATH=/usr/bin:/bin TERM=tmux-256color LANG=en_US.UTF-8 \
   nice -n 10 $ROOT/bin-probe --scenario $NAME --out $OUT --tmux $TMUX_BIN --tmux-socket $SOCK --tmux-cwd $ROOT --tmux-target $TARGET 2>>$OUT/stderr.log"
$TMUX_BIN -S $SOCK set-option -t $TARGET remain-on-exit on >/dev/null
for i in $(seq 1 $((TIMEOUT * 4))); do
  [[ -e $OUT/DONE ]] && break
  if [[ "$($TMUX_BIN -S $SOCK display-message -p -t $TARGET '#{pane_dead}')" == "1" ]]; then echo "pane died" >> $OUT/runner.log; break; fi
  sleep 0.25
done
[[ -e $OUT/DONE ]] || echo "no DONE after ${TIMEOUT}s" >> $OUT/runner.log
sleep 0.3
$TMUX_BIN -S $SOCK capture-pane -p -t $TARGET > $OUT/zz-final-pane.txt
touch $OUT/STOP
wait $WATCH 2>/dev/null || true
$TMUX_BIN -S $SOCK kill-session -t $TARGET
$TMUX_BIN -S $SOCK kill-server 2>/dev/null || true
echo "end $(sysctl -n vm.loadavg) $(date +%H:%M:%S)" >> $OUT/loadavg.txt
echo $OUT
