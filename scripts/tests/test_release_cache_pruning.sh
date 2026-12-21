#!/usr/bin/env bash
# Exercise the release planner and guard the apply path with a fake GitHub CLI.
set -euo pipefail
script="$(git rev-parse --show-toplevel)/scripts/tooling/prune-release-caches.sh"
started=2026-12-19T12:00:00.10Z
inventory='[
  {"id":1,"key":"v0-rust-release-arm64-background-Darwin-arm64-11111111-00000000","ref":"refs/heads/main","createdAt":"2026-12-17T12:00:00Z"},
  {"id":2,"key":"v1-rust-release-arm64-macos15-Darwin-arm64-22222222-22222222","ref":"refs/heads/main","createdAt":"2026-12-19T12:00:00.09Z"},
  {"id":3,"key":"v1-rust-release-arm64-macos15-Darwin-arm64-33333333-33333333","ref":"refs/heads/main","createdAt":"2026-12-19T12:00:00.1Z"}
]'
checks=0
expect_deletions() {
  local actual
  actual="$(bash "$script" --plan "$started" <<< "$1" | jq -c '[.[].delete[].id] | sort')"
  if [[ "$actual" != "$2" ]]; then
    echo "Expected deletions $2, got $actual" >&2
    exit 1
  fi
  checks=$((checks + 1))
}
expect_refusal() {
  local output
  if output="$(bash "$script" --plan "$started" <<< "$1" 2>&1)" || [[ "$output" != *"$2"* ]]; then
    echo "Expected refusal containing $2, got $output" >&2
    exit 1
  fi
  checks=$((checks + 1))
}

expect_deletions "$inventory" '[1,2]'
expect_deletions "$(jq 'reverse' <<< "$inventory")" '[1,2]'
# An exact hit, no stable replacement, and an ambiguous hit.
expect_deletions "$(jq '.[0:2]' <<< "$inventory")" '[1]'
expect_deletions "$(jq '.[0:1]' <<< "$inventory")" '[]'
expect_deletions "$(jq '.[2].createdAt = "2026-12-18T12:00:00Z"' <<< "$inventory")" '[]'
# Two tags saved since the writer started. Neither can claim the other save.
expect_deletions "$(jq '.[1].createdAt = "2026-12-19T12:00:01Z"' <<< "$inventory")" '[]'
expect_deletions "$(jq '.[0].createdAt = "2026-12-19T12:00:02Z"' <<< "$inventory")" '[2]'
# Never delete another version of the kept key or anything outside the family.
expect_deletions "$(jq '.[1].key = .[2].key' <<< "$inventory")" '[1]'
expect_deletions "$(jq '.[0].ref = "refs/tags/v1" | .[1].ref = "refs/pull/5/merge"' <<< "$inventory")" '[]'
expect_deletions "$(jq '.[0].key += "-extra" | .[1].key = "v1-rust-test-Linux-x64-11111111-00000000"' <<< "$inventory")" '[]'
expect_deletions "$(jq '.[0].key |= sub("v0"; "v2") | .[1].key += "\n"' <<< "$inventory")" '[]'
for invalid in '"1"' 0 -1 1.5 2 9007199254740992; do
  expect_refusal "$(jq --argjson id "$invalid" '.[0].id = $id' <<< "$inventory")" 'Invalid or duplicate'
done
expect_refusal "$(jq '.[0].createdAt = "not-a-date"' <<< "$inventory")" 'Invalid UTC'
expect_refusal "$(jq -n '[range(1000)]')" 'complete cache inventory'
expect_refusal "$inventory $inventory" 'complete cache inventory'

fixture="$(mktemp -d "${TMPDIR:-/tmp}/release-caches.XXXXXX")"
trap 'rm -rf "$fixture"' EXIT
export PATH="$fixture:$PATH" GH_CALLS="$fixture/calls" GH_INVENTORY="$inventory"
export GITHUB_REPOSITORY=example/repo GITHUB_RUN_ID=42 GITHUB_RUN_ATTEMPT=2
export GITHUB_EVENT_NAME=workflow_dispatch GITHUB_REF=refs/heads/main
export GH_JOBS='{"jobs":[{"name":"Apple Silicon release","conclusion":"success","startedAt":"2026-12-19T12:00:00.10Z"}]}'
cat > "$fixture/gh" <<'CLI'
#!/usr/bin/env bash
set -eu
echo "$*" >> "$GH_CALLS"
case "$1 $2" in
  'run view')
    [[ "$*" == 'run view 42 --repo example/repo --attempt 2 --json jobs' ]]
    printf '%s\n' "$GH_JOBS" ;;
  'cache list') echo "$GH_INVENTORY" ;;
  'cache delete') exit "${DELETE_STATUS:-0}" ;;
  *) exit 99 ;;
esac
CLI
chmod +x "$fixture/gh"
if GITHUB_EVENT_NAME=push bash "$script" --apply 2>/dev/null; then exit 1; fi
if GITHUB_REF=refs/tags/v1 bash "$script" --apply 2>/dev/null; then exit 1; fi
[[ ! -e "$GH_CALLS" ]]
# A successful unrelated job or a failed release cannot establish the writer boundary.
for jobs in \
  "$(jq '.jobs[0].name = "Other job"' <<< "$GH_JOBS")" \
  "$(jq '.jobs[0].conclusion = "failure"' <<< "$GH_JOBS")"; do
  : > "$GH_CALLS"
  if output="$(GH_JOBS="$jobs" bash "$script" --apply 2>&1)"; then
    echo 'Release pruning succeeded without a successful writer' >&2
    exit 1
  fi
  [[ "$output" == *"Missing successful release writer"* ]]
  [[ "$(cat "$GH_CALLS")" == 'run view 42 --repo example/repo --attempt 2 --json jobs' ]]
done
: > "$GH_CALLS"
bash "$script" --apply >/dev/null
[[ "$(grep '^cache delete' "$GH_CALLS")" == $'cache delete 1 --repo example/repo\ncache delete 2 --repo example/repo' ]]
: > "$GH_CALLS"
if GH_INVENTORY='[{}]' bash "$script" --apply >/dev/null 2>&1; then exit 1; fi
! grep -q '^cache delete' "$GH_CALLS" || exit 1
status=0
DELETE_STATUS=9 bash "$script" --apply >/dev/null || status=$?
[[ "$status" == 9 && "$(grep -c '^cache delete' "$GH_CALLS")" == 1 ]]
printf 'Release cache pruning: %d planner checks and 7 apply checks passed\n' "$checks"
