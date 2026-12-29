#!/usr/bin/env bash
# Exercise deletion selection and the real CLI wrapper without deleting caches.
set -euo pipefail
repository_root="$(git rev-parse --show-toplevel)"
prune_script="$repository_root/scripts/tooling/prune-main-caches.sh"
cache_command="$repository_root/scripts/tooling/ci-rust-cache-command.sh"
fixture_root="$(mktemp -d "${TMPDIR:-/tmp}/main-caches.XXXXXX")"
trap 'rm -rf "$fixture_root"' EXIT
writers_started_at=2026-10-27T01:00:00Z

# The command wrapper supplies the pinned toolchain and forwards actual probes.
[[ "$(RUST_TOOLCHAIN=1.98.1 bash "$cache_command" rustup toolchain list --quiet)" == 1.98.1 ]]
[[ "$(bash "$cache_command" printf '%s\n' 'argument with spaces')" == 'argument with spaces' ]]
cat > "$fixture_root/compiler-probe" <<'PROBE'
#!/usr/bin/env bash
set -euo pipefail
case "${0##*/}:$#:$*" in
  'rustc:1:-vV') printf '%s\n' 'active compiler' ;;
  'rustup:4:run 1.98.1 rustc -vV') printf '%s\n' 'selected compiler' ;;
  'cargo:5:metadata --all-features --format-version 1 --no-deps') printf '%s\n' '{"workspace_members":[]}' ;;
  'cargo:4:metadata --all-features --format-version 1') exit 23 ;;
  *) exit 99 ;;
esac
PROBE
chmod +x "$fixture_root/compiler-probe"
for probe in rustc rustup cargo; do
  ln -s compiler-probe "$fixture_root/$probe"
done
[[ "$(PATH="$fixture_root:$PATH" bash "$cache_command" rustc -vV)" == 'active compiler' ]]
[[ "$(PATH="$fixture_root:$PATH" bash "$cache_command" rustup run 1.98.1 rustc -vV)" == 'selected compiler' ]]
[[ "$(PATH="$fixture_root:$PATH" bash "$cache_command" cargo metadata --all-features --format-version 1 --no-deps)" == '{"workspace_members":[]}' ]]
metadata_exit=0
PATH="$fixture_root:$PATH" bash "$cache_command" cargo metadata --all-features --format-version 1 || metadata_exit=$?
[[ "$metadata_exit" == 23 ]]

# Only a stable target can retire legacy caches. Static also replaces both
# historical e2e namespaces and static entries with different restore prefixes.
for family in static test wasm wasm-release wire-contracts; do
  jq -n --arg family "$family" '
    ["v0-rust-" + $family, "v1-rust-" + $family]
    + (if $family == "static" then ["v0-rust-e2e", "v1-rust-e2e", "v1-rust-static"] else [] end)
    | to_entries | map({id: (.key + 1), ref: "refs/heads/main", createdAt: "2026-10-26T01:00:00Z",
        key: (.value + "-Linux-x64-aaaaaaa" + (.key | tostring) + "-11111111")})
  ' > "$fixture_root/legacy.json"
  target="linux-x64-mbx-v1-$family-target-rust-111111111111-deps-aaaaaaaaaaaaaaaa"
  jq --arg target "$target" '. + [{id:10, key:$target, ref:"refs/heads/main",
    createdAt:"2026-10-27T01:00:01Z"}]' "$fixture_root/legacy.json" > "$fixture_root/migration.json"
  for since in "$writers_started_at" 2026-10-28T01:00:00Z; do
    expected_reason=null
    if [[ "$since" != "$writers_started_at" ]]; then
      expected_reason='"Stable CI replacement already present"'
    fi
    bash "$prune_script" --plan "$since" < "$fixture_root/migration.json" |
      jq -e --arg family "$family" --arg target "$target" --argjson reason "$expected_reason" --slurpfile legacy "$fixture_root/legacy.json" '
        length == 1 and .[0].family == ("mbx-" + $family + "-target")
        and .[0].keepKey == $target and ([.[].delete[].id] | sort) == [$legacy[0][].id]
        and .[0].reason == $reason' > /dev/null
  done
  bash "$prune_script" --plan "$writers_started_at" < "$fixture_root/legacy.json" |
    jq -e 'length == 1 and .[0].reason == "No stable CI replacement available" and .[0].delete == []' > /dev/null
done

# Rotate only the families and payloads replaced by this run.
jq -n '
  def target($generation): "linux-x64-mbx-" + $generation + "-target-rust-111111111111-deps-aaaaaaaaaaaaaaaa";
  ["v1-static", "v1-test", "v1-wasm", "v2-static", "v2-test"]
  | map(target(.), target(.) + "-source-times")
  | to_entries | map({id: (.key + 1), key: .value, ref: "refs/heads/main",
      createdAt: (if .value | contains("-v2-") then "2026-10-27T01:00:01Z" else "2026-10-26T01:00:00Z" end)})
' | bash "$prune_script" --plan "$writers_started_at" |
  jq -e '
    def rotated($family; $old):
      any(.[]; .family == $family and [.delete[].id] == [$old]
        and .keepKey == (.delete[0].key | sub("-v1-"; "-v2-")));
    length == 6
    and rotated("mbx-static-target"; 1) and rotated("mbx-static-source-times"; 2)
    and rotated("mbx-test-target"; 3) and rotated("mbx-test-source-times"; 4)
    and any(.[]; .family == "mbx-wasm-target" and .keepKey == null and .delete == [])
    and any(.[]; .family == "mbx-wasm-source-times" and .keepKey == null and .delete == [])' > /dev/null

# The trimmed test generation retires both earlier targets and their source times.
jq -n '
  ["v1-test", "v2-test", "v3-test"]
  | map("linux-x64-mbx-" + . + "-target-rust-111111111111-deps-aaaaaaaaaaaaaaaa")
  | map(., . + "-source-times")
  | to_entries | map({id: (.key + 1), key: .value, ref: "refs/heads/main",
      createdAt: (if .value | contains("-v3-") then "2026-10-27T01:00:01Z" else "2026-10-26T01:00:00Z" end)})
' | bash "$prune_script" --plan "$writers_started_at" |
  jq -e 'length == 2 and all(.[]; .keepKey | contains("-v3-test-"))
    and any(.[]; .family == "mbx-test-target" and ([.delete[].id] | sort) == [1,3])
    and any(.[]; .family == "mbx-test-source-times" and ([.delete[].id] | sort) == [2,4])' > /dev/null

# Distinct prior targets give no basis for choosing one on a cache hit.
jq '. + [.[-1] | .id = 11 | .key |= sub("111111111111"; "222222222222")]' "$fixture_root/migration.json" |
  bash "$prune_script" --plan 2026-10-28T01:00:00Z |
  jq -e 'length == 1 and .[0].reason == "No key saved in this run" and .[0].delete == []' > /dev/null

# Source timestamps and incremental artifacts rotate independently of the target.
# A toolchain bump can also switch from the dependency hash to the commit fallback.
jq -n '
  def target: "linux-x64-mbx-v1-static-target-rust-";
  (target + "111111111111-deps-aaaaaaaaaaaaaaaa") as $old
  | (target + "222222222222" + "-" + ("b" * 40)) as $new
  | [$old, $old + "-source-times", $old + "-incremental", $old + "-incremental-" + ("a" * 40),
     $new, $new + "-source-times", $new + "-incremental-" + ("b" * 40)]
  | to_entries | map({id: (.key + 1), key: .value, ref: "refs/heads/main",
      createdAt: (if .key < 4 then "2026-10-26T01:00:00Z" else "2026-10-27T01:00:01Z" end)})
' | bash "$prune_script" --plan "$writers_started_at" |
  jq -e 'length == 3 and all(.[]; .keepKey | contains("rust-222222222222-"))
    and any(.[]; .family == "mbx-static-target" and [.delete[].id] == [1])
    and any(.[]; .family == "mbx-static-source-times" and [.delete[].id] == [2])
    and any(.[]; .family == "mbx-static-incremental" and ([.delete[].id] | sort) == [3,4])' > /dev/null

jq -n '
  ["static", "test", "wire-contracts", "wasm"]
  | map("linux-x64-mbx-v1-" + . + "-target-rust-111111111111-deps-")
  | . + ["Linux-X64-rust-tools-", "Linux-X64-rust-tools-sqlx-", "Linux-X64-worker-build-"]
  | to_entries | map(
      (.value | startswith("linux-x64-mbx-")) as $rust_cache
      | [{id: (100 + .key), key: (.value + (if $rust_cache then "1111111111111111" else "z-old" end)), ref: "refs/heads/main",
        createdAt: "2026-10-26T01:00:00Z", sizeInBytes: 10},
       {id: (200 + .key), key: (.value + (if $rust_cache then "2222222222222222" else "a-new" end)), ref: "refs/heads/main",
        createdAt: "2026-10-27T01:00:01.2Z", sizeInBytes: 20}]) | add
  | . + [{id: 900, key: "v0-rust-static-pr", ref: "refs/pull/1/merge",
          createdAt: "2026-10-27T01:00:02Z", sizeInBytes: 30},
         {id: 901, key: "v0-rust-static-tag", ref: "refs/tags/v1.0.0",
          createdAt: "2026-10-26T01:00:00Z", sizeInBytes: 40},
         {id: 902, key: "unrelated-cache", ref: "refs/heads/main",
          createdAt: "2026-10-26T01:00:00Z", sizeInBytes: 50}]
  | reverse
' > "$fixture_root/inventory.json"

bash "$prune_script" --plan "$writers_started_at" < "$fixture_root/inventory.json" > "$fixture_root/plan.json"
jq -e 'length == 7 and ([.[].delete[].id] | sort) == [100,101,102,103,104,105,106]
  and all(.[]; .keepKey | endswith("-2222222222222222") or endswith("a-new"))' "$fixture_root/plan.json" > /dev/null

# An exact hit has only one key and creates no new archive.
jq 'map(select(.id >= 200) | .createdAt = "2026-10-26T01:00:00Z")' "$fixture_root/inventory.json" > "$fixture_root/hits.json"
bash "$prune_script" --plan "$writers_started_at" < "$fixture_root/hits.json" |
  jq -e 'length == 7 and all(.[]; .reason == "No key saved in this run" and .delete == [])' > /dev/null
# Never delete an older cache version under the protected key either.
jq '. + [(.[] | select(.id == 200)) + {id: 903, createdAt: "2026-10-26T00:00:00Z"}]' "$fixture_root/inventory.json" > "$fixture_root/versions.json"
bash "$prune_script" --plan "$writers_started_at" < "$fixture_root/versions.json" | jq -e '([.[].delete[].id] | sort) == [100,101,102,103,104,105,106]' > /dev/null

# Compare fractional seconds accurately at the writer-start boundary.
printf '%s\n' '[
  {"id":1,"key":"linux-x64-mbx-v1-static-target-rust-111111111111-deps-1111111111111111","ref":"refs/heads/main","createdAt":"2026-10-27T01:00:00.09Z"},
  {"id":2,"key":"linux-x64-mbx-v1-static-target-rust-111111111111-deps-2222222222222222","ref":"refs/heads/main","createdAt":"2026-10-27T01:00:00.2Z"}
]' | bash "$prune_script" --plan 2026-10-27T01:00:00.100000001Z | jq -e '.[0].keepKey == "linux-x64-mbx-v1-static-target-rust-111111111111-deps-2222222222222222" and [.[].delete[].id] == [1]' > /dev/null

# A run with exact hits can have several older keys in the same group.
jq 'map(.createdAt = "2026-10-26T01:00:00Z")' "$fixture_root/inventory.json" > "$fixture_root/no-saves.json"
bash "$prune_script" --plan "$writers_started_at" < "$fixture_root/no-saves.json" > "$fixture_root/no-saves-plan.json"
jq -e 'length == 7 and all(.[]; .keepKey == null and .reason == "No key saved in this run" and .delete == [])' \
  "$fixture_root/no-saves-plan.json" > /dev/null

# Multiple saves, invalid IDs and truncated inventories fail closed.
expect_plan_failure() {
  local plan_exit=0
  bash "$prune_script" --plan "$writers_started_at" < "$1" \
    > "$fixture_root/refused.stdout" 2> "$fixture_root/refused.stderr" || plan_exit=$?
  if [[ "$plan_exit" != 5 || -s "$fixture_root/refused.stdout" || "$(cat "$fixture_root/refused.stderr")" != *"$2"* ]]; then
    echo "Expected exit 5, no plan and diagnostic containing: $2" >&2
    exit 1
  fi
}
jq 'map(.createdAt = "2026-10-27T01:00:01Z")' "$fixture_root/inventory.json" > "$fixture_root/multiple.json"
expect_plan_failure "$fixture_root/multiple.json" 'Multiple keys saved in this run'
jq '.[0].id = "not-an-id"' "$fixture_root/inventory.json" > "$fixture_root/invalid.json"
expect_plan_failure "$fixture_root/invalid.json" 'Invalid or duplicate cache identity'
jq '.[0].id = .[1].id' "$fixture_root/inventory.json" > "$fixture_root/duplicate.json"
expect_plan_failure "$fixture_root/duplicate.json" 'Invalid or duplicate cache identity'
jq -n '[range(1000) | {id: (1 + .), key: "unrelated", ref: "refs/heads/main"}]' > "$fixture_root/truncated.json"
expect_plan_failure "$fixture_root/truncated.json" 'Cache inventory must be a complete array with fewer than 1000 entries'

# A new production WASM key never displaces a test WASM key.
jq '[.[] | select(.id == 103 or .id == 203)]
  | . + map(.id += 1 | .key |= sub("-wasm-"; "-wasm-release-"))' "$fixture_root/inventory.json" |
  bash "$prune_script" --plan "$writers_started_at" |
  jq -e 'length == 2
    and any(.[]; .family == "mbx-wasm-target" and [.delete[].id] == [103])
    and any(.[]; .family == "mbx-wasm-release-target" and [.delete[].id] == [104])' > /dev/null

# Historical wire-contracts keys remain separate from workspace tests.
jq 'map(select(.id == 101 or .id == 102 or .id == 202))' "$fixture_root/inventory.json" |
  bash "$prune_script" --plan "$writers_started_at" |
  jq -e 'length == 2
    and any(.[]; .family == "mbx-test-target" and .keepKey == null
      and .reason == "No key saved in this run" and .delete == [])
    and any(.[]; .family == "mbx-wire-contracts-target" and [.delete[].id] == [102])' > /dev/null

jq '. + [.[] | select(.id == 203) | .id = 403 | .key |= sub("111111111111"; "222222222222")]' \
  "$fixture_root/inventory.json" > "$fixture_root/rust-ambiguous.json"
expect_plan_failure "$fixture_root/rust-ambiguous.json" 'Multiple keys saved in this run for mbx-wasm-target'
for key in linux-x64-mbx-unknown mbx-compiler-pages-v1-a \
  linux-x64-mbx-v0-static-target-rust-111111111111-deps-aaaaaaaaaaaaaaaa \
  linux-x64-mbx-v01-test-target-rust-111111111111-deps-aaaaaaaaaaaaaaaa \
  linux-x64-mbx-v1-unknown-target-rust-111111111111-deps-aaaaaaaaaaaaaaaa \
  linux-x64-mbx-v1-test-target-rust-111111111111-deps-aaaaaaaaaaaaaaaa-source-times-extra \
  v1-rust-wasm-unrecognized v0-rust-unknown-Linux-x64-bbbbbbbb-22222222 \
  v2-rust-test-Linux-x64-bbbbbbbb-22222222; do
  jq --arg key "$key" '.[0].key = $key' "$fixture_root/inventory.json" > "$fixture_root/unknown.json"
  case "$key" in
    v*-rust-*) expect_plan_failure "$fixture_root/unknown.json" "Unexpected rust-cache key: $key" ;;
    *) expect_plan_failure "$fixture_root/unknown.json" "Unexpected mbx cache key: $key" ;;
  esac
done

# Release workflow caches: several main keys, none saved by this run, are left alone.
jq '. + [
  {id:400,key:"v0-rust-release-arm64-background-Darwin-arm64-aaaaaaaa-11111111",ref:"refs/heads/main",createdAt:"2026-10-20T01:00:00Z",sizeInBytes:10},
  {id:401,key:"v0-rust-release-arm64-background-Darwin-arm64-aaaaaaaa-22222222",ref:"refs/heads/main",createdAt:"2026-10-27T01:00:01Z",sizeInBytes:20},
  {id:402,key:"v1-rust-release-arm64-macos15-Darwin-arm64-bbbbbbbb-11111111",ref:"refs/heads/main",createdAt:"2026-10-27T01:00:01Z",sizeInBytes:30}
]' "$fixture_root/inventory.json" > "$fixture_root/with-release.json"
if ! bash "$prune_script" --plan "$writers_started_at" < "$fixture_root/with-release.json" |
  jq -e '([.[].delete[].id] | sort) == [100,101,102,103,104,105,106] and all(.[]; .family | contains("rust-release-") | not)' > /dev/null; then
  echo 'Release workflow caches must never be selected or block pruning' >&2
  exit 1
fi

# pnpm follows the same save rule and protects other refs.
jq '. + [
  {id:300,key:"node-cache-Linux-x64-pnpm-old-a",ref:"refs/heads/main",createdAt:"2026-10-26T01:00:00Z",sizeInBytes:10},
  {id:301,key:"node-cache-Linux-x64-pnpm-old-b",ref:"refs/heads/main",createdAt:"2026-10-26T02:00:00Z",sizeInBytes:20},
  {id:930,key:"node-cache-Linux-x64-pnpm-pr",ref:"refs/pull/1/merge",createdAt:"2026-10-27T01:00:01Z",sizeInBytes:30},
  {id:931,key:"node-cache-Linux-x64-pnpm-tag",ref:"refs/tags/v1.0.0",createdAt:"2026-10-27T01:00:01Z",sizeInBytes:40},
  {id:932,key:"node-cache-Linux-x64-npm-other",ref:"refs/heads/main",createdAt:"2026-10-26T01:00:00Z",sizeInBytes:50}
]' "$fixture_root/inventory.json" > "$fixture_root/with-pnpm.json"
bash "$prune_script" --plan "$writers_started_at" < "$fixture_root/with-pnpm.json" > "$fixture_root/pnpm-plan.json"
jq -e '([.[].delete[].id] | sort) == [100,101,102,103,104,105,106]
  and any(.[]; .family == "node-cache-Linux-x64-pnpm-" and .reason == "No key saved in this run" and .delete == [])' \
  "$fixture_root/pnpm-plan.json" > /dev/null
jq 'map(if .id == 300 then .createdAt = "2026-10-27T01:00:01Z" else . end)' "$fixture_root/with-pnpm.json" > "$fixture_root/fresh-pnpm.json"
bash "$prune_script" --plan "$writers_started_at" < "$fixture_root/fresh-pnpm.json" |
  jq -e '([.[].delete[].id] | sort) == [100,101,102,103,104,105,106,301]
    and any(.[]; .family == "node-cache-Linux-x64-pnpm-" and .keepKey == "node-cache-Linux-x64-pnpm-old-a")' > /dev/null

# Both Worker jobs can save tools in the same main run, each replacing only its own older key.
printf '%s\n' '[
  {"id":1,"key":"Linux-X64-worker-build-old","ref":"refs/heads/main","createdAt":"2026-10-26T01:00:00Z"},
  {"id":2,"key":"Linux-X64-worker-build-current","ref":"refs/heads/main","createdAt":"2026-10-27T01:00:01Z"},
  {"id":3,"key":"Linux-X64-production-worker-tools-old","ref":"refs/heads/main","createdAt":"2026-10-26T01:00:00Z"},
  {"id":4,"key":"Linux-X64-production-worker-tools-current","ref":"refs/heads/main","createdAt":"2026-10-27T01:00:02Z"}
]' | bash "$prune_script" --plan "$writers_started_at" |
  jq -e 'length == 2
    and any(.[]; .family == "Linux-X64-worker-build-"
      and .keepKey == "Linux-X64-worker-build-current" and [.delete[].id] == [1])
    and any(.[]; .family == "Linux-X64-production-worker-tools-"
      and .keepKey == "Linux-X64-production-worker-tools-current" and [.delete[].id] == [3])' > /dev/null

# Exercise the exact runner.arch spelling used by the explicit cache actions.
for prefix in Linux-X64-sqlite-scan- Linux-X64-central-node-tools- Linux-X64-production-worker-tools- node-cache-Linux-X64-pnpm-; do
  jq -n --arg prefix "$prefix" '[
    {id: 1, key: ($prefix + "old"), ref: "refs/heads/main", createdAt: "2026-10-26T01:00:00Z"},
    {id: 2, key: ($prefix + "current"), ref: "refs/heads/main", createdAt: "2026-10-27T01:00:01Z"},
    {id: 3, key: ($prefix + "pr"), ref: "refs/pull/1/merge", createdAt: "2026-10-26T01:00:00Z"}
  ]' | bash "$prune_script" --plan "$writers_started_at" |
    jq -e --arg prefix "$prefix" 'length == 1 and .[0].keepKey == ($prefix + "current")
      and [.[].delete[].id] == [1]' > /dev/null
done

# Stub only the remote service; run the actual apply guard, plan and delete loop.
cat > "$fixture_root/gh" <<'GH'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >> "$GH_CALLS"
if [[ "$1 $2" == 'run view' ]]; then
  cat "$GH_JOB_FIXTURE"
elif [[ "$1 $2" == 'cache list' ]]; then
  cat "$GH_FIXTURE"
elif [[ "$1 $2" == 'cache delete' ]]; then
  [[ "${GH_DELETE_FAILURE:-0}" == 0 ]] || exit 9
else
  exit 10
fi
GH
chmod +x "$fixture_root/gh"
export GH_CALLS="$fixture_root/calls" GH_FIXTURE="$fixture_root/inventory.json"
printf '%s\n' '{"createdAt":"2026-10-26T01:00:00Z","jobs":[
  {"name":"Prune superseded main caches","startedAt":"2026-10-27T02:00:00Z","conclusion":null},
  {"name":"Central Worker build and local workerd conformance (2/2)","startedAt":"2026-10-27T01:00:00Z","conclusion":"success"},
  {"name":"Central Worker build and local workerd conformance (1/2)","startedAt":"2026-10-27T01:00:02Z","conclusion":"success"},
  {"name":"Static validation","startedAt":"2026-10-27T01:00:03Z","conclusion":"success"},
  {"name":"Test Rust workspace (1/2)","startedAt":"2026-10-27T01:00:03Z","conclusion":"failure"},
  {"name":"Test Rust workspace (2/2)","startedAt":"0001-01-01T00:00:00Z","conclusion":"skipped"}
]}' > "$fixture_root/jobs.json"
export GH_JOB_FIXTURE="$fixture_root/jobs.json" GITHUB_RUN_ID=1 GITHUB_RUN_ATTEMPT=1
export PATH="$fixture_root:$PATH"
for event_ref in 'pull_request refs/pull/1/merge' 'push refs/tags/v1.0.0' 'workflow_dispatch refs/heads/main'; do
  : > "$GH_CALLS"
  read -r event_name event_ref_name <<< "$event_ref"
  if GITHUB_EVENT_NAME="$event_name" GITHUB_REF="$event_ref_name" GITHUB_REPOSITORY=example/repo \
    bash "$prune_script" --apply > /dev/null 2>&1; then
    echo "Deletion was allowed for $event_ref" >&2
    exit 1
  fi
  [[ ! -s "$GH_CALLS" ]]
done

: > "$GH_CALLS"
GITHUB_EVENT_NAME=push GITHUB_REF=refs/heads/main GITHUB_REPOSITORY=example/repo \
  bash "$prune_script" --apply > /dev/null
awk '$1 == "cache" && $2 == "delete" {print $3}' "$GH_CALLS" | jq -s -e 'sort == [100,101,102,103,104,105,106]' > /dev/null
[[ "$(wc -l < "$GH_CALLS" | tr -d ' ')" == 10 ]]

: > "$GH_CALLS"
GITHUB_EVENT_NAME=push GITHUB_REF=refs/heads/main GITHUB_REPOSITORY=example/repo \
  GH_FIXTURE="$fixture_root/no-saves.json" bash "$prune_script" --apply > /dev/null
awk '$1 == "cache" && $2 == "delete" {print $3}' "$GH_CALLS" | jq -s -e 'length == 0' > /dev/null
[[ "$(wc -l < "$GH_CALLS" | tr -d ' ')" == 3 ]]

: > "$GH_CALLS"
if GITHUB_EVENT_NAME=push GITHUB_REF=refs/heads/main GITHUB_REPOSITORY=example/repo \
  GH_FIXTURE="$fixture_root/multiple.json" bash "$prune_script" --apply > /dev/null 2>&1; then
  echo 'Ambiguous apply unexpectedly succeeded' >&2
  exit 1
fi
[[ "$(wc -l < "$GH_CALLS" | tr -d ' ')" == 2 ]]

: > "$GH_CALLS"
set +e
GITHUB_EVENT_NAME=push GITHUB_REF=refs/heads/main GITHUB_REPOSITORY=example/repo GH_DELETE_FAILURE=1 \
  bash "$prune_script" --apply > /dev/null 2>&1
delete_status=$?
set -e
[[ "$delete_status" == 9 && "$(wc -l < "$GH_CALLS" | tr -d ' ')" == 3 ]]

# Report budget pressure instead of deleting the protected working set.
jq -n '[{id:1,key:"linux-x64-mbx-v1-static-target-rust-111111111111-deps-2222222222222222",ref:"refs/heads/main",
  createdAt:"2026-10-27T01:00:01Z",sizeInBytes:10000000001}]' > "$fixture_root/overbudget.json"
: > "$GH_CALLS"
if GITHUB_EVENT_NAME=push GITHUB_REF=refs/heads/main GITHUB_REPOSITORY=example/repo \
  GH_FIXTURE="$fixture_root/overbudget.json" bash "$prune_script" --apply > /dev/null 2>&1; then
  echo 'Over-budget working set unexpectedly succeeded' >&2
  exit 1
fi
[[ "$(wc -l < "$GH_CALLS" | tr -d ' ')" == 3 ]]

printf '%s\n' '{"jobs":[]}' > "$fixture_root/no-writers.json"
: > "$GH_CALLS"
if GITHUB_EVENT_NAME=push GITHUB_REF=refs/heads/main GITHUB_REPOSITORY=example/repo \
  GH_JOB_FIXTURE="$fixture_root/no-writers.json" bash "$prune_script" --apply > /dev/null 2>&1; then
  echo 'Apply without writer timestamps unexpectedly succeeded' >&2
  exit 1
fi
[[ "$(wc -l < "$GH_CALLS" | tr -d ' ')" == 1 ]]
# Each current cache writer alone decides the writer-start boundary: the other
# writers are skipped, and a non-writer job that started earlier never counts
# (counting it would mark the old keys as saved and refuse the plan).
consolidated_writers=(
  'Checks: Clippy, Lint and TS' 'Build workspace tests'
  'Build Central Worker test bundles' 'Build production Central Worker WASM'
)
for deciding_writer in "${consolidated_writers[@]}"; do
  jq -n --arg deciding "$deciding_writer" '{createdAt: "2026-10-26T00:00:00Z", jobs: (
    [{name: "Prune superseded main caches", startedAt: "2026-10-27T02:00:00Z", conclusion: null},
     {name: "Variants: Layers, Cycles and TLS", startedAt: "2026-10-26T00:00:00Z", conclusion: "success"},
     {name: "Checks: SQLx", startedAt: "2026-10-26T00:00:00Z", conclusion: "success"},
     {name: "Wire contracts and command authority doctests", startedAt: "2026-10-26T00:00:00Z", conclusion: "success"},
     {name: "Checks: Local E2E", startedAt: "2026-10-26T00:00:00Z", conclusion: "success"},
     {name: "Test Rust workspace (1/4)", startedAt: "2026-10-26T00:00:00Z", conclusion: "success"},
     {name: $deciding, startedAt: "2026-10-27T01:00:00Z", conclusion: "success"}]
    + [$ARGS.positional[] | select(. != $deciding)
       | {name: ., startedAt: "0001-01-01T00:00:00Z", conclusion: "skipped"}])}' \
    --args "${consolidated_writers[@]}" > "$fixture_root/sole-writer.json"
  : > "$GH_CALLS"
  GITHUB_EVENT_NAME=push GITHUB_REF=refs/heads/main GITHUB_REPOSITORY=example/repo \
    GH_JOB_FIXTURE="$fixture_root/sole-writer.json" bash "$prune_script" --apply > /dev/null
  awk '$1 == "cache" && $2 == "delete" {print $3}' "$GH_CALLS" | jq -s -e 'sort == [100,101,102,103,104,105,106]' > /dev/null
  [[ "$(wc -l < "$GH_CALLS" | tr -d ' ')" == 10 ]]
done

# A run whose only started jobs are non-writers has no boundary and deletes nothing.
printf '%s\n' '{"createdAt":"2026-10-26T00:00:00Z","jobs":[
  {"name":"Prune superseded main caches","startedAt":"2026-10-27T02:00:00Z","conclusion":null},
  {"name":"Variants: Layers, Cycles and TLS","startedAt":"2026-10-27T01:00:00Z","conclusion":"success"},
  {"name":"Checks: Local E2E","startedAt":"2026-10-27T01:00:00Z","conclusion":"success"},
  {"name":"Test Rust workspace (1/4)","startedAt":"2026-10-27T01:00:00Z","conclusion":"success"},
  {"name":"Build workspace tests","startedAt":"0001-01-01T00:00:00Z","conclusion":"skipped"}
]}' > "$fixture_root/non-writers.json"
: > "$GH_CALLS"
if GITHUB_EVENT_NAME=push GITHUB_REF=refs/heads/main GITHUB_REPOSITORY=example/repo \
  GH_JOB_FIXTURE="$fixture_root/non-writers.json" bash "$prune_script" --apply > /dev/null 2>&1; then
  echo 'Apply with only non-writer jobs unexpectedly succeeded' >&2
  exit 1
fi
[[ "$(wc -l < "$GH_CALLS" | tr -d ' ')" == 1 ]]

printf 'Main cache pruning: all checks passed\n'
