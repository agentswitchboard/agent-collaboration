#!/usr/bin/env bash
# Release dispatches serialize per tag, not across tags. Never retire a key
# created since this attempt's macOS job started, even by another tag.
set -euo pipefail

if [[ $# == 2 && $1 == --plan ]]; then
  started_at="$2"
  inventory="$(cat)"
elif [[ $# == 1 && $1 == --apply ]]; then
  if [[ "${GITHUB_EVENT_NAME:-}" != workflow_dispatch || "${GITHUB_REF:-}" != refs/heads/main ]]; then
    echo 'Release cache deletion requires a manual dispatch on main.' >&2
    exit 2
  fi
  : "${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is required}"
  : "${GITHUB_RUN_ID:?GITHUB_RUN_ID is required}"
  : "${GITHUB_RUN_ATTEMPT:?GITHUB_RUN_ATTEMPT is required}"
  started_at="$(gh run view "$GITHUB_RUN_ID" --repo "$GITHUB_REPOSITORY" \
    --attempt "$GITHUB_RUN_ATTEMPT" --json jobs | jq -er '
      [.jobs[] | select(.name == "Apple Silicon release" and .conclusion == "success")]
      | if length == 1 and (.[0].startedAt | type == "string")
        then .[0].startedAt else error("Missing successful release writer") end')"
  inventory="$(gh cache list --repo "$GITHUB_REPOSITORY" --ref refs/heads/main \
    --limit 1000 --json id,key,ref,createdAt,sizeInBytes)"
else
  echo 'Usage: prune-release-caches.sh --plan <started-at> | --apply' >&2
  exit 2
fi

# Validate the whole snapshot before emitting any IDs. A hit creates no entry.
# On a hit only a sole active key can supersede older legacy entries.
plan="$(printf '%s\n' "$inventory" | jq -es --arg since "$started_at" '
  def timestamp:
    (capture("^(?<whole>[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2})(?:\\.(?<fraction>[0-9]{1,9}))?Z\\z")
      // error("Invalid UTC timestamp"))
    | if (.whole + "Z" | fromdateiso8601 | todateiso8601) != (.whole + "Z")
      then error("Invalid UTC date") else . end
    | .whole + "." + (((.fraction // "") + "000000000")[0:9]) + "Z";
  ($since | timestamp) as $started
  | if length != 1 or (.[0] | type != "array" or length >= 1000)
    then error("Expected one complete cache inventory below 1000 entries") else .[0] end
  | if all(.[]; (.id | type == "number" and . > 0 and . <= 9007199254740991 and floor == .)
      and (.key | type == "string") and (.ref | type == "string"))
      and ([.[].id] | unique | length) == length then .
    else error("Invalid or duplicate cache identity") end
  | map(select(.ref == "refs/heads/main" and
      (.key | test("^v[01]-rust-release-[A-Za-z0-9-]+-Darwin-arm64-[0-9a-f]{8}-[0-9a-f]{8}\\z")))
      | . + {created: (.createdAt | timestamp)}) as $entries
  | ($entries | map(select(.key | startswith("v1-")))) as $active
  | ($active | map(select(.created >= $started))) as $recent
  | (if ($recent | length) > 0 then $recent else $active end) as $candidates
  | if ($candidates | map(.key) | unique | length) != 1 then
      [{keepKey: null, reason: "No unambiguous active release key", delete: []}]
    else
      ($candidates | max_by(.created)) as $keep
      | [{keepKey: $keep.key, delete: [$entries[]
          | select(.key != $keep.key and .created < $started and .created < $keep.created)
          | {id, key, sizeInBytes}]}]
    end')"
printf '%s\n' "$plan"
if [[ "$1" == --apply ]]; then
  while IFS= read -r cache_id; do
    gh cache delete "$cache_id" --repo "$GITHUB_REPOSITORY"
  done < <(jq -r '.[].delete[].id' <<< "$plan")
fi
