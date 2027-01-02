#!/usr/bin/env bash
set -euo pipefail
executable="$1"
shift
# Test binaries share neither SQLite sidecars nor temporary names with peers.
if [[ "${executable%/*}" == */deps ]]; then
  root="${TMPDIR:-/tmp}"
  while [[ "$root" != "/" && "$root" == */ ]]; do
    root="${root%/}"
  done
  if [[ ${#root} -gt 32 && -w /tmp ]]; then
    root=/tmp
  fi
  private="$(mktemp -d "${root%/}/tXXXXXX")"
  chmod 700 "$private"

  cleanup_test_tmpdir() {
    if [[ -n "${private:-}" && -d "$private" && ! -L "$private" && -O "$private" ]]; then
      if ! rm -rf -- "$private" 2>/dev/null; then
        chmod u+rwx -- "$private" 2>/dev/null || true
        find "$private" -type d ! -perm -u+rwx -exec chmod u+rwx -- {} \; 2>/dev/null || true
        rm -rf -- "$private" 2>/dev/null || true
      fi
    fi
    private=""
  }

  child_pid=""
  received_signal=""
  forward_test_signal() {
    local sig="$1"
    received_signal="$sig"
    trap '' HUP INT TERM
    set +e
    if [[ -n "${child_pid:-}" ]]; then
      kill -s "$sig" "$child_pid" 2>/dev/null || true
      local wait_attempts=0
      while kill -0 "$child_pid" 2>/dev/null && (( wait_attempts < 16 )); do
        wait "$child_pid" 2>/dev/null || true
        wait_attempts=$((wait_attempts + 1))
      done
    fi
    cleanup_test_tmpdir
    trap - EXIT HUP INT TERM
    kill -s "$sig" "$$"
    case "$sig" in
      HUP) exit 129 ;;
      INT) exit 130 ;;
      TERM) exit 143 ;;
      *) exit 1 ;;
    esac
  }

  trap cleanup_test_tmpdir EXIT
  trap 'forward_test_signal HUP' HUP
  trap 'forward_test_signal INT' INT
  trap 'forward_test_signal TERM' TERM

  stdin_fd_open=0
  if { exec 3<&0; } 2>/dev/null; then
    stdin_fd_open=1
  fi

  # Non-interactive background jobs ignore SIGINT and SIGQUIT by POSIX rule.
  # Restore default dispositions in the child before exec so forwarded SIGINT
  # reaches children with default handlers on both bash 5 and macOS bash 3.2.
  if [[ "$stdin_fd_open" == 1 ]]; then
    if (( BASH_VERSINFO[0] >= 5 )); then
      ( trap - INT QUIT; TMPDIR="$private" exec "${executable}" "$@" ) <&3 3<&- &
    elif command -v perl >/dev/null 2>&1; then
      TMPDIR="$private" perl -e '$SIG{INT}="DEFAULT"; $SIG{QUIT}="DEFAULT"; exec { $ARGV[0] } @ARGV; exit($! == 2 ? 127 : 126)' -- "${executable}" "$@" <&3 3<&- &
    else
      TMPDIR="$private" "${executable}" "$@" <&3 3<&- &
    fi
    child_pid=$!
    exec 3<&-
  else
    if (( BASH_VERSINFO[0] >= 5 )); then
      ( trap - INT QUIT; TMPDIR="$private" exec "${executable}" "$@" ) <&- &
    elif command -v perl >/dev/null 2>&1; then
      TMPDIR="$private" perl -e '$SIG{INT}="DEFAULT"; $SIG{QUIT}="DEFAULT"; exec { $ARGV[0] } @ARGV; exit($! == 2 ? 127 : 126)' -- "${executable}" "$@" <&- &
    else
      TMPDIR="$private" "${executable}" "$@" <&- &
    fi
    child_pid=$!
  fi

  set +e
  wait "$child_pid"
  status=$?
  set -e
  if [[ -n "$received_signal" ]]; then
    cleanup_test_tmpdir
    trap - EXIT HUP INT TERM
    kill -s "$received_signal" "$$"
  fi
  cleanup_test_tmpdir
  trap - EXIT HUP INT TERM
  exit "$status"
fi
exec "${executable}" "$@"
