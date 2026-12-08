#!/bin/zsh
# Run one client-load scenario in an isolated tmux server at 140x45, with a separate pane poller.
# Usage: run.sh <results root> <scenario name> [timeout seconds] [poll pause ms]
set -eu
zmodload zsh/datetime
HERE=${0:A:h}
ROOT=$1
NAME=$2
TIMEOUT=${3:-180}
POLL_PAUSE=${4:-5}
TMUX_BIN=/opt/homebrew/bin/tmux
cd $ROOT
SOCK=./tmux.sock  # relative: absolute path exceeds the Unix socket length limit
OUT=$ROOT/runs/$NAME-$(date +%H%M%S)
mkdir -p $OUT/home $OUT/tmp
TARGET="load-$NAME"
echo "start $(sysctl -n vm.loadavg) $(date +%H:%M:%S)" > $OUT/loadavg.txt
bun $HERE/poll.ts $TMUX_BIN $ROOT $SOCK $TARGET $OUT $POLL_PAUSE 2>>$OUT/poller.log &
POLLER=$!
sleep 0.4  # let the poller reach its loop before the process under test starts
echo $EPOCHREALTIME > $OUT/spawn-epoch.txt
$TMUX_BIN -f /dev/null -S $SOCK new-session -d -s $TARGET -x 140 -y 45 \
  "/usr/bin/env -i HOME=$OUT/home TMPDIR=$OUT/tmp PATH=/usr/bin:/bin TERM=tmux-256color LANG=en_US.UTF-8 \
   $ROOT/bin/client-load --scenario $ROOT/scenarios/$NAME.json --out $OUT --tmux $TMUX_BIN \
   --tmux-socket $SOCK --tmux-cwd $ROOT --tmux-target $TARGET 2>>$OUT/stderr.log"
$TMUX_BIN -S $SOCK set-option -t $TARGET remain-on-exit on >/dev/null
PANE_PID=$($TMUX_BIN -S $SOCK display-message -p -t $TARGET '#{pane_pid}')
# `ps` resident size twice a second (kilobytes). It counts the mapped executable's pages, which the
# in-process figure (macOS physical footprint) leaves out, so both are kept.
( while [[ ! -e $OUT/STOP ]]; do echo "$EPOCHREALTIME $(ps -o rss= -p $PANE_PID 2>/dev/null)" >> $OUT/ps.log; sleep 0.5; done ) &
PS_SAMPLER=$!
for i in $(seq 1 $((TIMEOUT * 4))); do
  [[ -e $OUT/DONE ]] && break
  if [[ "$($TMUX_BIN -S $SOCK display-message -p -t $TARGET '#{pane_dead}')" == "1" ]]; then
    echo "pane died" >> $OUT/runner.log
    break
  fi
  sleep 0.25
done
[[ -e $OUT/DONE ]] || echo "no DONE after ${TIMEOUT}s" >> $OUT/runner.log
sleep 0.3
ps -o pid=,rss=,%cpu=,time= -p $PANE_PID > $OUT/ps-end.txt 2>/dev/null || true
# macOS's own breakdown of the process's memory at the end of the run (dirty against reclaimable).
footprint -p $PANE_PID > $OUT/footprint-end.txt 2>&1 || true
$TMUX_BIN -S $SOCK capture-pane -p -t $TARGET > $OUT/zz-final-pane.txt
touch $OUT/STOP
wait $POLLER $PS_SAMPLER 2>/dev/null || true
$TMUX_BIN -S $SOCK kill-session -t $TARGET
echo "end $(sysctl -n vm.loadavg) $(date +%H:%M:%S)" >> $OUT/loadavg.txt
echo $OUT
