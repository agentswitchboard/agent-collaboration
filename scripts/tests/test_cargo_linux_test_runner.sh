#!/usr/bin/env bash
# Exercise the Linux cargo test runner: private per-launch TMPDIR creation,
# >32-byte TMPDIR clamping, stdio and exit code preservation, signal forwarding
# with child cleanup, post-exit temp dir removal, and direct exec for non-deps.
set -euo pipefail

repository_root="$(git rev-parse --show-toplevel)"
runner="$repository_root/scripts/cargo_linux_test_runner.sh"

fixture_root="$(mktemp -d "${TMPDIR:-/tmp}/cargo-linux-test-runner.XXXXXX")"
short_tmp="$(mktemp -d /tmp/ltrXXXXXX)"
cleanup_fixtures() {
  rm -rf "$fixture_root" "$short_tmp"
}
trap cleanup_fixtures EXIT
fixture_root="$(cd "$fixture_root" && pwd)"

dir_mode() {
  if stat --version > /dev/null 2>&1; then
    stat -c '%a' "$1"
  else
    stat -f '%Lp' "$1"
  fi
}

mkdir -p "$fixture_root/target/debug/deps"

# 1. */deps executable gets a unique mode-700 tXXXXXX TMPDIR, preserves stdin,
# stdout, stderr, and exit 0, works with trailing-slash TMPDIR, and removes the
# private directory on exit.
probe_ok="$fixture_root/target/debug/deps/probe_ok-0123456789abcdef"
cat > "$probe_ok" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
stdin_data="$(cat)"
if stat --version > /dev/null 2>&1; then
  mode="$(stat -c '%a' "$TMPDIR")"
else
  mode="$(stat -f '%Lp' "$TMPDIR")"
fi
printf 'marker' > "$TMPDIR/sidecar.txt"
printf 'tmpdir=%s\nmode=%s\nstdin=%s\nargs=%s\n' "$TMPDIR" "$mode" "$stdin_data" "$*"
printf 'probe stderr\n' >&2
EOF
chmod +x "$probe_ok"

for suffix in "" "/"; do
  out_file="$fixture_root/ok.out"
  err_file="$fixture_root/ok.err"
  printf 'hello-from-stdin' | TMPDIR="${short_tmp}${suffix}" "$runner" "$probe_ok" alpha beta > "$out_file" 2> "$err_file"
  reported_tmp="$(sed -n 's/^tmpdir=//p' "$out_file")"
  reported_mode="$(sed -n 's/^mode=//p' "$out_file")"
  reported_stdin="$(sed -n 's/^stdin=//p' "$out_file")"
  reported_args="$(sed -n 's/^args=//p' "$out_file")"
  [[ "$reported_tmp" == "$short_tmp"/t?????? ]] || { echo "unexpected TMPDIR ($suffix): $reported_tmp" >&2; exit 1; }
  [[ "$reported_mode" == "700" ]] || { echo "expected mode 700, got $reported_mode" >&2; exit 1; }
  [[ "$reported_stdin" == "hello-from-stdin" ]] || { echo "stdin lost: $reported_stdin" >&2; exit 1; }
  [[ "$reported_args" == "alpha beta" ]] || { echo "args lost: $reported_args" >&2; exit 1; }
  [[ "$(cat "$err_file")" == "probe stderr" ]] || { echo "stderr mismatch" >&2; exit 1; }
  [[ ! -e "$reported_tmp" ]] || { echo "leaked temp dir after exit 0: $reported_tmp" >&2; exit 1; }
  [[ -z "$(find "$short_tmp" -mindepth 1 -maxdepth 1)" ]] || { echo "leftover entries in $short_tmp" >&2; exit 1; }
done

# Two sequential launches get distinct directory names (unique mktemp, not PID-only).
first_tmp="$(TMPDIR="$short_tmp" "$runner" "$probe_ok" </dev/null 2>/dev/null | sed -n 's/^tmpdir=//p')"
second_tmp="$(TMPDIR="$short_tmp" "$runner" "$probe_ok" </dev/null 2>/dev/null | sed -n 's/^tmpdir=//p')"
[[ "$first_tmp" != "$second_tmp" ]] || { echo "expected unique temp dirs, both were $first_tmp" >&2; exit 1; }
[[ ! -e "$first_tmp" && ! -e "$second_tmp" ]] || { echo "leaked temp dir" >&2; exit 1; }

# 2. Non-zero exit code (42) is preserved and private TMPDIR is still removed.
probe_fail="$fixture_root/target/debug/deps/probe_fail-0123456789abcdef"
cat > "$probe_fail" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
printf 'failed' > "$TMPDIR/file"
printf '%s\n' "$TMPDIR"
printf 'failing stderr\n' >&2
exit 42
EOF
chmod +x "$probe_fail"

status=0
failed_tmp="$(TMPDIR="$short_tmp" "$runner" "$probe_fail" 2>"$fixture_root/fail.err")" || status=$?
[[ "$status" == 42 ]] || { echo "expected exit 42, got $status" >&2; exit 1; }
[[ "$failed_tmp" == "$short_tmp"/t?????? ]] || { echo "unexpected TMPDIR on fail: $failed_tmp" >&2; exit 1; }
[[ "$(cat "$fixture_root/fail.err")" == "failing stderr" ]] || { echo "stderr mismatch on fail" >&2; exit 1; }
[[ ! -e "$failed_tmp" ]] || { echo "leaked temp dir after exit 42: $failed_tmp" >&2; exit 1; }

# 3. Closed stdin (<&-) preserves child stderr and succeeds without runner stderr noise.
probe_closed="$fixture_root/target/debug/deps/probe_closed-0123456789abcdef"
cat > "$probe_closed" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$TMPDIR"
printf 'child stderr with closed stdin\n' >&2
EOF
chmod +x "$probe_closed"

closed_tmp="$(TMPDIR="$short_tmp" "$runner" "$probe_closed" <&- 2>"$fixture_root/closed.err")"
[[ "$(cat "$fixture_root/closed.err")" == "child stderr with closed stdin" ]] || { echo "unexpected stderr on closed stdin: $(cat "$fixture_root/closed.err")" >&2; exit 1; }
[[ "$closed_tmp" == "$short_tmp"/t?????? && ! -e "$closed_tmp" ]] || { echo "bad/leaked temp dir on closed stdin: $closed_tmp" >&2; exit 1; }

# 3b. Passing test that leaves non-writable directories (chmod 500 / 000) inside
# TMPDIR still exits 0 and removes the private directory completely.
probe_ro="$fixture_root/target/debug/deps/probe_ro-0123456789abcdef"
cat > "$probe_ro" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
mkdir -p "$TMPDIR/ro-dir" "$TMPDIR/zero-dir/nested"
printf 'locked' > "$TMPDIR/ro-dir/file"
printf 'hidden' > "$TMPDIR/zero-dir/nested/file"
chmod 400 "$TMPDIR/ro-dir/file"
chmod 500 "$TMPDIR/ro-dir"
chmod 000 "$TMPDIR/zero-dir"
printf '%s\n' "$TMPDIR"
EOF
chmod +x "$probe_ro"

ro_tmp="$(TMPDIR="$short_tmp" "$runner" "$probe_ro" </dev/null)"
[[ "$ro_tmp" == "$short_tmp"/t?????? && ! -e "$ro_tmp" ]] || { echo "leaked non-writable temp dir: $ro_tmp" >&2; exit 1; }
[[ -z "$(find "$short_tmp" -mindepth 1 -maxdepth 1)" ]] || { echo "leftover entries after ro test in $short_tmp" >&2; exit 1; }

# 3c. Child terminated by a signal (SIGABRT) still cleans up its private TMPDIR.
probe_abrt="$fixture_root/target/debug/deps/probe_abrt-0123456789abcdef"
cat > "$probe_abrt" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$TMPDIR"
kill -ABRT "$$"
EOF
chmod +x "$probe_abrt"

status=0
abrt_tmp="$(TMPDIR="$short_tmp" "$runner" "$probe_abrt" </dev/null 2>/dev/null)" || status=$?
[[ "$status" -ne 0 ]] || { echo "expected non-zero status on SIGABRT child" >&2; exit 1; }
[[ "$abrt_tmp" == "$short_tmp"/t?????? && ! -e "$abrt_tmp" ]] || { echo "leaked temp dir after SIGABRT child: $abrt_tmp" >&2; exit 1; }

# 4. Long TMPDIR (> 32 bytes) clamps to /tmp when /tmp is writable and still cleans up.
long_tmp="$fixture_root/a-very-long-temporary-directory-exceeding-32-bytes"
mkdir -p "$long_tmp"
[[ ${#long_tmp} -gt 32 ]]
clamped_tmp="$(TMPDIR="$long_tmp" "$runner" "$probe_closed" </dev/null 2>/dev/null)"
[[ "$clamped_tmp" == /tmp/t?????? ]] || { echo "expected clamped /tmp/tXXXXXX, got $clamped_tmp" >&2; exit 1; }
[[ ! -e "$clamped_tmp" ]] || { echo "leaked clamped temp dir: $clamped_tmp" >&2; exit 1; }
[[ -z "$(find "$long_tmp" -mindepth 1 -maxdepth 1)" ]] || { echo "created dir under unclamped long TMPDIR" >&2; exit 1; }

# 5. SIGTERM, SIGHUP, and SIGINT forward to the child, clean up TMPDIR, leave no
# surviving child process, and terminate the runner with the exact signal.
mkfifo "$fixture_root/ready"
probe_sig="$fixture_root/target/debug/deps/probe_sig-0123456789abcdef"
cat > "$probe_sig" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
on_signal() {
  local sig="$1"
  printf '%s\n' "$sig" > "$SIGNAL_LOG"
  kill "$sleeper" 2>/dev/null || true
  trap - "$sig"
  kill -s "$sig" "$$"
}
trap 'on_signal TERM' TERM
trap 'on_signal HUP' HUP
trap 'on_signal INT' INT
sleep 60 &
sleeper=$!
printf '%s %s\n' "$$" "$TMPDIR" >&6
wait "$sleeper"
EOF
chmod +x "$probe_sig"

for required_sig in HUP INT; do
  if ! "$BASH" -c "trap 'exit 0' $required_sig; kill -$required_sig \"\$\$\"; exit 1"; then
    echo "SIG${required_sig} is ignored. Run the Linux test runner suite with default signal dispositions." >&2
    exit 1
  fi
done

signals=(TERM HUP INT)

exec 6<>"$fixture_root/ready"
for sig in "${signals[@]}"; do
  sig_log="$fixture_root/sig-${sig}.log"
  rm -f "$sig_log"
  if [[ "$sig" == INT ]]; then
    set -m
    TMPDIR="$short_tmp" SIGNAL_LOG="$sig_log" "$runner" "$probe_sig" &
    runner_pid=$!
    set +m
  else
    TMPDIR="$short_tmp" SIGNAL_LOG="$sig_log" "$runner" "$probe_sig" &
    runner_pid=$!
  fi
  IFS=' ' read -r child_pid child_tmp <&6
  [[ -d "$child_tmp" && "$child_tmp" == "$short_tmp"/t?????? ]] || { echo "missing child tmpdir for $sig: $child_tmp" >&2; exit 1; }
  [[ "$(dir_mode "$child_tmp")" == "700" ]] || { echo "bad mode for $sig tmpdir" >&2; exit 1; }
  kill -s "$sig" "$runner_pid"
  status=0
  wait "$runner_pid" 2>/dev/null || status=$?
  case "$sig" in
    HUP) expected_status=129 ;;
    INT) expected_status=130 ;;
    TERM) expected_status=143 ;;
  esac
  [[ "$status" == "$expected_status" ]] || { echo "signal $sig: expected runner status $expected_status, got $status" >&2; exit 1; }
  [[ -f "$sig_log" && "$(cat "$sig_log")" == "$sig" ]] || { echo "signal $sig was not forwarded to child" >&2; exit 1; }
  if kill -0 "$child_pid" 2>/dev/null; then
    kill -KILL "$child_pid" 2>/dev/null || true
    echo "signal $sig left surviving child process $child_pid" >&2
    exit 1
  fi
  [[ ! -e "$child_tmp" ]] || { echo "signal $sig leaked temp dir: $child_tmp" >&2; exit 1; }
  [[ -z "$(find "$short_tmp" -mindepth 1 -maxdepth 1)" ]] || { echo "signal $sig left entries in $short_tmp" >&2; exit 1; }
done

# 5b. Forwarded SIGINT terminates a child with NO custom INT handler (default action).
probe_default_int="$fixture_root/target/debug/deps/probe_default_int-0123456789abcdef"
cat > "$probe_default_int" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
printf '%s %s\n' "$$" "$TMPDIR" >&6
exec sleep 60
EOF
chmod +x "$probe_default_int"

set -m
TMPDIR="$short_tmp" "$runner" "$probe_default_int" &
runner_pid=$!
set +m
IFS=' ' read -r child_pid child_tmp <&6
[[ -d "$child_tmp" && "$child_tmp" == "$short_tmp"/t?????? ]] || { echo "missing child tmpdir for default INT: $child_tmp" >&2; exit 1; }
kill -INT "$runner_pid"
status=0
wait "$runner_pid" 2>/dev/null || status=$?
[[ "$status" == 130 ]] || { echo "default INT: expected runner status 130, got $status" >&2; exit 1; }
if kill -0 "$child_pid" 2>/dev/null; then
  kill -KILL "$child_pid" 2>/dev/null || true
  echo "default INT left surviving child process $child_pid" >&2
  exit 1
fi
[[ ! -e "$child_tmp" ]] || { echo "default INT leaked temp dir: $child_tmp" >&2; exit 1; }
[[ -z "$(find "$short_tmp" -mindepth 1 -maxdepth 1)" ]] || { echo "default INT left entries in $short_tmp" >&2; exit 1; }
exec 6>&-

# 6. Non-*/deps executable runs via direct exec with no private temp dir created.
probe_bin="$fixture_root/target/debug/codex-router"
cat > "$probe_bin" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
printf '%s %s\n' "$$" "$TMPDIR"
EOF
chmod +x "$probe_bin"

TMPDIR="$short_tmp" "$runner" "$probe_bin" > "$fixture_root/bin.out" &
bin_runner_pid=$!
wait "$bin_runner_pid"
IFS=' ' read -r bin_child_pid bin_tmpdir < "$fixture_root/bin.out"
[[ "$bin_child_pid" == "$bin_runner_pid" ]] || { echo "non-deps did not exec directly (runner=$bin_runner_pid child=$bin_child_pid)" >&2; exit 1; }
[[ "$bin_tmpdir" == "$short_tmp" ]] || { echo "non-deps modified TMPDIR: $bin_tmpdir" >&2; exit 1; }
[[ -z "$(find "$short_tmp" -mindepth 1 -maxdepth 1)" ]] || { echo "non-deps created temp entries in $short_tmp" >&2; exit 1; }

echo "cargo linux test runner: all checks passed"
