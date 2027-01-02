#!/usr/bin/env bash
# Cargo runner on Apple Silicon: signs every executable it runs with the debug
# Developer ID before running it, then runs it unchanged.
#
# Keychain approvals belong to a code identity. Linker-signed builds are
# identified by their hash, so each rebuild asks for Keychain access again.
# A Developer ID signature with a fixed identifier keeps one identity across
# rebuilds. The ".debug" identifiers keep debug builds a different identity
# from released builds, so a debug build never inherits approvals given to
# the production Router's Keychain item.
#
# Test binaries, examples and helper executables are signed too. macOS
# verifies each new ad-hoc-signed executable it launches, and nextest launches
# every test binary (to list it, then once per test), so unsigned test builds
# trigger repeated XProtect/syspolicyd verification. They get a per-binary
# "dev.shravansunder.test.<name>" identifier.
#
# Usage: as the cargo runner, `<executable> [arguments...]`; or
# `--sign-only <executable>...` to sign builds another process starts directly,
# such as the debug Router a debug-host binary launches, or a debug Host
# (board-debug-runtime and the other codex-router-debug-hosts binaries) another process starts.
#
# Use --audit-unsigned <profile-dir> to report invalid signatures without signing.
# Tests also launch bin targets directly (env!("CARGO_BIN_EXE_<name>"), often
# from a copy), bypassing the runner. So before running any executable the
# runner also signs every executable at the top of its profile directory
# (target/<profile>/), the files CARGO_BIN_EXE_* names. A copy keeps the
# signature.
#
# On a developer Mac the runner fails closed: an executable it cannot sign is
# never run, because every unsigned launch makes macOS verify it again and
# raises security prompts. In GitHub Actions (no prompts, maybe no
# certificate) it warns and runs the build linker-signed.
set -euo pipefail

# Descriptor 9 belongs to the runner. No launch inherits it, even when
# the caller supplied it and the verified list lets us skip locking.
exec 9>&-

if [[ "$(uname -s)" != Darwin ]]; then
  if [[ "${1:-}" == --sign-only || "${1:-}" == --audit-unsigned ]]; then
    exit 0
  fi
  exec "$@"
fi

readonly DEVELOPER_ID_TEAM="974QD84WVC"
readonly lockf=/usr/bin/lockf

# Keep the lock file in place. All waiters must lock the same inode, even
# after an interrupted launch. Closing descriptor 9 releases our lock.
profile_locked=false
lock_profile() {
  if [[ -x "$lockf" ]] && { exec 9>>"$1/.debug-signing-lock"; } 2>/dev/null; then
    if "$lockf" 9; then
      profile_locked=true
      local leftover
      if [[ -d "$1/deps" && ! -L "$1/deps" ]]; then
        for leftover in "$1/deps/"*.signing.?????? "$1/deps/"*.signing.??????.cstemp; do
          if [[ -f "$leftover" && ! -L "$leftover" ]]; then rm -f -- "$leftover"; fi
        done
      fi
    else
      exec 9>&-
    fi
  fi
}

unlock_profile() {
  if [[ "$profile_locked" == true ]]; then
    exec 9>&-
    profile_locked=false
  fi
}

# The EXIT trap also runs after a refusal deep inside a sweep. Keep the
# paths here so the trap still knows which files belong to this launch.
twin_copy=""
unsigned_snapshot=""
signed_copy=""
sweep_listing=""
sweep_verified=""
remove_private_copy() {
  if [[ -n "$signed_copy" ]]; then
    rm -f -- "$signed_copy" "$signed_copy.cstemp"
    signed_copy=""
  fi
}

remove_unsigned_snapshot() {
  if [[ -n "$unsigned_snapshot" ]]; then
    rm -f -- "$unsigned_snapshot"
    unsigned_snapshot=""
  fi
}

cleanup_signing_files() {
  remove_unsigned_snapshot
  remove_private_copy
  if [[ -n "$twin_copy" ]]; then rm -f -- "$twin_copy"; fi
  if [[ -n "$sweep_listing" ]]; then rm -f -- "$sweep_listing"; fi
  if [[ -n "$sweep_verified" ]]; then rm -f -- "$sweep_verified"; fi
}

trap cleanup_signing_files EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

program_identifier() {
  case "$1" in
    codex-router | agent-collaboration | agent-sessions | board-debug-runtime)
      echo "dev.shravansunder.$1.debug"
      ;;
    *) echo "dev.shravansunder.test.$1" ;;
  esac
}

debug_identifier_for() {
  local name="${1##*/}"
  # Strip the Cargo hash once, before decoding any underscores in the stem.
  if [[ "$name" =~ ^(.+)-[0-9a-f]{16}$ ]]; then
    echo "dev.shravansunder.test.${BASH_REMATCH[1]}"
  else
    program_identifier "$name"
  fi
}

warn_unsigned() {
  if [[ "${GITHUB_ACTIONS:-}" == true ]]; then
    echo "cargo debug runner: $(basename "$1") stays linker-signed ($2)" >&2
    return 0
  fi
  echo "cargo debug runner: refusing to run unsigned $(basename "$1"): $2. Fix signing (login keychain unlocked, Developer ID for team ${DEVELOPER_ID_TEAM}); never run it unsigned." >&2
  exit 1
}

# Signed for this team's Developer ID under the expected identifier. An
# ad-hoc or other-team signature can carry the same identifier (codesign
# --identifier accepts any string), and Keychain approvals would not follow it.
has_debug_identity() {
  local signature
  signature="$(codesign -dv "$1" 2>&1)" || return 1
  grep -Fqx "Identifier=$2" <<<"${signature}" &&
    grep -Eq '^CodeDirectory .*flags=0x[0-9a-f]+\(hard,kill,runtime\)' <<<"${signature}" &&
    grep -qx "TeamIdentifier=${DEVELOPER_ID_TEAM}" <<<"${signature}" &&
    ! grep -qx "Signature=adhoc" <<<"${signature}" &&
    codesign --verify "$1" 2>/dev/null
}

# Only a neighbor from the directory scan can disappear harmlessly. An
# explicit request (including --sign-only) needs a file even in CI.
program_exists() {
  local program="$1" requested="${2:-$1}"
  if [[ -e "$program" ]]; then return 0; fi
  if [[ "$program" == "$requested" ]]; then
    echo "cargo debug runner: requested program $(basename "$program") disappeared" >&2
    exit 1
  fi
  return 1
}

prepare_signed_copy() {
  local executable="$1"
  local debug_identifier="$2"
  local requested="$3"
  local signing_identity signing_output

  # SIGKILL can leave the copy, codesign's output, or both. Without
  # the lock another signer might still be writing them.
  if [[ "$profile_locked" == true ]]; then
    local leftover
    for leftover in "${executable}".signing.?????? "${executable}".signing.??????.cstemp; do
      if [[ "$leftover" != "$unsigned_snapshot" && -f "$leftover" && ! -L "$leftover" ]]; then
        rm -f -- "$leftover"
      fi
    done
  fi

  # Drain the listing under pipefail; selecting an identity must not break
  # later security writes or hide a failure after the first match.
  signing_identity="$(
    security find-identity -v -p codesigning |
      awk -v team="(${DEVELOPER_ID_TEAM})\"" '!selected && index($0, "Developer ID Application") && index($0, team) { print $2; selected = 1 }'
  )"
  if [[ -z "${signing_identity}" ]]; then
    warn_unsigned "${executable}" "no Developer ID identity for team ${DEVELOPER_ID_TEAM}"
    return 0
  fi

  # nextest launches one binary several times at once (to list it, then per
  # test). Re-signing the file in place while another launch is executing it
  # invalidates that process's code signature and macOS kills it (SIGKILL,
  # no output). Sign a private copy instead and rename it over the original:
  # the rename is atomic and a process already running keeps the old file.
  # cp clones where supported and otherwise copies the bytes. A failure
  # leaves the original in place. Only GitHub Actions may run it unsigned.
  if ! signed_copy="$(mktemp "${executable}.signing.XXXXXX")"; then
    program_exists "$executable" "$requested" || return 0
    warn_unsigned "${executable}" "could not create a private copy"
    return 0
  fi
  if ! signing_output="$(cp -cp "${executable}" "${signed_copy}" 2>&1)"; then
    remove_private_copy
    program_exists "$executable" "$requested" || return 0
    warn_unsigned "${executable}" "could not copy for signing: ${signing_output}"
    return 0
  fi
  # Debug builds skip Apple's timestamp server so signing works offline.
  if ! signing_output="$(codesign --force --sign "${signing_identity}" --identifier "${debug_identifier}" --options runtime,hard,kill --timestamp=none "${signed_copy}" 2>&1)" ||
     ! has_debug_identity "${signed_copy}" "${debug_identifier}"; then
    remove_private_copy
    program_exists "$executable" "$requested" || return 0
    warn_unsigned "${executable}" "codesign failed: ${signing_output}"
    return 0
  fi
}

# Bin targets sit directly in the profile directory; test binaries in its
# deps/ subdirectory and examples in examples/.
profile_directory_for() {
  local directory
  directory="$(cd "$(dirname "$1")" && pwd)"
  case "$(basename "${directory}")" in
    deps | examples) dirname "${directory}" ;;
    *) echo "${directory}" ;;
  esac
}

# A file's identity for the verified list: its inode and inode-change time,
# to the nanosecond (an in-place overwrite keeps the inode).
# Cargo can install an older unsigned build with its original modification
# time (copies keep it), but any new file at the path gets a new inode and a
# new change time, which userland can't set back.
file_identity() {
  if stat --version > /dev/null 2>&1; then
    stat -L -c '%i:%z' "$1"
  else
    stat -L -f '%i:%Fc' "$1"
  fi
}

file_size() {
  if stat --version > /dev/null 2>&1; then
    stat -L -c '%s' "$1"
  else
    stat -L -f '%z' "$1"
  fi
}

# Cargo can copy the executable instead of hard-linking it. A test harness
# can share its stem and size, so compare the entire file before signing.
same_bin_contents() {
  local candidate_size
  if [[ "$1" -ef "$2" ]]; then return 0; fi
  candidate_size="$(file_size "$1" 2>/dev/null)" || return 1
  [[ "$candidate_size" == "$3" ]] && cmp -s "$1" "$2"
}

collect_bin_twins() {
  local executable="$1" name="${1##*/}" directory candidate
  directory="$(cd "$(dirname "$executable")" && pwd)"
  [[ "$profile_locked" == true && -d "$directory/deps" && ! -L "$directory/deps" ]] || return 0
  case "${directory##*/}" in deps | examples) return 0 ;; esac
  local exec_size candidate_identity
  exec_size="$(file_size "$executable" 2>/dev/null)" || return 0
  for candidate in "$directory/deps/${name//-/_}"-*; do
    [[ -f "$candidate" && -x "$candidate" && ! -L "$candidate" ]] || continue
    [[ "${candidate%-*}" == "$directory/deps/${name//-/_}" ]] || continue
    [[ "${candidate##*-}" =~ ^[0-9a-f]{16}$ ]] || continue
    candidate_identity="$(file_identity "$candidate" 2>/dev/null)" || continue
    same_bin_contents "$candidate" "$executable" "$exec_size" || continue
    if [[ "$candidate" -ef "$executable" && -z "$unsigned_snapshot" ]]; then
      if ! unsigned_snapshot="$(mktemp "$executable.signing.XXXXXX" 2>/dev/null)" ||
         ! cp -cp "$executable" "$unsigned_snapshot" 2>/dev/null; then
        remove_unsigned_snapshot
        program_exists "$executable" "$requested" || return 0
        warn_unsigned "$executable" "could not snapshot the hard-linked build"
        return 0
      fi
    fi
    twins+=("$candidate" "$candidate_identity")
  done
}

sync_bin_twins() {
  local executable="$1" old_inode="$2" expected_exec_identity="$3" twin
  shift 3
  local expected_twin_identity current_identity
  while (( $# )); do
    twin="$1"
    expected_twin_identity="$2"
    shift 2
    # Replacing the top-level name changes ctime on its old hard links.
    # Only refresh that timestamp after proving the inode and bytes survived.
    if [[ "${expected_twin_identity%%:*}" == "$old_inode" ]]; then
      current_identity="$(file_identity "$twin" 2>/dev/null)" || continue
      [[ "${current_identity%%:*}" == "$old_inode" && ! -L "$twin" ]] || continue
      cmp -s "$unsigned_snapshot" "$twin" || continue
      expected_twin_identity="$current_identity"
    fi
    # Clone into a private file. A running program must never share an
    # inode with an executable that Cargo can replace independently.
    if [[ "$(file_identity "$executable" 2>/dev/null)" != "$expected_exec_identity" ]]; then return 0; fi
    if ! twin_copy="$(mktemp "$twin.signing.XXXXXX" 2>/dev/null)" ||
       ! cp -cp "$executable" "$twin_copy" 2>/dev/null; then
      if [[ -n "$twin_copy" ]]; then rm -f -- "$twin_copy"; twin_copy=""; fi
      if [[ "$(file_identity "$executable" 2>/dev/null)" != "$expected_exec_identity" ]]; then return 0; fi
      [[ -f "$twin" ]] || continue
      warn_unsigned "$twin" "could not clone the signed executable"
      continue
    fi
    # Cargo does not take .debug-signing-lock. A rebuild can still land
    # between the final identity checks and the atomic rename.
    if [[ "$(file_identity "$executable" 2>/dev/null)" == "$expected_exec_identity" &&
          ! -L "$twin" && "$(file_identity "$twin" 2>/dev/null)" == "$expected_twin_identity" ]]; then
      if ! mv -f "$twin_copy" "$twin" 2>/dev/null; then
        rm -f -- "$twin_copy"
        if [[ -f "$twin" && -f "$executable" ]]; then warn_unsigned "$twin" "could not install the signed clone"; fi
      fi
    else
      rm -f -- "$twin_copy"
    fi
    twin_copy=""
  done
}

audit_profile() {
  local profile directory file name stem failed=0
  profile="$(cd "$1" && pwd)"
  sweep_listing="$(mktemp "${TMPDIR:-/tmp}/debug-signing-audit.XXXXXX")"
  for directory in "$profile" "$profile/deps" "$profile/examples"; do
    [[ -d "$directory" ]] || continue
    find "$directory" -maxdepth 1 -type f -perm -u+x ! -name '*.dylib' \
      ! -name '*.d' ! -name '*.rlib' ! -name '*.rmeta' ! -name '*.o' \
      ! -name '*.a' ! -name '*.so' ! -name '*.signing.*' -print0 >> "$sweep_listing"
  done
  while IFS= read -r -d '' file; do
    if has_debug_identity "$file" "$(debug_identifier_for "$file")"; then continue; fi
    name="${file##*/}"
    # Cargo retains earlier feature builds after replacing the profile bin.
    # Check the bin identity encoded by the artifact name independently.
    if [[ "${file%/*}" == "$profile/deps" && "$name" =~ ^([[:alnum:]_]+)-[0-9a-f]{16}$ ]]; then
      stem="${BASH_REMATCH[1]}"
      if has_debug_identity "$file" "$(program_identifier "${stem//_/-}")"; then continue; fi
    fi
    printf '%s\n' "$file" >&2
    failed=1
  done < "$sweep_listing"
  return "$failed"
}

# Set the caller's variable on success. Return false only for a missing
# neighbor. Keep refusals in the runner even when checking the cache.
read_program_identity() {
  local destination="$1" program="$2" requested="$3" value
  if value="$(file_identity "$program" 2>/dev/null)"; then
    printf -v "$destination" '%s' "$value"
    return 0
  fi
  program_exists "$program" "$requested" || return 1
  echo "cargo debug runner: could not read file identity for $(basename "$program")" >&2
  exit 1
}

sign_with_debug_identity() {
  local executable="$1" debug_identifier="$2" requested="$3"
  local identity current attempt signing_output signature_valid
  # collect_bin_twins fills this per-attempt array via Bash dynamic scope.
  local -a twins
  local old_inode
  for ((attempt=1; attempt<=3; attempt++)); do
    read_program_identity identity "$executable" "$requested" || return 0
    remove_unsigned_snapshot
    twins=()
    signature_valid=true
    if ! has_debug_identity "$executable" "$debug_identifier"; then
      program_exists "$executable" "$requested" || return 0
      old_inode="${identity%%:*}"
      collect_bin_twins "$executable"
      prepare_signed_copy "$executable" "$debug_identifier" "$requested"
      # A missing neighbor or a CI warning leaves no verified entry.
      if [[ -z "$signed_copy" ]]; then return 0; fi

      # Cargo does not take the signing lock. Discard a stale copy if a
      # build landed during signing. A build can still land in the small
      # gap between this last comparison and the atomic rename.
      if ! read_program_identity current "$executable" "$requested"; then
        remove_private_copy
        return 0
      fi
      if [[ "$current" != "$identity" ]]; then
        remove_private_copy
        continue
      fi
      if ! signing_output="$(mv -f "$signed_copy" "$executable" 2>&1)"; then
        remove_private_copy
        warn_unsigned "$executable" "could not install the signed copy: $signing_output"
        return 0
      fi
      signed_copy=""
      read_program_identity identity "$executable" "$requested" || return 0
      has_debug_identity "$executable" "$debug_identifier" || signature_valid=false
    fi

    # A rebuild during verification invalidates either result. Check the
    # replacement before refusing the launch or recording a verified file.
    read_program_identity current "$executable" "$requested" || return 0
    if [[ "$current" != "$identity" ]]; then continue; fi
    if [[ "$signature_valid" == false ]]; then
      warn_unsigned "$executable" "installed program failed signature verification"
      return 0
    fi
    if (( ${#twins[@]} )); then
      sync_bin_twins "$executable" "$old_inode" "$identity" "${twins[@]}"
      remove_unsigned_snapshot
      read_program_identity current "$executable" "$requested" || return 0
      if [[ "$identity" != "$current" ]]; then continue; fi
    fi
    if [[ -n "$sweep_verified" ]]; then
      printf 'runtime-hard-kill:%s %s\n' "$identity" "$executable" >> "$sweep_verified"
    fi
    return 0
  done
  warn_unsigned "$executable" "program kept changing during signing or verification"
}

list_profile_programs() {
  local profile_directory="$1" requested="$2"
  # Enumerate into a file so a failed or partial scan is a refusal, not a
  # silently shorter list.
  if ! find "${profile_directory}" -maxdepth 1 -type f -perm -u+x ! -name '*.dylib' ! -name '*.signing.*' -print0 > "${sweep_listing}"; then
    return 1
  fi
  # The executable about to run is always checked, whatever its name or kind:
  # the scan above skips symlinks and some names.
  printf '%s\0' "${requested}" >> "${sweep_listing}"
}

sweep_lost_neighbor=false
profile_is_verified() {
  local verified="$1" requested="$2" candidate identity
  [[ -f "$verified" ]] || return 1
  while IFS= read -r -d '' candidate; do
    if ! read_program_identity identity "$candidate" "$requested"; then
      sweep_lost_neighbor=true
      return 1
    fi
    grep -Fqx -- "runtime-hard-kill:$identity $candidate" "$verified" || return 1
  done < "$sweep_listing"
}

# A sweep lists only the requested test or example alongside the profile bins.
# Keep other programs' recorded identities until their next launch checks them.
# The first slash starts the absolute path, even when stat's time contains spaces.
keep_unlisted_programs() {
  local verified="$1" entry
  [[ -f "$verified" ]] || return 0
  LC_ALL=C tr '\0' '\n' < "$sweep_listing" |
    LC_ALL=C awk '
      FILENAME == "-" { seen[$0] = 1; next }
      index($0, "/") {
        path = substr($0, index($0, "/"))
        if (!seen[path]++) print
      }
    ' - "$verified" |
    while IFS= read -r entry; do
      if [[ -f "/${entry#*/}" ]]; then
        printf '%s\n' "$entry"
      fi
    done >> "$sweep_verified"
}

sign_profile_bins() {
  local profile_directory="$1" requested="$2"
  local verified="${profile_directory}/.debug-signing-verified"
  local candidate identity pass
  if ! sweep_listing="$(mktemp "${verified}.listing.XXXXXX")" ||
     ! sweep_verified="$(mktemp "${verified}.next.XXXXXX")"; then
    warn_unsigned "${profile_directory}" "could not create sweep files"
    return 0
  fi
  # An unchanged launch never waits for a signer or replaces its list.
  # Another launch may have finished signing while we waited. Start again
  # with the current directory contents and the latest verified identities.
  for pass in initial recheck; do
    if [[ "$pass" == recheck ]]; then lock_profile "$profile_directory"; fi
    if ! list_profile_programs "$profile_directory" "$requested"; then
      warn_unsigned "$profile_directory" "could not list its executables"
      return 0
    fi
    # A fresh scan can omit a vanished neighbor. Rewrite the list under
    # the lock in that case, even if every remaining entry is verified.
    if [[ "$sweep_lost_neighbor" == false ]] && profile_is_verified "$verified" "$requested"; then
      return 0
    fi
  done
  while IFS= read -r -d '' candidate; do
    read_program_identity identity "$candidate" "$requested" || continue
    identity="runtime-hard-kill:$identity"
    # Only the explicitly requested program can also appear in the scan.
    if [[ "$candidate" == "$requested" ]] && grep -Fqx -- "${identity} ${candidate}" "${sweep_verified}"; then
      continue
    fi
    if [[ -f "${verified}" ]] && grep -Fqx -- "${identity} ${candidate}" "${verified}"; then
      echo "${identity} ${candidate}" >> "${sweep_verified}"
      continue
    fi
    sign_with_debug_identity "$candidate" "$(debug_identifier_for "$candidate")" "$requested"
  done < "${sweep_listing}"
  keep_unlisted_programs "$verified"
  mv -f "${sweep_verified}" "${verified}"
  sweep_verified=""
}

if [[ "${1:-}" == "--audit-unsigned" ]]; then
  [[ $# == 2 && -d "$2" ]] || { echo 'usage: --audit-unsigned <profile-dir>' >&2; exit 1; }
  audit_profile "$2"
  exit 0
fi

if [[ "${1:-}" == "--sign-only" ]]; then
  shift
  for executable in "$@"; do
    program_exists "$executable"
    lock_profile "$(profile_directory_for "$executable")"
    sign_with_debug_identity "$executable" "$(debug_identifier_for "$executable")" "$executable"
    remove_unsigned_snapshot
    unlock_profile
  done
  exit 0
fi

executable="$1"
shift
program_exists "$executable"
# The sweep also checks (and signs) the executable itself, so an unchanged
# build costs a stat, not a full signature verification, on every launch.
sign_profile_bins "$(profile_directory_for "${executable}")" "$(cd "$(dirname "${executable}")" && pwd)/$(basename "${executable}")"
cleanup_signing_files
unlock_profile
program_exists "$executable"
trap - EXIT HUP INT TERM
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
