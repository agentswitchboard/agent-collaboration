#!/bin/bash
cd /private/tmp/claude-501/research-2026-12-04/exp-carriage/code
while kill -0 60235 2>/dev/null; do sleep 5; done
python3 run.py queue --reps 5 --conc 24 --port-base 50000 > ../queue.log 2>&1
python3 run.py donly --reps 5 --conc 24 --rtts 20,50,150 --port-base 51000 > ../donly.log 2>&1
python3 run.py matrix --reps 5 --conc 24 --rtts 20 --port-base 52000 > ../matrix20.log 2>&1
python3 run.py matrix --reps 5 --conc 24 --rtts 150 --port-base 54000 > ../matrix150.log 2>&1
echo ALLDONE > ../chain.done
