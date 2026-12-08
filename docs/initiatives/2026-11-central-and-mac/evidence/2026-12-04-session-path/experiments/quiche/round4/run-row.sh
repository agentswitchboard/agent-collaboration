#!/bin/bash
set -eu
dir="$(cd "$(dirname "$0")" && pwd)"
label="$1"
profile="$2"
qbin="$3"
qarm="$4"
pbin="$5"
parm="$6"
for kind in quinn patched; do
  if [ "$kind" = quinn ]; then bin="$qbin"; arm="$qarm"; controllers=(cubic bbr)
  else bin="$pbin"; arm="$parm"; controllers=(cubic bbr2)
  fi
  [ "$arm" != skip ] || continue
  for cc in "${controllers[@]}"; do
    for seed in 29 83 181; do
      cell="$dir/tables/raw/$label-$profile-$kind-$cc-$seed"
      code=0
      "$dir/bin/$bin" "$arm" "$profile" "$cc" "$seed" > "$cell.log" 2>&1 || code=$?
      printf '%s\n' "$code" > "$cell.exit"
    done
  done
done
node "$dir/record-row.mjs" "$dir" "$label" "$profile" "$qarm" "$parm"
