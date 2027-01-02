#!/usr/bin/env bash
# Exercise the cargo signing runner against fake codesign/security/uname tools:
# it signs the bin targets beside a test binary before running it, never runs
# an executable it cannot sign on a developer machine, and keeps stable
# identifiers for hyphenated bin names.
set -euo pipefail
repository_root="$(git rev-parse --show-toplevel)"
runner="$repository_root/scripts/cargo_debug_signing_runner.sh"
fixture_root="$(mktemp -d "${TMPDIR:-/tmp}/cargo-debug-signing-runner.XXXXXX")"
short_tmp="$(mktemp -d /tmp/dsrXXXXXX)"
trap 'rm -rf "$fixture_root" "$short_tmp"' EXIT
fixture_root="$(cd "$fixture_root" && pwd)"

fake_tools="$fixture_root/bin"
mkdir -p "$fake_tools"
export FIXTURE_SYSTEM
FIXTURE_SYSTEM="$(uname -s)"

# uname: pretend to be macOS so the runner signs, on any CI host.
cat > "$fake_tools/uname" <<'EOF'
#!/usr/bin/env bash
echo Darwin
EOF
# security: one Developer ID identity for the team, unless FAKE_NO_IDENTITY.
cat > "$fake_tools/security" <<'EOF'
#!/usr/bin/env bash
if [[ -z "${FAKE_NO_IDENTITY:-}" ]]; then
  echo '  1) ABCDEF0123456789 "Developer ID Application: Test (974QD84WVC)"'
  echo '  2) FEDCBA9876543210 "Developer ID Application: Later (974QD84WVC)"'
fi
# Exceed pipe capacity after the first match. An early-exiting reader reliably
# breaks the producer; consuming all input must still select only the first ID.
for ((line=0; line<4096; line++)); do
  printf '%s\n' '     trailing identity details that must be consumed without replacing the first match'
done
if [[ -n "${FAKE_SECURITY_FAIL:-}" ]]; then exit 17; fi
echo '     2 valid identities found'
EOF
# codesign: appends a "# SIGNED <identifier>" comment to the file it signs.
# For -dv it reports the last signature comment in real codesign's format:
# SIGNED is this team's Developer ID; ADHOC and WRONGTEAM fixtures carry a
# chosen identifier under an ad-hoc or another team's signature; no comment
# is a linker-signed (ad-hoc) build.
cat > "$fake_tools/codesign" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
if [[ -n "${FAKE_CHECK_LOG:-}" ]]; then
  printf '%s %s\n' "$1" "$2" >> "$FAKE_CHECK_LOG"
fi
case "$1" in
  -dv)
    file="$2"
    marker="$(grep -E '^# (SIGNED|RUNTIME|LEGACY|ADHOC|WRONGTEAM) ' "$file" 2>/dev/null | tail -1 || true)"
    read -r _ kind identifier <<<"${marker:-# LINKER linker-signed}"
    case "$kind" in
      SIGNED) printf 'Identifier=%s\nTeamIdentifier=974QD84WVC\nCodeDirectory v=20500 size=123 flags=0x10300(hard,kill,runtime) hashes=1\n' "$identifier" >&2 ;;
      RUNTIME) printf 'Identifier=%s\nTeamIdentifier=974QD84WVC\nCodeDirectory v=20500 size=123 flags=0x10000(runtime) hashes=1\n' "$identifier" >&2 ;;
      LEGACY) printf 'Identifier=%s\nTeamIdentifier=974QD84WVC\nCodeDirectory v=20400 size=123 flags=0x0(none)\n' "$identifier" >&2 ;;
      WRONGTEAM) printf 'Identifier=%s\nTeamIdentifier=WRONGTEAM1\n' "$identifier" >&2 ;;
      *) printf 'Identifier=%s\nSignature=adhoc\nTeamIdentifier=not set\n' "$identifier" >&2 ;;
    esac
    exit 0
    ;;
  --verify) exit 0 ;;
  --force)
    identifier="" file="" options=""
    while [[ $# -gt 0 ]]; do
      case "$1" in
        --sign) [[ "$2" == ABCDEF0123456789 ]] || exit 19; shift 2 ;;
        --identifier) identifier="$2"; shift 2 ;;
        --options) options="$2"; shift 2 ;;
        --*) shift ;;
        *) file="$1"; shift ;;
      esac
    done
    [[ "$options" == runtime,hard,kill ]] || { echo 'missing --options runtime,hard,kill' >&2; exit 20; }
    if [[ -n "${FAKE_HOLD_SIGNING:-}" ]]; then
      printf 'partial signature\n' > "$file.cstemp"
      echo "$file" >&6
      read -r _ <&7
      exit 21
    fi
    if [[ -n "${FAKE_REBUILD_TWIN:-}" ]]; then
      printf 'new build\n' > "$FAKE_REBUILD_TWIN.new"
      chmod +x "$FAKE_REBUILD_TWIN.new"
      mv -f "$FAKE_REBUILD_TWIN.new" "$FAKE_REBUILD_TWIN"
    fi
    if [[ -n "${FAKE_REWRITE_TWIN:-}" ]]; then
      printf 'changed in place\n' > "$FAKE_REWRITE_TWIN"
    fi
    echo "# SIGNED $identifier" >> "$file"
    echo "$identifier" >> "$FAKE_SIGN_LOG"
    ;;
esac
EOF
# Ubuntu's cp has no Darwin -c. Record the actual request before translating
# it to the byte-copy fallback. On macOS run the real clone-capable command.
cat > "$fake_tools/cp" <<'EOF'
#!/usr/bin/env bash
set -eu
if [[ -n "${FAKE_COPY_LOG:-}" ]]; then echo "$1" >> "$FAKE_COPY_LOG"; fi
if [[ -n "${FAKE_COPY_FAIL:-}" ]]; then echo "copy failed" >&2; exit 22; fi
if [[ "$1" == -cp && "$3" == */deps/*.signing.?????? ]]; then
  if [[ -n "${SWAP_DURING_CLONE:-}" && -e "$SWAP_DURING_CLONE" ]]; then
    mv -f "$SWAP_DURING_CLONE" "$2"
  fi
  if [[ "${REMOVE_DURING_CLONE:-}" == "$2" ]]; then rm -f "$2"; fi
  if [[ "${INTERRUPT_TWIN_COPY:-}" == true ]]; then
    /bin/cp -p "$2" "$3"
    kill -TERM "$PPID"
    exit 0
  fi
fi
if [[ "$1" == -cp && "${REMOVE_DURING_SNAPSHOT:-}" == "$2" ]]; then rm -f "$2"; fi
if [[ "$FIXTURE_SYSTEM" == Linux && "$1" == -cp ]]; then
  shift
  exec /bin/cp -p "$@"
fi
exec /bin/cp "$@"
EOF
# find: the real one, or with FAKE_FIND_FAIL a partial listing then a failure.
real_find="$(command -v find)"
cat > "$fake_tools/find" <<EOF
#!/usr/bin/env bash
if [[ -n "\${FAKE_FIND_FAIL:-}" ]]; then
  printf '%s\\0' "\$1/codex-router"
  exit 1
fi
exec "$real_find" "\$@"
EOF
# mktemp: the real one, or with FAKE_MKTEMP_FAIL_NEXT a failure for the second
# sweep file only.
real_mktemp="$(command -v mktemp)"
cat > "$fake_tools/mktemp" <<EOF
#!/usr/bin/env bash
if [[ -n "\${FAKE_MKTEMP_FAIL_NEXT:-}" && "\$1" == *".next."* ]]; then
  echo "mktemp: no space" >&2
  exit 1
fi
exec "$real_mktemp" "\$@"
EOF
chmod +x "$fake_tools"/*

profile="$fixture_root/target/debug"
mkdir -p "$profile/deps"
make_executable() {
  printf '#!/usr/bin/env bash\necho ran %s\n' "$(basename "$1")" > "$1"
  chmod +x "$1"
}
make_executable "$profile/codex-router"
make_executable "$profile/codex-router-tailnet-verification-host"
make_executable "$profile/deps/integration-0123456789abcdef"
printf 'not executable\n' > "$profile/codex-router.d"

export PATH="$fake_tools:$PATH" FAKE_SIGN_LOG="$fixture_root/sign.log"
unset GITHUB_ACTIONS || true

no_sweep_leftovers() {
  if ls "$profile"/.debug-signing-verified.* > /dev/null 2>&1; then
    echo "sweep left a temporary file" >&2
    exit 1
  fi
}

# 1. A test binary run through the runner signs the bins beside it first.
output="$("$runner" "$profile/deps/integration-0123456789abcdef")"
[[ "$output" == "ran integration-0123456789abcdef" ]]
grep -qx 'dev.shravansunder.codex-router.debug' "$FAKE_SIGN_LOG"
grep -qx 'dev.shravansunder.test.codex-router-tailnet-verification-host' "$FAKE_SIGN_LOG"
grep -qx 'dev.shravansunder.test.integration' "$FAKE_SIGN_LOG"
[[ "$(wc -l < "$FAKE_SIGN_LOG" | tr -d ' ')" == 3 ]]
[[ -s "$profile/.debug-signing-verified" ]]
no_sweep_leftovers

# 2. A second launch with nothing rebuilt signs nothing new.
: > "$FAKE_SIGN_LOG"
"$runner" "$profile/deps/integration-0123456789abcdef" > /dev/null
[[ ! -s "$FAKE_SIGN_LOG" ]]

# 3. An unsigned build put back at a bin path with an OLD modification time
# (Cargo copies keep it) is still signed before the test runs.
make_executable "$fixture_root/saved-codex-router"
touch -t 200001010000 "$fixture_root/saved-codex-router"
cp -p "$fixture_root/saved-codex-router" "$profile/codex-router"
grep -q '^# SIGNED ' "$profile/codex-router" && { echo "fixture already signed" >&2; exit 1; }
"$runner" "$profile/deps/integration-0123456789abcdef" > /dev/null
grep -qx 'dev.shravansunder.codex-router.debug' "$FAKE_SIGN_LOG"
grep -q '^# SIGNED dev.shravansunder.codex-router.debug' "$profile/codex-router"

# 4. A failed or partial listing of the profile directory refuses to run.
: > "$FAKE_SIGN_LOG"
make_executable "$profile/agent-sessions"
if FAKE_FIND_FAIL=1 "$runner" "$profile/deps/integration-0123456789abcdef" > "$fixture_root/scan.out" 2> "$fixture_root/scan.err"; then
  echo "runner ran after a failed scan" >&2
  exit 1
fi
grep -q 'could not list its executables' "$fixture_root/scan.err"
[[ ! -s "$fixture_root/scan.out" ]]
grep -q '^# SIGNED ' "$profile/agent-sessions" && { echo "partial scan signed past its failure" >&2; exit 1; }
no_sweep_leftovers

# 5. Without a signing identity, a developer machine refuses to run anything,
# and leaves no sweep files behind.
make_executable "$profile/deps/integration-fedcba9876543210"
if FAKE_NO_IDENTITY=1 "$runner" "$profile/deps/integration-fedcba9876543210" > "$fixture_root/refused.out" 2> "$fixture_root/refused.err"; then
  echo "runner ran an unsigned executable" >&2
  exit 1
fi
grep -q 'refusing to run unsigned agent-sessions' "$fixture_root/refused.err"
[[ ! -s "$fixture_root/refused.out" ]]
no_sweep_leftovers
"$runner" --sign-only "$profile/agent-sessions"
if FAKE_NO_IDENTITY=1 "$runner" "$profile/deps/integration-fedcba9876543210" > "$fixture_root/refused.out" 2> "$fixture_root/refused.err"; then
  echo "runner ran an unsigned executable" >&2
  exit 1
fi
grep -q 'refusing to run unsigned integration-fedcba9876543210' "$fixture_root/refused.err"
[[ ! -s "$fixture_root/refused.out" ]]
if FAKE_NO_IDENTITY=1 "$runner" --sign-only "$profile/deps/integration-fedcba9876543210" 2> /dev/null; then
  echo "--sign-only reported success without signing" >&2
  exit 1
fi

# A producer error after a matching identity must not be hidden by the parser.
make_executable "$profile/deps/security-error-0123456789abcdef"
if FAKE_SECURITY_FAIL=1 "$runner" --sign-only "$profile/deps/security-error-0123456789abcdef" > "$fixture_root/security.out" 2> "$fixture_root/security.err"; then
  echo "runner signed after security failed" >&2
  exit 1
fi
[[ ! -s "$fixture_root/security.out" ]]
if grep -q '^# SIGNED ' "$profile/deps/security-error-0123456789abcdef"; then
  echo "security failure signed an executable" >&2
  exit 1
fi

# 6. A symlinked executable at the top of the profile directory is still
# checked: refused without an identity, signed before it runs with one.
make_executable "$fixture_root/linked-target"
ln -s "$fixture_root/linked-target" "$profile/linked-tool"
if FAKE_NO_IDENTITY=1 "$runner" "$profile/linked-tool" > "$fixture_root/link.out" 2> "$fixture_root/link.err"; then
  echo "runner ran an unsigned symlinked executable" >&2
  exit 1
fi
[[ ! -s "$fixture_root/link.out" ]]
output="$("$runner" "$profile/linked-tool")"
[[ "$output" == "ran linked-target" ]]
grep -q '^# SIGNED ' "$profile/linked-tool"
no_sweep_leftovers

# 6b. A requested executable whose name the scan skips is still checked.
make_executable "$profile/tool.signing.saved"
if FAKE_NO_IDENTITY=1 "$runner" "$profile/tool.signing.saved" > "$fixture_root/named.out" 2> /dev/null; then
  echo "runner ran an unsigned executable the scan skips" >&2
  exit 1
fi
[[ ! -s "$fixture_root/named.out" ]]
no_sweep_leftovers

# 7. A failure creating the second sweep file refuses and leaves no file.
if FAKE_MKTEMP_FAIL_NEXT=1 "$runner" "$profile/deps/integration-0123456789abcdef" > "$fixture_root/mk.out" 2> /dev/null; then
  echo "runner ran after a failed sweep allocation" >&2
  exit 1
fi
[[ ! -s "$fixture_root/mk.out" ]]
no_sweep_leftovers

# 8. In GitHub Actions the same build runs linker-signed with a warning.
output="$(GITHUB_ACTIONS=true FAKE_NO_IDENTITY=1 "$runner" "$profile/deps/integration-fedcba9876543210" 2> "$fixture_root/ci.err")"
[[ "$output" == "ran integration-fedcba9876543210" ]]
grep -q 'stays linker-signed' "$fixture_root/ci.err"

# 9. An ad-hoc signature carrying the expected identifier is not the debug
# identity: refused without a Developer ID, re-signed with one.
make_executable "$profile/deps/adhoc-0123456789abcdef"
echo '# ADHOC dev.shravansunder.test.adhoc' >> "$profile/deps/adhoc-0123456789abcdef"
: > "$FAKE_SIGN_LOG"
if FAKE_NO_IDENTITY=1 "$runner" "$profile/deps/adhoc-0123456789abcdef" > "$fixture_root/adhoc.out" 2> "$fixture_root/adhoc.err"; then
  echo "runner ran an ad-hoc-signed executable" >&2
  exit 1
fi
grep -q 'refusing to run unsigned adhoc-0123456789abcdef' "$fixture_root/adhoc.err"
[[ ! -s "$fixture_root/adhoc.out" ]]
no_sweep_leftovers
if FAKE_NO_IDENTITY=1 "$runner" --sign-only "$profile/deps/adhoc-0123456789abcdef" 2> /dev/null; then
  echo "--sign-only accepted an ad-hoc signature" >&2
  exit 1
fi
output="$("$runner" "$profile/deps/adhoc-0123456789abcdef")"
[[ "$output" == "ran adhoc-0123456789abcdef" ]]
grep -qx 'dev.shravansunder.test.adhoc' "$FAKE_SIGN_LOG"
[[ "$(tail -1 "$profile/deps/adhoc-0123456789abcdef")" == '# SIGNED dev.shravansunder.test.adhoc' ]]
no_sweep_leftovers

# 10. Another team's signature carrying the expected identifier is not the
# debug identity either. As a bin beside a test binary, the sweep refuses it
# without a Developer ID and re-signs it with one.
make_executable "$profile/agent-collaboration"
echo '# WRONGTEAM dev.shravansunder.agent-collaboration.debug' >> "$profile/agent-collaboration"
: > "$FAKE_SIGN_LOG"
if FAKE_NO_IDENTITY=1 "$runner" "$profile/deps/integration-0123456789abcdef" > "$fixture_root/team.out" 2> "$fixture_root/team.err"; then
  echo "runner ran beside another team's signature" >&2
  exit 1
fi
grep -q 'refusing to run unsigned agent-collaboration' "$fixture_root/team.err"
[[ ! -s "$fixture_root/team.out" ]]
no_sweep_leftovers
if FAKE_NO_IDENTITY=1 "$runner" --sign-only "$profile/agent-collaboration" 2> /dev/null; then
  echo "--sign-only accepted another team's signature" >&2
  exit 1
fi
output="$("$runner" "$profile/deps/integration-0123456789abcdef")"
[[ "$output" == "ran integration-0123456789abcdef" ]]
grep -qx 'dev.shravansunder.agent-collaboration.debug' "$FAKE_SIGN_LOG"
[[ "$(wc -l < "$FAKE_SIGN_LOG" | tr -d ' ')" == 1 ]]
[[ "$(tail -1 "$profile/agent-collaboration")" == '# SIGNED dev.shravansunder.agent-collaboration.debug' ]]
no_sweep_leftovers

# 11. Re-sign a valid Developer ID build from before the runtime requirement.
legacy="$profile/agent-sessions"
echo '# LEGACY dev.shravansunder.agent-sessions.debug' >> "$legacy"
: > "$FAKE_SIGN_LOG"
"$runner" --sign-only "$legacy"
grep -qx 'dev.shravansunder.agent-sessions.debug' "$FAKE_SIGN_LOG"
: > "$FAKE_SIGN_LOG"
"$runner" --sign-only "$legacy"
[[ ! -s "$FAKE_SIGN_LOG" ]]
# 12. A runtime-only Developer ID signature from the previous runner is stale.
echo '# RUNTIME dev.shravansunder.agent-sessions.debug' >> "$legacy"
"$runner" --sign-only "$legacy"
grep -qx 'dev.shravansunder.agent-sessions.debug' "$FAKE_SIGN_LOG"
[[ "$(tail -1 "$legacy")" == '# SIGNED dev.shravansunder.agent-sessions.debug' ]]
: > "$FAKE_SIGN_LOG"
"$runner" --sign-only "$legacy"
[[ ! -s "$FAKE_SIGN_LOG" ]]

# The production path is fixed. In a fixture copy only, substitute a missing
# utility or Ubuntu's descriptor-based flock. Neither requires a runner flag.
fixture_runner="$fixture_root/fixture-runner"
lock_assignment="readonly lockf=\"\$FIXTURE_LOCKF\""
sed "s|^readonly lockf=/usr/bin/lockf$|$lock_assignment|" "$runner" > "$fixture_runner"
grep -Fqx "$lock_assignment" "$fixture_runner"
chmod +x "$fixture_runner"
if [[ -x /usr/bin/lockf ]]; then
  export FIXTURE_LOCKF=/usr/bin/lockf
  try_lock() { /usr/bin/lockf -s -t 0 8; }
else
  export FIXTURE_LOCKF=/usr/bin/flock
  [[ -x "$FIXTURE_LOCKF" ]]
  try_lock() { /usr/bin/flock -n 8; }
  runner="$fixture_runner"
fi

# 13. Concurrent launches of the same test share all the signing work.
burst="$fixture_root/burst"
mkdir -p "$burst/deps"
for name in one two three four five deps/six; do
  make_executable "$burst/$name"
done
: > "$FAKE_SIGN_LOG"
export FAKE_COPY_LOG="$fixture_root/copy.log"
launches=()
for ((i=0; i<16; i++)); do
  FAKE_CHECK_LOG="$fixture_root/check-$i.log" "$runner" "$burst/deps/six" > "$fixture_root/launch-$i" &
  launches+=("$!")
done
for ((i=0; i<16; i++)); do
  wait "${launches[i]}"
  [[ "$(cat "$fixture_root/launch-$i")" == 'ran six' ]]
done
echo "16 launches, $(wc -l < "$FAKE_SIGN_LOG" | tr -d ' ') signings for 6 programs"
for name in one two three four five six; do
  [[ "$(grep -Fxc "dev.shravansunder.test.$name" "$FAKE_SIGN_LOG")" == 1 ]]
done
[[ "$(grep -Fxc -- -cp "$FAKE_COPY_LOG")" == 6 ]]
# Only the first signer inspects signatures, even if all launches saw a miss.
checks=("$fixture_root"/check-*.log)
[[ "${#checks[@]}" == 1 && -s "${checks[0]}" ]]

# 14. Even while another process holds the profile lock, a warm launch
# finishes without asking codesign to inspect a single program.
export FAKE_CHECK_LOG="$fixture_root/warm.log"
exec 8>>"$burst/.debug-signing-lock"
"$FIXTURE_LOCKF" 8
output="$("$runner" "$burst/deps/six" 8>&-)"
[[ "$output" == "ran six" && ! -s "$FAKE_CHECK_LOG" ]]
exec 8>&-

# The child announces the precise step it reached on 6 and waits on 7.
mkfifo "$fixture_root/ready" "$fixture_root/resume"
exec 6<>"$fixture_root/ready" 7<>"$fixture_root/resume"

# 15. A cold launch lets a second signer through while its test still runs.
live="$fixture_root/live"
mkdir -p "$live/deps"
cat > "$live/deps/held-test" <<'EOF'
#!/usr/bin/env bash
echo running >&6
read -r _ <&7
echo finished
EOF
chmod +x "$live/deps/held-test"
"$runner" "$live/deps/held-test" > "$fixture_root/held.out" &
running=$!
read -r state <&6
[[ "$state" == running ]]
try_lock 8>>"$live/.debug-signing-lock"
make_executable "$live/new-bin"
exec 5<"$live/new-bin"
"$runner" --sign-only "$live/new-bin"
grep -q '^# SIGNED ' "$live/new-bin"
# An open reader keeps the old file after the signed copy replaces it.
[[ "$(tail -1 <&5)" == 'echo ran new-bin' ]]
exec 5<&-
[[ ! -s "$fixture_root/held.out" ]]
echo resume >&7
wait "$running"
grep -qx finished "$fixture_root/held.out"

# 16. A copy failure leaves the unsigned build intact and refuses to run.
make_executable "$live/deps/no-copy"
if FAKE_COPY_FAIL=1 "$runner" "$live/deps/no-copy" > "$fixture_root/copy.out" 2> "$fixture_root/copy.err"; then
  echo "runner ran after a failed copy" >&2
  exit 1
fi
[[ ! -s "$fixture_root/copy.out" ]]
grep -q 'could not copy for signing: copy failed' "$fixture_root/copy.err"
[[ "$(tail -1 "$live/deps/no-copy")" == 'echo ran no-copy' ]]
if compgen -G "$live/deps/no-copy.signing.*" > /dev/null; then exit 1; fi

# 17. Stop a real --sign-only process while its private copy is being signed.
# Check contention through an independent open of the profile's lock file.
interrupted="$live/deps/interrupted"
make_executable "$interrupted"
for signal in TERM KILL; do
  FAKE_HOLD_SIGNING=1 "$runner" --sign-only "$interrupted" 2> "$fixture_root/stop.err" &
  signer=$!
  IFS= read -r private_copy <&6
  [[ "$private_copy" == "$interrupted".signing.?????? && -f "$private_copy" ]]
  if try_lock 8>>"$live/.debug-signing-lock"; then
    echo "--sign-only did not lock its profile" >&2
    exit 1
  fi
  kill -s "$signal" "$signer"
  echo resume >&7
  status=0
  wait "$signer" 2>/dev/null || status=$?
  if [[ "$signal" == TERM ]]; then
    [[ "$status" == 143 && ! -e "$private_copy" ]]
  else
    [[ "$status" == 137 && -f "$private_copy" ]]
  fi
done

# 18. Hold a launch at the lock after its first scan. Install another bin
# before releasing it. The waiter must find that bin and the abandoned copy.
cat > "$fake_tools/observed-lock" <<'EOF'
#!/usr/bin/env bash
echo waiting >&6
exec "$REAL_LOCKF" "$@"
EOF
chmod +x "$fake_tools/observed-lock"
exec 8>>"$live/.debug-signing-lock"
"$FIXTURE_LOCKF" 8
export REAL_LOCKF="$FIXTURE_LOCKF"
FIXTURE_LOCKF="$fake_tools/observed-lock" \
  "$fixture_runner" "$interrupted" 8>&- > "$fixture_root/waiter.out" &
waiter=$!
read -r state <&6
[[ "$state" == waiting && -f "$private_copy" ]]
make_executable "$live/late-bin"
exec 8>&-
wait "$waiter"
grep -qx 'ran interrupted' "$fixture_root/waiter.out"
grep -q '^# SIGNED ' "$live/late-bin"
[[ ! -e "$private_copy" ]]
exec 6>&- 7>&-

# 19. With no lock utility or no usable lock file, sign privately and
# preserve the copy another signer may still be writing.
for unavailable in utility file; do
  fallback="$fixture_root/fallback-$unavailable"
  mkdir "$fallback"
  make_executable "$fallback/tool"
  echo active > "$fallback/tool.signing.abc123"
  echo writing > "$fallback/tool.signing.abc123.cstemp"
  if [[ "$unavailable" == utility ]]; then
    output="$(FIXTURE_LOCKF="$fixture_root/absent" "$fixture_runner" "$fallback/tool")"
  else
    mkdir "$fallback/.debug-signing-lock"
    output="$("$runner" "$fallback/tool")"
  fi
  [[ "$output" == 'ran tool' ]]
  grep -q '^# SIGNED ' "$fallback/tool"
  grep -qx active "$fallback/tool.signing.abc123"
  grep -qx writing "$fallback/tool.signing.abc123.cstemp"
done

# 20. Launching one test must not evict the other test from the same profile.
alternate="$fixture_root/alternate profile"
first="$alternate/deps/first test"
second="$alternate/deps/second test"
verified="$alternate/.debug-signing-verified"
mkdir -p "$alternate/deps"
make_executable "$first"
make_executable "$second"
"$runner" --sign-only "$first" "$second"
[[ "$("$runner" "$first")" == 'ran first test' ]]
[[ "$("$runner" "$second")" == 'ran second test' ]]
: > "$FAKE_CHECK_LOG"
for ((i=0; i<5; i++)); do
  [[ "$("$runner" "$first")" == 'ran first test' ]]
  [[ "$("$runner" "$second")" == 'ran second test' ]]
done
echo "10 alternating launches, $(wc -l < "$FAKE_CHECK_LOG" | tr -d ' ') codesign calls"
[[ ! -s "$FAKE_CHECK_LOG" ]]

# 21. Rebuilding one program invalidates only its own identity.
make_executable "$first"
: > "$FAKE_SIGN_LOG"
[[ "$("$runner" "$first")" == 'ran first test' ]]
if ! grep -Fqx -- "-dv $first" "$FAKE_CHECK_LOG" || grep -Fq -- "$second" "$FAKE_CHECK_LOG"; then
  echo "expected only the rebuilt program to be checked" >&2
  cat "$FAKE_CHECK_LOG" >&2
  exit 1
fi
[[ "$(cat "$FAKE_SIGN_LOG")" == 'dev.shravansunder.test.first test' ]]
[[ "$(wc -l < "$verified")" -eq 2 ]]
: > "$FAKE_CHECK_LOG"
[[ "$("$runner" "$second")" == 'ran second test' ]]
[[ "$("$runner" "$first")" == 'ran first test' ]]
[[ ! -s "$FAKE_CHECK_LOG" ]]

# 22. The next rewrite forgets a deleted program and keeps the surviving one.
rm -f "$second"
make_executable "$alternate/deps/third test"
[[ "$("$runner" "$alternate/deps/third test")" == 'ran third test' ]]
[[ "$(wc -l < "$verified")" -eq 2 ]]
if grep -Fq -- " $second" "$verified"; then
  echo "deleted test still on the verified list" >&2
  exit 1
fi
: > "$FAKE_CHECK_LOG"
[[ "$("$runner" "$first")" == 'ran first test' ]]
[[ ! -s "$FAKE_CHECK_LOG" ]]

# 23. Replace the program as verification finishes. Keep new builds off
# the scan until the wrapper installs them.
swap_root="$(cd "$fixture_root" && pwd)/replacements"
mkdir -p "$swap_root/bin" "$swap_root/profile/deps"
program="$swap_root/profile/deps/program"
list="$swap_root/profile/.debug-signing-verified"
cat > "$swap_root/bin/codesign" <<'EOF'
#!/usr/bin/env bash
set -eu
"$ORIGINAL_CODESIGN" "$@"
if [[ "$1" == "$SWAP_STEP" && ( "$2" == "$SWAP_PROGRAM" ||
      ( "$1" == --force && "${!#}" == "$SWAP_PROGRAM".signing.?????? ) ) ]]; then
  if [[ -f "$SWAP_ROOT/remove" ]]; then
    rm -f "$SWAP_PROGRAM" "$SWAP_ROOT/remove"
    exit 0
  fi
  for replacement in "$SWAP_ROOT"/new-*; do
    if [[ -f "$replacement" ]]; then
      mv -f "$replacement" "$SWAP_PROGRAM"
      break
    fi
  done
  if [[ "$1" == --verify && -f "$SWAP_ROOT/fail-once" ]]; then
    rm -f "$SWAP_ROOT/fail-once"
    exit 1
  fi
fi
EOF
chmod +x "$swap_root/bin/codesign"
run_during_rebuild() {
  ORIGINAL_CODESIGN="$fake_tools/codesign" SWAP_STEP="$1" SWAP_ROOT="$swap_root" \
    SWAP_PROGRAM="$program" PATH="$swap_root/bin:$PATH" "$runner" "${2:-$program}"
}
make_executable "$program"
# Check the signature and the sole list entry at launch, before any later
# invocation could repair an unsigned or incorrectly recorded replacement.
cat > "$swap_root/new-1" <<'EOF'
#!/usr/bin/env bash
set -eu
if ! grep -Fqx '# SIGNED dev.shravansunder.test.program' "$0"; then
  echo "ran the unsigned replacement" >&2
  exit 1
fi
if stat --version > /dev/null 2>&1; then
  identity="$(stat -L -c '%i:%z' "$0")"
else
  identity="$(stat -L -f '%i:%Fc' "$0")"
fi
[[ "$(cat "$SWAP_ROOT/profile/.debug-signing-verified")" == "runtime-hard-kill:$identity $0" ]]
echo ran new-1
EOF
chmod +x "$swap_root/new-1"
: > "$FAKE_CHECK_LOG"
: > "$FAKE_SIGN_LOG"
output="$(run_during_rebuild --verify)"
[[ "$output" == 'ran new-1' && ! -e "$swap_root/new-1" ]]
[[ "$(grep -Fxc -- "--verify $program" "$FAKE_CHECK_LOG")" == 2 ]]
[[ "$(grep -Fxc 'dev.shravansunder.test.program' "$FAKE_SIGN_LOG")" == 2 ]]

# 23b. Even a failed installed check is superseded by a new build. A
# changing bin in the profile must not prevent a different test starting.
requested="$swap_root/profile/deps/requested"
make_executable "$requested"
program="$swap_root/profile/neighbor"
make_executable "$program"
make_executable "$swap_root/new-neighbor"
: > "$swap_root/fail-once"
: > "$FAKE_CHECK_LOG"
output="$(run_during_rebuild --verify "$requested")"
[[ "$output" == 'ran requested' && ! -e "$swap_root/fail-once" ]]
grep -Fqx 'echo ran new-neighbor' "$program"
grep -Fqx '# SIGNED dev.shravansunder.test.neighbor' "$program"
[[ "$(grep -Fxc -- "--verify $program" "$FAKE_CHECK_LOG")" == 2 ]]
grep -Fq -- " $program" "$list"

# 23c. Without a replacement the failed installed check is final.
make_executable "$program"
: > "$swap_root/fail-once"
: > "$FAKE_CHECK_LOG"
if run_during_rebuild --verify "$requested" > "$fixture_root/swap.out" 2> "$fixture_root/swap.err"; then
  echo "ignored an invalid signature on the unchanged program" >&2
  exit 1
fi
[[ ! -s "$fixture_root/swap.out" ]]
grep -Fq 'neighbor: installed program failed signature verification' "$fixture_root/swap.err"
[[ "$(grep -Fxc -- "--verify $program" "$FAKE_CHECK_LOG")" == 1 ]]

# 23d. A neighbor can disappear during inspection, signing or verification.
# The requested test still runs. No copy or stale verified entry survives.
for step in --verify --force -dv; do
  make_executable "$program"
  : > "$swap_root/remove"
  output="$(run_during_rebuild "$step" "$requested" 2> "$swap_root/removed.err")"
  [[ "$output" == 'ran requested' && ! -s "$swap_root/removed.err" ]]
  [[ ! -e "$program" && ! -e "$swap_root/remove" ]]
  grep -Fq -- " $requested" "$list"
  if grep -Fq -- " $program" "$list" || compgen -G "$program.signing.*" > /dev/null ||
      compgen -G "$list.*" > /dev/null; then
    echo "removed neighbor left a verified entry or temporary file at $step" >&2
    exit 1
  fi
done

# A neighbor with a real twin can vanish while taking the unsigned
# snapshot or while cloning the verified build. Neither cancels the test.
neighbor_twin="$swap_root/profile/deps/neighbor-0123456789abcdef"
for stage in snapshot clone; do
  make_executable "$program"
  if [[ "$stage" == snapshot ]]; then
    ln "$program" "$neighbor_twin"
    output="$(REMOVE_DURING_SNAPSHOT="$program" "$runner" "$requested" 2> "$swap_root/removed.err")"
  else
    cp "$program" "$neighbor_twin"
    output="$(REMOVE_DURING_CLONE="$program" "$runner" "$requested" 2> "$swap_root/removed.err")"
  fi
  [[ "$output" == 'ran requested' && ! -s "$swap_root/removed.err" && ! -e "$program" ]]
  [[ -z "$(find "$swap_root/profile" -name '*.signing.*')" ]]
  if grep -Fq -- " $program" "$list" || grep -q SIGNED "$neighbor_twin"; then exit 1; fi
  rm -f "$neighbor_twin"
done

# 23e. A missing requested test is fatal even in GitHub Actions.
program="$swap_root/profile/deps/vanishing-test"
for ci in false true; do
  make_executable "$program"
  : > "$swap_root/remove"
  if GITHUB_ACTIONS="$ci" run_during_rebuild --verify > "$swap_root/request.out" 2> "$swap_root/request.err"; then
    echo "accepted a missing requested program" >&2
    exit 1
  fi
  [[ ! -e "$program" && ! -s "$swap_root/request.out" ]]
  grep -Fxq 'cargo debug runner: requested program vanishing-test disappeared' "$swap_root/request.err"
done

# 23f. Fail the first identity read of a cached neighbor. Only an actual
# removal permits the launch, and its old entry must then be pruned.
program="$swap_root/profile/neighbor"
make_executable "$program"
make_executable "$requested"
[[ "$("$runner" "$requested")" == 'ran requested' ]]
grep -Fq -- " $program" "$list"
cat > "$swap_root/bin/stat" <<'EOF'
#!/usr/bin/env bash
set -eu
if [[ "$SWAP_STEP" == stat && "${!#}" == "$SWAP_PROGRAM" ]]; then
  if [[ -f "$SWAP_ROOT/remove" ]]; then rm -f "$SWAP_PROGRAM" "$SWAP_ROOT/remove"; fi
  exit 1
fi
exec /usr/bin/stat "$@"
EOF
chmod +x "$swap_root/bin/stat"
if run_during_rebuild stat "$requested" > "$swap_root/stat.out" 2> "$swap_root/stat.err"; then
  echo "ignored a failed stat on an existing neighbor" >&2
  exit 1
fi
[[ -f "$program" && ! -s "$swap_root/stat.out" ]]
grep -Fxq 'cargo debug runner: could not read file identity for neighbor' "$swap_root/stat.err"
: > "$swap_root/remove"
[[ "$(run_during_rebuild stat "$requested")" == 'ran requested' ]]
[[ ! -e "$program" ]]
grep -Fq -- " $requested" "$list"
if grep -Fq -- " $program" "$list"; then exit 1; fi

# 24. A build arriving during signing wins. A third consecutive change
# is a refusal and must leave that third build intact.
program="$swap_root/profile/deps/program"
make_executable "$program"
make_executable "$swap_root/new-2"
: > "$FAKE_SIGN_LOG"
[[ "$(run_during_rebuild --force)" == 'ran new-2' ]]
[[ "$(wc -l < "$FAKE_SIGN_LOG")" -eq 2 ]]
grep -qx '# SIGNED dev.shravansunder.test.program' "$program"
make_executable "$program"
for build in 3 4 5; do make_executable "$swap_root/new-$build"; done
: > "$FAKE_SIGN_LOG"
if run_during_rebuild --force > "$fixture_root/swaps.out" 2> "$fixture_root/swaps.err"; then
  echo "ran after three builds replaced the program during signing" >&2
  exit 1
fi
[[ ! -s "$fixture_root/swaps.out" && "$(wc -l < "$FAKE_SIGN_LOG")" -eq 3 ]]
grep -Fq 'refusing to run unsigned program: program kept changing' "$fixture_root/swaps.err"
[[ "$(tail -1 "$program")" == 'echo ran new-5' ]]
if compgen -G "$program.signing.*" > /dev/null; then exit 1; fi

# 25. The program inherits no descriptor 9 on either a cold or a warm launch.
descriptor="$live/deps/descriptor"
cat > "$descriptor" <<'EOF'
#!/usr/bin/env bash
if [[ -e /dev/fd/9 ]]; then exit 23; fi
echo closed
EOF
chmod +x "$descriptor"
[[ "$("$runner" "$descriptor" 9>>"$fixture_root/inherited")" == closed ]]
: > "$FAKE_CHECK_LOG"
[[ "$("$runner" "$descriptor" 9>>"$fixture_root/inherited")" == closed ]]
[[ ! -s "$FAKE_CHECK_LOG" ]]

# A background suite can inherit an ignored SIGINT that its children cannot
# trap. Probe in a child before waiting for the signing job to exit on INT.
if ! "$BASH" -c 'trap "exit 0" INT; kill -INT "$$"; exit 1'; then
  echo "SIGINT is ignored. Run the signing runner suite in the foreground." >&2
  exit 1
fi

# 26. Interrupt the entire signing job after codesign has opened its own
# temporary output. Job control gives this child a separate process group.
exec 6<>"$fixture_root/ready" 7<>"$fixture_root/resume"
for signal in TERM INT HUP KILL; do
  make_executable "$interrupted"
  set -m
  FAKE_HOLD_SIGNING=1 "$runner" --sign-only "$interrupted" 2> "$fixture_root/group.err" &
  signer=$!
  set +m
  IFS= read -r private_copy <&6
  [[ "$private_copy" == "$interrupted".signing.?????? && -s "$private_copy.cstemp" ]]
  kill -s "$signal" -- "-$signer"
  status=0
  wait "$signer" 2>/dev/null || status=$?
  case "$signal" in
    TERM) [[ "$status" == 143 ]] ;;
    INT)  [[ "$status" == 130 ]] ;;
    HUP)  [[ "$status" == 129 ]] ;;
    KILL)
      [[ "$status" == 137 && -e "$private_copy.cstemp" ]]
      "$runner" --sign-only "$interrupted"
      grep -q '^# SIGNED ' "$interrupted"
      ;;
  esac
  [[ ! -e "$private_copy" && ! -e "$private_copy.cstemp" ]]
  echo "$signal group: exit $status, no signing files left"
done
exec 6>&- 7>&-

# Cargo can hard-link or copy a binary. A test harness with the same
# stem and byte count belongs to a separate build.
for mode in sweep sign-only rebuild rewrite interrupt source-swap; do
  root="$fixture_root/$mode-twins"
  mkdir -p "$root/deps" "$root/examples"
  bin="$root/codex-router"
  twin="$root/deps/codex_router-0123456789abcdef"
  harness="$root/deps/codex_router-fedcba9876543210"
  make_executable "$bin"
  ln "$bin" "$twin"
  clone="$root/deps/codex_router-0011223344556677"
  cp "$bin" "$clone"
  [[ ! "$clone" -ef "$bin" ]]
  unrelated="$root/deps/codex_router-other-0123456789abcdef"
  ln "$bin" "$unrelated"
  sed 's/codex-router/other-runner/' "$bin" > "$harness"
  chmod +x "$harness"
  [[ $(wc -c < "$bin") -eq $(wc -c < "$harness") ]]
  touch "$twin.signing.ABC123" "$twin.signing.ABC123.cstemp"
  : > "$FAKE_SIGN_LOG"
  case "$mode" in
    sweep) "$runner" "$bin" > /dev/null ;;
    sign-only) "$runner" --sign-only "$bin" ;;
    rebuild)
      FAKE_REBUILD_TWIN="$twin" "$runner" --sign-only "$bin"
      grep -qx 'new build' "$twin"
      [[ -z "$(find "$root/deps" -name '*.signing.*')" ]]
      continue ;;
    source-swap)
      make_executable "$root/replacement"
      SWAP_DURING_CLONE="$root/replacement" "$runner" --sign-only "$bin"
      [[ ! -e "$root/replacement" ]]
      grep -Fxq "echo ran replacement" "$bin"
      grep -Fxq "echo ran codex-router" "$clone"
      cmp -s "$clone" "$twin"
      [[ -z "$(find "$root" -name '*.signing.*')" ]]
      continue ;;
    interrupt)
      status=0
      INTERRUPT_TWIN_COPY=true "$runner" --sign-only "$bin" || status=$?
      [[ $status == 143 ]]
      [[ -z "$(find "$root" -name '*.signing.*')" ]]
      continue ;;
    rewrite)
      FAKE_REWRITE_TWIN="$clone" "$runner" --sign-only "$bin"
      grep -qx 'changed in place' "$clone"
      [[ -z "$(find "$root/deps" -name '*.signing.*')" ]]
      continue ;;
  esac
  [[ ! "$bin" -ef "$clone" && ! "$bin" -ef "$twin" && ! "$clone" -ef "$twin" ]]
  cmp -s "$bin" "$clone"
  cmp -s "$bin" "$twin"
  if grep -q SIGNED "$harness" "$unrelated"; then exit 1; fi
  rm -f "$unrelated"
  grep -Fxq '# SIGNED dev.shravansunder.codex-router.debug' "$twin"
  [[ $(wc -l < "$FAKE_SIGN_LOG") -eq 1 ]]
  [[ -z "$(find "$root/deps" -name '*.signing.*')" ]]
  make_executable "$root/unsigned"
  make_executable "$root/examples/example"
  echo '# WRONGTEAM dev.shravansunder.test.example' >> "$root/examples/example"
  status=0
  "$runner" --audit-unsigned "$root" 2> "$root/errors" || status=$?
  [[ $status == 1 ]]
  for offender in "$root/unsigned" "$harness" "$root/examples/example"; do
    grep -Fxq "$offender" "$root/errors"
  done
  [[ $(wc -l < "$root/errors") -eq 3 ]]
  "$runner" --sign-only "$harness" "$root/unsigned" "$root/examples/example"
  "$runner" --audit-unsigned "$root"
  rm -f "$clone"
  cp "$bin" "$clone"
  [[ ! "$bin" -ef "$clone" ]]
  "$runner" --audit-unsigned "$root"
done

# A feature change replaces the top-level bin but leaves the older signed
# artifact in deps. Its identity must still belong to that program.
mixed="$fixture_root/mixed"
mkdir -p "$mixed/deps"
for program in codex-router agent-collaboration agent-sessions board-debug-runtime codex-router-tailnet-verification-host; do
  current="$mixed/$program"
  previous="$mixed/deps/${program//-/_}-0123456789abcdef"
  make_executable "$current"
  case "$program" in
    codex-router-tailnet-verification-host) identifier="dev.shravansunder.test.$program" ;;
    *) identifier="dev.shravansunder.$program.debug" ;;
  esac
  echo "# SIGNED $identifier" >> "$current"
  cp "$current" "$previous"
  echo '# earlier feature set' >> "$previous"
done
"$runner" --audit-unsigned "$mixed"
older="$mixed/deps/codex_router-0123456789abcdef"
for marker in 'ADHOC dev.shravansunder.codex-router.debug' \
              'WRONGTEAM dev.shravansunder.codex-router.debug' \
              'SIGNED dev.shravansunder.agent-sessions.debug'; do
  echo "# $marker" >> "$older"
  status=0
  "$runner" --audit-unsigned "$mixed" 2> "$mixed/errors" || status=$?
  [[ $status == 1 && "$(cat "$mixed/errors")" == "$older" ]]
done

# 27. */deps test executables receive a unique mode-700 tXXXXXX TMPDIR, preserve
# stdin/stdout/stderr and exit codes (0 and 42), work with trailing-slash TMPDIR,
# and remove their private directory on exit.
lifecycle="$fixture_root/lifecycle"
mkdir -p "$lifecycle/deps"
probe_ok="$lifecycle/deps/probe_ok-0123456789abcdef"
cat > "$probe_ok" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
stdin_data="$(cat)"
if stat --version > /dev/null 2>&1; then
  mode="$(stat -c '%a' "$TMPDIR")"
else
  mode="$(stat -f '%Lp' "$TMPDIR")"
fi
printf 'sidecar' > "$TMPDIR/sidecar.txt"
printf 'tmpdir=%s\nmode=%s\nstdin=%s\nargs=%s\n' "$TMPDIR" "$mode" "$stdin_data" "$*"
printf 'probe stderr\n' >&2
EOF
chmod +x "$probe_ok"

for suffix in "" "/"; do
  printf 'piped-stdin-payload' | TMPDIR="${short_tmp}${suffix}" "$runner" "$probe_ok" one two > "$lifecycle/ok.out" 2> "$lifecycle/ok.err"
  reported_tmp="$(sed -n 's/^tmpdir=//p' "$lifecycle/ok.out")"
  reported_mode="$(sed -n 's/^mode=//p' "$lifecycle/ok.out")"
  reported_stdin="$(sed -n 's/^stdin=//p' "$lifecycle/ok.out")"
  reported_args="$(sed -n 's/^args=//p' "$lifecycle/ok.out")"
  [[ "$reported_tmp" == "$short_tmp"/t?????? ]] || { echo "unexpected TMPDIR ($suffix): $reported_tmp" >&2; exit 1; }
  [[ "$reported_mode" == "700" ]] || { echo "expected mode 700, got $reported_mode" >&2; exit 1; }
  [[ "$reported_stdin" == "piped-stdin-payload" ]] || { echo "stdin lost: $reported_stdin" >&2; exit 1; }
  [[ "$reported_args" == "one two" ]] || { echo "args lost: $reported_args" >&2; exit 1; }
  [[ "$(cat "$lifecycle/ok.err")" == "probe stderr" ]] || { echo "stderr mismatch" >&2; exit 1; }
  [[ ! -e "$reported_tmp" ]] || { echo "leaked temp dir after exit 0: $reported_tmp" >&2; exit 1; }
  [[ -z "$(find "$short_tmp" -mindepth 1 -maxdepth 1)" ]] || { echo "leftover temp entries in $short_tmp" >&2; exit 1; }
done

probe_fail="$lifecycle/deps/probe_fail-0123456789abcdef"
cat > "$probe_fail" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$TMPDIR"
printf 'fail stderr\n' >&2
exit 42
EOF
chmod +x "$probe_fail"

status=0
failed_tmp="$(TMPDIR="$short_tmp" "$runner" "$probe_fail" 2>"$lifecycle/fail.err")" || status=$?
[[ "$status" == 42 ]] || { echo "expected exit 42, got $status" >&2; exit 1; }
[[ "$failed_tmp" == "$short_tmp"/t?????? ]] || { echo "unexpected fail TMPDIR: $failed_tmp" >&2; exit 1; }
[[ "$(cat "$lifecycle/fail.err")" == "fail stderr" ]] || { echo "stderr mismatch on fail" >&2; exit 1; }
[[ ! -e "$failed_tmp" ]] || { echo "leaked temp dir after exit 42: $failed_tmp" >&2; exit 1; }

# 27b. Passing test that leaves non-writable directories (chmod 500) inside
# TMPDIR still exits 0 and removes the private directory completely.
probe_ro="$lifecycle/deps/probe_ro-0123456789abcdef"
cat > "$probe_ro" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
mkdir -p "$TMPDIR/ro-dir"
printf 'locked' > "$TMPDIR/ro-dir/file"
chmod 400 "$TMPDIR/ro-dir/file"
chmod 500 "$TMPDIR/ro-dir"
printf '%s\n' "$TMPDIR"
EOF
chmod +x "$probe_ro"

ro_tmp="$(TMPDIR="$short_tmp" "$runner" "$probe_ro" </dev/null)"
[[ "$ro_tmp" == "$short_tmp"/t?????? && ! -e "$ro_tmp" ]] || { echo "leaked non-writable temp dir: $ro_tmp" >&2; exit 1; }
[[ -z "$(find "$short_tmp" -mindepth 1 -maxdepth 1)" ]] || { echo "ro test left entries in $short_tmp" >&2; exit 1; }

# 28. SIGTERM and SIGINT (to a child with default INT action) forward the signal,
# remove the private TMPDIR, leave zero surviving child processes, and terminate
# the runner with that signal.
mkfifo "$lifecycle/ready"
probe_term="$lifecycle/deps/probe_term-0123456789abcdef"
cat > "$probe_term" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
on_term() {
  printf 'TERM\n' > "$SIGNAL_LOG"
  kill "$sleeper" 2>/dev/null || true
  trap - TERM
  kill -TERM "$$"
}
trap on_term TERM
sleep 60 &
sleeper=$!
printf '%s %s\n' "$$" "$TMPDIR" >&6
wait "$sleeper"
EOF
chmod +x "$probe_term"

exec 6<>"$lifecycle/ready"
sig_log="$lifecycle/sig-term.log"
TMPDIR="$short_tmp" SIGNAL_LOG="$sig_log" "$runner" "$probe_term" &
runner_pid=$!
IFS=' ' read -r child_pid child_tmp <&6
[[ -d "$child_tmp" && "$child_tmp" == "$short_tmp"/t?????? ]] || { echo "missing child tmpdir on TERM: $child_tmp" >&2; exit 1; }
kill -TERM "$runner_pid"
status=0
wait "$runner_pid" 2>/dev/null || status=$?
[[ "$status" == 143 ]] || { echo "expected runner status 143 on SIGTERM, got $status" >&2; exit 1; }
[[ -f "$sig_log" && "$(cat "$sig_log")" == "TERM" ]] || { echo "SIGTERM was not forwarded to child" >&2; exit 1; }
if kill -0 "$child_pid" 2>/dev/null; then
  kill -KILL "$child_pid" 2>/dev/null || true
  echo "SIGTERM left surviving child process $child_pid" >&2
  exit 1
fi
[[ ! -e "$child_tmp" ]] || { echo "SIGTERM leaked temp dir: $child_tmp" >&2; exit 1; }
[[ -z "$(find "$short_tmp" -mindepth 1 -maxdepth 1)" ]] || { echo "SIGTERM left entries in $short_tmp" >&2; exit 1; }

probe_default_int="$lifecycle/deps/probe_default_int-0123456789abcdef"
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
exec 6>&-
[[ -d "$child_tmp" && "$child_tmp" == "$short_tmp"/t?????? ]] || { echo "missing child tmpdir on INT: $child_tmp" >&2; exit 1; }
kill -INT "$runner_pid"
status=0
wait "$runner_pid" 2>/dev/null || status=$?
[[ "$status" == 130 ]] || { echo "expected runner status 130 on SIGINT, got $status" >&2; exit 1; }
if kill -0 "$child_pid" 2>/dev/null; then
  kill -KILL "$child_pid" 2>/dev/null || true
  echo "SIGINT left surviving child process $child_pid" >&2
  exit 1
fi
[[ ! -e "$child_tmp" ]] || { echo "SIGINT leaked temp dir: $child_tmp" >&2; exit 1; }
[[ -z "$(find "$short_tmp" -mindepth 1 -maxdepth 1)" ]] || { echo "SIGINT left entries in $short_tmp" >&2; exit 1; }

# 29. Non-*/deps executable runs via direct exec without creating any tXXXXXX dir.
probe_bin="$lifecycle/codex-router"
cat > "$probe_bin" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
printf '%s %s\n' "$$" "$TMPDIR"
EOF
chmod +x "$probe_bin"

TMPDIR="$short_tmp" "$runner" "$probe_bin" > "$lifecycle/bin.out" &
bin_runner_pid=$!
wait "$bin_runner_pid"
IFS=' ' read -r bin_child_pid bin_tmpdir < "$lifecycle/bin.out"
[[ "$bin_child_pid" == "$bin_runner_pid" ]] || { echo "non-deps did not exec directly (runner=$bin_runner_pid child=$bin_child_pid)" >&2; exit 1; }
[[ "$bin_tmpdir" == "$short_tmp" ]] || { echo "non-deps modified TMPDIR: $bin_tmpdir" >&2; exit 1; }
[[ -z "$(find "$short_tmp" -mindepth 1 -maxdepth 1)" ]] || { echo "non-deps created temp entries in $short_tmp" >&2; exit 1; }

echo "cargo debug signing runner: all checks passed"
