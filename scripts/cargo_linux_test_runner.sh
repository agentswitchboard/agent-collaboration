#!/usr/bin/env bash
set -euo pipefail
executable="$1"
shift
# Test binaries share neither SQLite sidecars nor temporary names with peers.
if [[ "${executable%/*}" == */deps ]]; then
  root="${TMPDIR:-/tmp}"
  private="${root%/}/t$$"
  if ! mkdir -m 700 "$private" 2>/dev/null; then
    # A PID can be reused after its process and SQLite workers have exited.
    [[ -d "$private" && ! -L "$private" && -O "$private" ]] || exit 1
    chmod 700 "$private"
  fi
  export TMPDIR="$private"
fi
exec "$executable" "$@"
