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

  private=""
  child_pid=""
  received_signal=""
  in_critical_section=0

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

  forward_test_signal() {
    local sig="$1"
    received_signal="$sig"
    set +e
    if [[ -n "${child_pid:-}" ]]; then
      trap 'kill -s HUP "$child_pid" 2>/dev/null || true' HUP
      trap 'kill -s INT "$child_pid" 2>/dev/null || true' INT
      trap 'kill -s TERM "$child_pid" 2>/dev/null || true' TERM
      kill -s "$sig" "$child_pid" 2>/dev/null || true
      # If the first forwarded signal landed inside bash's post-fork C trap-reset
      # window (or while bash 3.2's perl shim was starting), retry briefly while
      # the child is still alive so the signal is never lost.
      local resignal_pid=""
      if kill -0 "$child_pid" 2>/dev/null; then
        (
          trap - EXIT HUP INT QUIT TERM
          for delay in 0.05 0.15; do
            sleep "$delay" &
            sp=$!
            trap 'kill "$sp" 2>/dev/null || true; exit 0' TERM
            wait "$sp" 2>/dev/null || exit 0
            kill -s "$sig" "$child_pid" 2>/dev/null || exit 0
          done
        ) </dev/null >/dev/null 2>&1 &
        resignal_pid=$!
      fi
      local wait_attempts=0
      while kill -0 "$child_pid" 2>/dev/null && (( wait_attempts < 16 )); do
        wait "$child_pid" 2>/dev/null || true
        wait_attempts=$((wait_attempts + 1))
      done
      trap '' HUP INT TERM
      if [[ -n "$resignal_pid" ]]; then
        kill -TERM "$resignal_pid" 2>/dev/null || true
        wait "$resignal_pid" 2>/dev/null || true
      fi
    else
      trap '' HUP INT TERM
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

  exit_if_signaled_before_exec() {
    if [[ -n "${received_signal:-}" ]]; then
      case "$received_signal" in
        HUP) exit 129 ;;
        INT) exit 130 ;;
        TERM) exit 143 ;;
        *) exit 1 ;;
      esac
    fi
  }

  on_test_signal() {
    local sig="$1"
    received_signal="$sig"
    if [[ "$in_critical_section" == 1 ]]; then
      return 0
    fi
    forward_test_signal "$sig"
  }

  trap cleanup_test_tmpdir EXIT
  trap 'on_test_signal HUP' HUP
  trap 'on_test_signal INT' INT
  trap 'on_test_signal TERM' TERM

  in_critical_section=1
  private="$(mktemp -d "${root%/}/tXXXXXX")"
  chmod 700 "$private"
  in_critical_section=0
  if [[ -n "$received_signal" ]]; then
    forward_test_signal "$received_signal"
  fi

  stdin_fd_open=0
  if { exec 3<&0; } 2>/dev/null; then
    stdin_fd_open=1
  fi
  if [[ -n "$received_signal" ]]; then
    if [[ "$stdin_fd_open" == 1 ]]; then
      exec 3<&-
    fi
    forward_test_signal "$received_signal"
  fi

  # Non-interactive background jobs ignore SIGINT and SIGQUIT by POSIX rule.
  # Restore default dispositions in the child before exec so forwarded SIGINT
  # reaches children with default handlers on both bash 5 and macOS bash 3.2,
  # and reset parent traps inside the forked subshell before exec so an early
  # signal cannot be swallowed by the parent's critical-section handler.
  in_critical_section=1
  if [[ "$stdin_fd_open" == 1 ]]; then
    if (( BASH_VERSINFO[0] >= 5 )); then
      ( trap - EXIT HUP INT QUIT TERM; exit_if_signaled_before_exec; TMPDIR="$private" exec "${executable}" "$@" ) <&3 3<&- &
    elif command -v perl >/dev/null 2>&1; then
      ( trap - EXIT HUP INT TERM; exit_if_signaled_before_exec; TMPDIR="$private" exec perl -e '$SIG{INT}="DEFAULT"; $SIG{QUIT}="DEFAULT"; exec { $ARGV[0] } @ARGV; exit($! == 2 ? 127 : 126)' -- "${executable}" "$@" ) <&3 3<&- &
    else
      ( trap - EXIT HUP INT TERM; exit_if_signaled_before_exec; TMPDIR="$private" exec "${executable}" "$@" ) <&3 3<&- &
    fi
    child_pid=$!
    exec 3<&-
  else
    if (( BASH_VERSINFO[0] >= 5 )); then
      ( trap - EXIT HUP INT QUIT TERM; exit_if_signaled_before_exec; TMPDIR="$private" exec "${executable}" "$@" ) <&- &
    elif command -v perl >/dev/null 2>&1; then
      ( trap - EXIT HUP INT TERM; exit_if_signaled_before_exec; TMPDIR="$private" exec perl -e '$SIG{INT}="DEFAULT"; $SIG{QUIT}="DEFAULT"; exec { $ARGV[0] } @ARGV; exit($! == 2 ? 127 : 126)' -- "${executable}" "$@" ) <&- &
    else
      ( trap - EXIT HUP INT TERM; exit_if_signaled_before_exec; TMPDIR="$private" exec "${executable}" "$@" ) <&- &
    fi
    child_pid=$!
  fi
  in_critical_section=0
  if [[ -n "$received_signal" ]]; then
    forward_test_signal "$received_signal"
  fi

  set +e
  wait "$child_pid"
  status=$?
  set -e
  if [[ -n "$received_signal" ]]; then
    forward_test_signal "$received_signal"
  fi
  cleanup_test_tmpdir
  trap - EXIT HUP INT TERM
  exit "$status"
fi
exec "${executable}" "$@"
