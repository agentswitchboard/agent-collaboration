#!/usr/bin/env bash
# Exercise scripts/tooling/promote-release-asset.sh against a stateful fake gh CLI.
set -euo pipefail

repository_root="$(git rev-parse --show-toplevel)"
script="$repository_root/scripts/tooling/promote-release-asset.sh"

fixture="$(mktemp -d "${TMPDIR:-/tmp}/promote-release-asset.XXXXXX")"
trap 'rm -rf "$fixture"' EXIT

export PATH="$fixture/bin:$PATH"
mkdir -p "$fixture/bin"

cat > "$fixture/bin/gh" <<'CLI'
#!/usr/bin/env bash
set -euo pipefail
state_file="$FAKE_GH_STATE"
calls_file="$FAKE_GH_CALLS"
echo "$*" >> "$calls_file"

[[ "$1" == "api" ]] || { echo "unexpected gh command: $*" >&2; exit 99; }
shift

method="GET"
if [[ "${1:-}" == "-X" ]]; then
  method="$2"
  shift 2
fi
path="$1"
shift

name_arg=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    -f)
      if [[ "$2" == name=* ]]; then
        name_arg="${2#name=}"
      fi
      shift 2
      ;;
    *) shift ;;
  esac
done

asset_id="${path##*/}"

fail_mode=""
case "$method:$asset_id" in
  PATCH:"${FAKE_EXISTING_ID:-}") fail_mode="${FAKE_EXISTING_PATCH_MODE:-}" ;;
  PATCH:"${FAKE_UPLOADED_ID:-}") fail_mode="${FAKE_UPLOADED_PATCH_MODE:-}" ;;
  DELETE:"${FAKE_EXISTING_ID:-}") fail_mode="${FAKE_DELETE_MODE:-}" ;;
esac

if [[ "$method" == "GET" ]]; then
  get_count=0
  if [[ -f "$fixture_get_count" ]]; then
    get_count="$(cat "$fixture_get_count")"
  fi
  get_count=$((get_count + 1))
  printf '%s' "$get_count" > "$fixture_get_count"
  if [[ -n "${FAKE_GET_FAIL_FIRST:-}" && "$get_count" -le "${FAKE_GET_FAIL_FIRST}" ]]; then
    echo "gh: HTTP 502 Bad Gateway" >&2
    exit 1
  fi
  if [[ "${FAKE_GET_ERROR:-}" != "" ]]; then
    echo "$FAKE_GET_ERROR" >&2
    exit 1
  fi
  asset="$(jq -c --arg id "$asset_id" '.[$id] // empty' "$state_file")"
  if [[ -z "$asset" ]]; then
    echo "gh: Not Found (HTTP 404)" >&2
    exit 1
  fi
  printf '%s\n' "$asset"
  exit 0
fi

if [[ "$method" == "PATCH" ]]; then
  if jq -e --arg id "$asset_id" --arg name "$name_arg" '
    to_entries | any(.key != $id and .value.name == $name)
  ' "$state_file" > /dev/null; then
    echo "gh: Validation Failed (HTTP 422): already_exists ($name_arg)" >&2
    exit 1
  fi
  case "$fail_mode" in
    fail_before_commit)
      echo "gh: EOF" >&2
      exit 1
      ;;
    fail_after_commit)
      tmp_state="${state_file}.tmp"
      jq --arg id "$asset_id" --arg name "$name_arg" '.[$id].name = $name' "$state_file" > "$tmp_state"
      mv -f "$tmp_state" "$state_file"
      echo "gh: empty response body" >&2
      exit 1
      ;;
    succeed_empty_body)
      tmp_state="${state_file}.tmp"
      jq --arg id "$asset_id" --arg name "$name_arg" '.[$id].name = $name' "$state_file" > "$tmp_state"
      mv -f "$tmp_state" "$state_file"
      exit 0
      ;;
  esac
  tmp_state="${state_file}.tmp"
  jq --arg id "$asset_id" --arg name "$name_arg" '.[$id].name = $name' "$state_file" > "$tmp_state"
  mv -f "$tmp_state" "$state_file"
  jq -c --arg id "$asset_id" '.[$id]' "$state_file"
  exit 0
fi

if [[ "$method" == "DELETE" ]]; then
  case "$fail_mode" in
    fail_after_commit)
      tmp_state="${state_file}.tmp"
      jq --arg id "$asset_id" 'del(.[$id])' "$state_file" > "$tmp_state"
      mv -f "$tmp_state" "$state_file"
      echo "gh: EOF" >&2
      exit 1
      ;;
    fail_before_commit)
      echo "gh: HTTP 500 Internal Server Error" >&2
      exit 1
      ;;
  esac
  tmp_state="${state_file}.tmp"
  jq --arg id "$asset_id" 'del(.[$id])' "$state_file" > "$tmp_state"
  mv -f "$tmp_state" "$state_file"
  exit 0
fi

echo "unsupported method: $method" >&2
exit 98
CLI
chmod +x "$fixture/bin/gh"

good_sha="aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
bad_sha="bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
asset_name="codex-router-darwin-arm64.tar.gz"
candidate_name="${asset_name}.candidate-100-1"
previous_name="${asset_name}.previous-100-1"

run_case() {
  local case_name="$1"
  local initial_state="$2"
  shift 2
  export FAKE_GH_STATE="$fixture/${case_name}.state.json"
  export FAKE_GH_CALLS="$fixture/${case_name}.calls.log"
  export fixture_get_count="$fixture/${case_name}.gets"
  printf '%s\n' "$initial_state" > "$FAKE_GH_STATE"
  : > "$FAKE_GH_CALLS"
  rm -f "$fixture_get_count"
  env \
    RELEASE_API="repos/example/repo/releases" \
    UPLOADED_ASSET_ID="200" \
    ASSET_NAME="$asset_name" \
    ASSET_SHA256="$good_sha" \
    RETRY_ATTEMPTS="3" \
    RETRY_DELAY_SECONDS="0" \
    FAKE_EXISTING_ID="100" \
    FAKE_UPLOADED_ID="200" \
    "$@" \
    bash "$script"
}

checks=0

# 1. Happy path without EXISTING_ASSET_ID.
run_case "happy_no_existing" "$(jq -nc --arg name "$candidate_name" --arg sha "sha256:$good_sha" '{
  "200": {"id": 200, "name": $name, "state": "uploaded", "digest": $sha}
}')"
[[ "$(jq -r '.["200"].name' "$FAKE_GH_STATE")" == "$asset_name" ]]
if grep -q -- '-X DELETE' "$FAKE_GH_CALLS"; then
  echo "unexpected DELETE without EXISTING_ASSET_ID" >&2
  exit 1
fi
checks=$((checks + 1))

# 2. Happy path with EXISTING_ASSET_ID (rename old -> promote candidate -> delete old).
run_case "happy_with_existing" "$(jq -nc --arg old "$asset_name" --arg cand "$candidate_name" --arg sha "sha256:$good_sha" '{
  "100": {"id": 100, "name": $old, "state": "uploaded", "digest": "sha256:old"},
  "200": {"id": 200, "name": $cand, "state": "uploaded", "digest": $sha}
}')" EXISTING_ASSET_ID="100" PREVIOUS_ASSET_NAME="$previous_name"
[[ "$(jq -r '.["200"].name' "$FAKE_GH_STATE")" == "$asset_name" ]]
[[ "$(jq -r 'has("100")' "$FAKE_GH_STATE")" == "false" ]]
checks=$((checks + 1))

# 3. Candidate PATCH fails AFTER server committed rename (with transient 502 on first GET) -> recovers, deletes old, exits 0.
run_case "candidate_patch_fail_after_commit" "$(jq -nc --arg old "$asset_name" --arg cand "$candidate_name" --arg sha "sha256:$good_sha" '{
  "100": {"id": 100, "name": $old, "state": "uploaded", "digest": "sha256:old"},
  "200": {"id": 200, "name": $cand, "state": "uploaded", "digest": $sha}
}')" EXISTING_ASSET_ID="100" PREVIOUS_ASSET_NAME="$previous_name" FAKE_UPLOADED_PATCH_MODE="fail_after_commit" FAKE_GET_FAIL_FIRST="1" 2>"$fixture/c3.err"
[[ "$(jq -r '.["200"].name' "$FAKE_GH_STATE")" == "$asset_name" ]]
[[ "$(jq -r 'has("100")' "$FAKE_GH_STATE")" == "false" ]]
grep -qi 'already committed' "$fixture/c3.err"
checks=$((checks + 1))

# 4. Candidate PATCH fails AND server still has candidate name -> rolls back EXISTING_ASSET_ID and exits 1.
if run_case "candidate_patch_fail_uncommitted" "$(jq -nc --arg old "$asset_name" --arg cand "$candidate_name" --arg sha "sha256:$good_sha" '{
  "100": {"id": 100, "name": $old, "state": "uploaded", "digest": "sha256:old"},
  "200": {"id": 200, "name": $cand, "state": "uploaded", "digest": $sha}
}')" EXISTING_ASSET_ID="100" PREVIOUS_ASSET_NAME="$previous_name" FAKE_UPLOADED_PATCH_MODE="fail_before_commit" 2>"$fixture/c4.err"; then
  echo "expected uncommitted candidate PATCH failure to fail closed" >&2
  exit 1
fi
[[ "$(jq -r '.["100"].name' "$FAKE_GH_STATE")" == "$asset_name" ]]
[[ "$(jq -r '.["200"].name' "$FAKE_GH_STATE")" == "$candidate_name" ]]
grep -Fq 'unable to promote the verified release asset' "$fixture/c4.err"
if grep -q -- '-X DELETE' "$FAKE_GH_CALLS"; then
  echo "unexpected DELETE after uncommitted candidate PATCH failure" >&2
  exit 1
fi
checks=$((checks + 1))

# 5. Candidate PATCH fails AFTER commit, but server asset has WRONG digest -> vacates public name, rolls back EXISTING_ASSET_ID, exits 1.
if run_case "candidate_patch_fail_wrong_digest" "$(jq -nc --arg old "$asset_name" --arg cand "$candidate_name" --arg sha "sha256:$bad_sha" '{
  "100": {"id": 100, "name": $old, "state": "uploaded", "digest": "sha256:old"},
  "200": {"id": 200, "name": $cand, "state": "uploaded", "digest": $sha}
}')" EXISTING_ASSET_ID="100" PREVIOUS_ASSET_NAME="$previous_name" FAKE_UPLOADED_PATCH_MODE="fail_after_commit" 2>"$fixture/c5.err"; then
  echo "expected wrong digest after PATCH failure to fail closed" >&2
  exit 1
fi
[[ "$(jq -r '.["100"].name' "$FAKE_GH_STATE")" == "$asset_name" ]]
[[ "$(jq -r '.["200"].name' "$FAKE_GH_STATE")" != "$asset_name" ]]
grep -Fq 'unable to promote the verified release asset' "$fixture/c5.err"
if grep -q -- '-X DELETE' "$FAKE_GH_CALLS"; then
  echo "unexpected DELETE after wrong digest rollback" >&2
  exit 1
fi
checks=$((checks + 1))

# 6. Candidate PATCH SUCCEEDS (both JSON body and empty body), but server asset has WRONG digest -> vacates public name, rolls back, exits 1.
for mode in "" "succeed_empty_body"; do
  if run_case "candidate_patch_ok_wrong_digest_${mode:-json}" "$(jq -nc --arg old "$asset_name" --arg cand "$candidate_name" --arg sha "sha256:$bad_sha" '{
    "100": {"id": 100, "name": $old, "state": "uploaded", "digest": "sha256:old"},
    "200": {"id": 200, "name": $cand, "state": "uploaded", "digest": $sha}
  }')" EXISTING_ASSET_ID="100" PREVIOUS_ASSET_NAME="$previous_name" FAKE_UPLOADED_PATCH_MODE="$mode" 2>"$fixture/c6.err"; then
    echo "expected wrong digest on successful PATCH (${mode:-json}) to fail closed" >&2
    exit 1
  fi
  [[ "$(jq -r '.["100"].name' "$FAKE_GH_STATE")" == "$asset_name" ]]
  [[ "$(jq -r '.["200"].name' "$FAKE_GH_STATE")" != "$asset_name" ]]
  grep -Fq 'unable to promote the verified release asset' "$fixture/c6.err"
  if grep -q -- '-X DELETE' "$FAKE_GH_CALLS"; then
    echo "unexpected DELETE after wrong digest on successful PATCH" >&2
    exit 1
  fi
  checks=$((checks + 1))
done

# 7. Candidate PATCH fails AFTER commit, but asset state is not "uploaded" -> vacates public name, rolls back, exits 1.
if run_case "candidate_patch_fail_bad_state" "$(jq -nc --arg old "$asset_name" --arg cand "$candidate_name" --arg sha "sha256:$good_sha" '{
  "100": {"id": 100, "name": $old, "state": "uploaded", "digest": "sha256:old"},
  "200": {"id": 200, "name": $cand, "state": "starter", "digest": $sha}
}')" EXISTING_ASSET_ID="100" PREVIOUS_ASSET_NAME="$previous_name" FAKE_UPLOADED_PATCH_MODE="fail_after_commit" 2>"$fixture/c7.err"; then
  echo "expected non-uploaded state to fail closed" >&2
  exit 1
fi
[[ "$(jq -r '.["100"].name' "$FAKE_GH_STATE")" == "$asset_name" ]]
[[ "$(jq -r '.["200"].name' "$FAKE_GH_STATE")" != "$asset_name" ]]
grep -Fq 'unable to promote the verified release asset' "$fixture/c7.err"
checks=$((checks + 1))

# 8. EXISTING_ASSET_ID rename PATCH fails AFTER server committed PREVIOUS_ASSET_NAME -> recovers and promotes candidate cleanly.
run_case "existing_patch_fail_after_commit" "$(jq -nc --arg old "$asset_name" --arg cand "$candidate_name" --arg sha "sha256:$good_sha" '{
  "100": {"id": 100, "name": $old, "state": "uploaded", "digest": "sha256:old"},
  "200": {"id": 200, "name": $cand, "state": "uploaded", "digest": $sha}
}')" EXISTING_ASSET_ID="100" PREVIOUS_ASSET_NAME="$previous_name" FAKE_EXISTING_PATCH_MODE="fail_after_commit" 2>"$fixture/c8.err"
[[ "$(jq -r '.["200"].name' "$FAKE_GH_STATE")" == "$asset_name" ]]
[[ "$(jq -r 'has("100")' "$FAKE_GH_STATE")" == "false" ]]
checks=$((checks + 1))

# 9. EXISTING_ASSET_ID rename PATCH fails BEFORE commit -> fails before touching candidate.
if run_case "existing_patch_fail_before_commit" "$(jq -nc --arg old "$asset_name" --arg cand "$candidate_name" --arg sha "sha256:$good_sha" '{
  "100": {"id": 100, "name": $old, "state": "uploaded", "digest": "sha256:old"},
  "200": {"id": 200, "name": $cand, "state": "uploaded", "digest": $sha}
}')" EXISTING_ASSET_ID="100" PREVIOUS_ASSET_NAME="$previous_name" FAKE_EXISTING_PATCH_MODE="fail_before_commit" 2>"$fixture/c9.err"; then
  echo "expected uncommitted existing-asset rename failure to abort" >&2
  exit 1
fi
[[ "$(jq -r '.["100"].name' "$FAKE_GH_STATE")" == "$asset_name" ]]
[[ "$(jq -r '.["200"].name' "$FAKE_GH_STATE")" == "$candidate_name" ]]
if grep -q 'assets/200' "$FAKE_GH_CALLS"; then
  echo "candidate asset was touched after existing-asset rename failed" >&2
  exit 1
fi
checks=$((checks + 1))

# 10. Final DELETE fails AFTER server already deleted EXISTING_ASSET_ID (404 on recheck) -> recovers and exits 0.
run_case "delete_fail_after_commit_404" "$(jq -nc --arg old "$asset_name" --arg cand "$candidate_name" --arg sha "sha256:$good_sha" '{
  "100": {"id": 100, "name": $old, "state": "uploaded", "digest": "sha256:old"},
  "200": {"id": 200, "name": $cand, "state": "uploaded", "digest": $sha}
}')" EXISTING_ASSET_ID="100" PREVIOUS_ASSET_NAME="$previous_name" FAKE_DELETE_MODE="fail_after_commit" 2>"$fixture/c10.err"
[[ "$(jq -r '.["200"].name' "$FAKE_GH_STATE")" == "$asset_name" ]]
[[ "$(jq -r 'has("100")' "$FAKE_GH_STATE")" == "false" ]]
checks=$((checks + 1))

# 11. Final DELETE fails and asset STILL EXISTS (200 on recheck) -> exits 1.
if run_case "delete_fail_still_exists" "$(jq -nc --arg old "$asset_name" --arg cand "$candidate_name" --arg sha "sha256:$good_sha" '{
  "100": {"id": 100, "name": $old, "state": "uploaded", "digest": "sha256:old"},
  "200": {"id": 200, "name": $cand, "state": "uploaded", "digest": $sha}
}')" EXISTING_ASSET_ID="100" PREVIOUS_ASSET_NAME="$previous_name" FAKE_DELETE_MODE="fail_before_commit" 2>"$fixture/c11.err"; then
  echo "expected persistent DELETE failure when asset still exists to fail" >&2
  exit 1
fi
[[ "$(jq -r 'has("100")' "$FAKE_GH_STATE")" == "true" ]]
checks=$((checks + 1))

# 12. Final DELETE fails and recheck returns non-404 API error (500), including
# an error mentioning an asset ID containing "404" -> exits 1 (fail closed!).
if run_case "delete_fail_recheck_500_with_404_id" "$(jq -nc --arg old "$asset_name" --arg cand "$candidate_name" --arg sha "sha256:$good_sha" '{
  "40499": {"id": 40499, "name": $old, "state": "uploaded", "digest": "sha256:old"},
  "200": {"id": 200, "name": $cand, "state": "uploaded", "digest": $sha}
}')" EXISTING_ASSET_ID="40499" FAKE_EXISTING_ID="40499" PREVIOUS_ASSET_NAME="$previous_name" FAKE_DELETE_MODE="fail_before_commit" FAKE_GET_ERROR="gh: HTTP 500 Internal Server Error on repos/example/repo/releases/assets/40499" 2>"$fixture/c12.err"; then
  echo "expected HTTP 500 error containing asset id 40499 after DELETE failure to fail closed" >&2
  exit 1
fi
[[ "$(jq -r 'has("40499")' "$FAKE_GH_STATE")" == "true" ]]
checks=$((checks + 1))

printf 'promote-release-asset: %d checks passed\n' "$checks"
