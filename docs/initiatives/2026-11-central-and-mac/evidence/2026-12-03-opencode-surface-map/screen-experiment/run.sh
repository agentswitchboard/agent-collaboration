#!/bin/zsh
# Run one scenario in an isolated tmux server at 140x45 and wait for the script to finish.
# Usage: run.sh <results root> <scenario name>
set -eu
ROOT=$1
NAME=$2
TMUX_BIN=/opt/homebrew/bin/tmux
cd $ROOT
SOCK=./tmux.sock  # relative: absolute path exceeds the Unix socket length limit
OUT=$ROOT/runs/$NAME-$(date +%H%M%S)
mkdir -p $OUT/home $OUT/tmp
TARGET="exp-$NAME"
$TMUX_BIN -f /dev/null -S $SOCK new-session -d -s $TARGET -x 140 -y 45 \
  "/usr/bin/env -i HOME=$OUT/home TMPDIR=$OUT/tmp PATH=/usr/bin:/bin TERM=tmux-256color LANG=en_US.UTF-8 \
   $ROOT/bin/screen-exp --scenario $ROOT/scenarios/$NAME.json --out $OUT --tmux $TMUX_BIN \
   --tmux-socket $SOCK --tmux-cwd $ROOT --tmux-target $TARGET 2>>$OUT/stderr.log"
$TMUX_BIN -S $SOCK set-option -t $TARGET remain-on-exit on >/dev/null
for i in $(seq 1 240); do
  [[ -e $OUT/DONE ]] && break
  if [[ "$($TMUX_BIN -S $SOCK display-message -p -t $TARGET '#{pane_dead}')" == "1" ]]; then
    echo "pane died" >> $OUT/runner.log
    break
  fi
  sleep 0.5
done
sleep 0.5
$TMUX_BIN -S $SOCK capture-pane -p -t $TARGET > $OUT/zz-final-pane.txt
$TMUX_BIN -S $SOCK kill-session -t $TARGET
echo $OUT
