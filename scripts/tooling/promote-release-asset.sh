#!/usr/bin/env bash
# Promote a verified candidate GitHub release asset to its final name,
# rechecking server state after transient PATCH/DELETE failures.
set -euo pipefail

: "${RELEASE_API:?RELEASE_API is required}"
: "${UPLOADED_ASSET_ID:?UPLOADED_ASSET_ID is required}"
: "${ASSET_NAME:?ASSET_NAME is required}"
: "${ASSET_SHA256:?ASSET_SHA256 is required}"

EXISTING_ASSET_ID="${EXISTING_ASSET_ID:-}"
PREVIOUS_ASSET_NAME="${PREVIOUS_ASSET_NAME:-}"
RETRY_ATTEMPTS="${RETRY_ATTEMPTS:-3}"
RETRY_DELAY_SECONDS="${RETRY_DELAY_SECONDS:-1}"

if [[ -n "${EXISTING_ASSET_ID}" && -z "${PREVIOUS_ASSET_NAME}" ]]; then
  echo "PREVIOUS_ASSET_NAME is required when EXISTING_ASSET_ID is set" >&2
  exit 2
fi
if ! [[ "${RETRY_ATTEMPTS}" =~ ^[1-9][0-9]*$ ]]; then
  echo "RETRY_ATTEMPTS must be a positive integer" >&2
  exit 2
fi
if ! [[ "${RETRY_DELAY_SECONDS}" =~ ^[0-9]+$ ]]; then
  echo "RETRY_DELAY_SECONDS must be a non-negative integer" >&2
  exit 2
fi

asset_json_matches_expected() {
  local asset_json="$1"
  local expected_name="$2"
  local expected_sha256="${3:-}"
  jq -e \
    --arg expected_name "${expected_name}" \
    --arg expected_sha256 "${expected_sha256}" '
      type == "object"
      and .state == "uploaded"
      and .name == $expected_name
      and (
        $expected_sha256 == ""
        or .digest == ("sha256:" + $expected_sha256)
      )
    ' <<< "${asset_json}" > /dev/null 2>&1
}

asset_json_has_digest_mismatch() {
  local asset_json="$1"
  local expected_sha256="${2:-}"
  [[ -n "${expected_sha256}" ]] || return 1
  jq -e \
    --arg expected_sha256 "${expected_sha256}" '
      type == "object"
      and (.digest | type == "string")
      and .digest != ("sha256:" + $expected_sha256)
    ' <<< "${asset_json}" > /dev/null 2>&1
}

confirm_asset_state() {
  local asset_id="$1"
  local expected_name="$2"
  local expected_sha256="${3:-}"
  local attempt=1
  local asset_json=""

  while (( attempt <= RETRY_ATTEMPTS )); do
    if asset_json="$(gh api "${RELEASE_API}/assets/${asset_id}" 2>/dev/null)"; then
      if asset_json_matches_expected "${asset_json}" "${expected_name}" "${expected_sha256}"; then
        return 0
      fi
      if asset_json_has_digest_mismatch "${asset_json}" "${expected_sha256}"; then
        return 1
      fi
    fi
    if (( attempt < RETRY_ATTEMPTS && RETRY_DELAY_SECONDS > 0 )); then
      sleep "${RETRY_DELAY_SECONDS}"
    fi
    attempt=$((attempt + 1))
  done
  return 1
}

rename_asset_or_confirm() {
  local asset_id="$1"
  local target_name="$2"
  local expected_sha256="${3:-}"
  local patch_output=""

  if patch_output="$(gh api -X PATCH "${RELEASE_API}/assets/${asset_id}" -f name="${target_name}")"; then
    if [[ -z "${expected_sha256}" ]]; then
      if [[ -z "${patch_output}" ]] || asset_json_matches_expected "${patch_output}" "${target_name}" ""; then
        return 0
      fi
      if confirm_asset_state "${asset_id}" "${target_name}" ""; then
        return 0
      fi
      return 1
    fi
    if [[ -n "${patch_output}" ]] && asset_json_matches_expected "${patch_output}" "${target_name}" "${expected_sha256}"; then
      return 0
    fi
    if [[ -n "${patch_output}" ]] && asset_json_has_digest_mismatch "${patch_output}" "${expected_sha256}"; then
      echo "release asset ${asset_id} digest did not match expected sha256:${expected_sha256}" >&2
      return 1
    fi
    if confirm_asset_state "${asset_id}" "${target_name}" "${expected_sha256}"; then
      return 0
    fi
    return 1
  fi

  if confirm_asset_state "${asset_id}" "${target_name}" "${expected_sha256}"; then
    echo "PATCH for release asset ${asset_id} failed transiently, but server already committed name=${target_name}" >&2
    return 0
  fi
  return 1
}

# If a failed promotion already moved UPLOADED_ASSET_ID onto ASSET_NAME (e.g.
# wrong digest or non-uploaded state), vacate ASSET_NAME first so GitHub's
# unique asset-name constraint does not block restoring EXISTING_ASSET_ID and
# no unverified asset stays published under the public name.
vacate_public_name_from_candidate() {
  local rejected_name="${ASSET_NAME}.rejected-${UPLOADED_ASSET_ID}"
  local asset_json=""
  local current_name=""
  local attempt=1

  if asset_json="$(gh api "${RELEASE_API}/assets/${UPLOADED_ASSET_ID}" 2>/dev/null)"; then
    current_name="$(jq -r 'if type == "object" and (.name | type == "string") then .name else "" end' <<< "${asset_json}" 2>/dev/null || true)"
    if [[ -n "${current_name}" && "${current_name}" != "${ASSET_NAME}" ]]; then
      return 0
    fi
  fi

  if gh api -X PATCH "${RELEASE_API}/assets/${UPLOADED_ASSET_ID}" -f name="${rejected_name}" > /dev/null 2>&1; then
    return 0
  fi

  while (( attempt <= RETRY_ATTEMPTS )); do
    if asset_json="$(gh api "${RELEASE_API}/assets/${UPLOADED_ASSET_ID}" 2>/dev/null)"; then
      current_name="$(jq -r 'if type == "object" and (.name | type == "string") then .name else "" end' <<< "${asset_json}" 2>/dev/null || true)"
      if [[ "${current_name}" == "${rejected_name}" ]]; then
        return 0
      fi
    fi
    if (( attempt < RETRY_ATTEMPTS && RETRY_DELAY_SECONDS > 0 )); then
      sleep "${RETRY_DELAY_SECONDS}"
    fi
    attempt=$((attempt + 1))
  done
  return 1
}

is_not_found_error() {
  local output="$1"
  if [[ "${output}" =~ (^|[^0-9A-Za-z_])HTTP(/[0-9.]+)?[[:space:]]+404([^0-9]|$) ]]; then
    return 0
  fi
  if jq -e 'type == "object" and (.status == "404" or .status == 404) and .message == "Not Found"' <<< "${output}" > /dev/null 2>&1; then
    return 0
  fi
  return 1
}

delete_asset_or_confirm() {
  local asset_id="$1"
  local attempt=1
  local inspect_output=""

  if gh api -X DELETE "${RELEASE_API}/assets/${asset_id}" > /dev/null; then
    return 0
  fi

  while (( attempt <= RETRY_ATTEMPTS )); do
    if inspect_output="$(gh api "${RELEASE_API}/assets/${asset_id}" 2>&1)"; then
      :
    elif is_not_found_error "${inspect_output}"; then
      echo "DELETE for release asset ${asset_id} failed transiently, but server already deleted it (404)" >&2
      return 0
    fi
    if (( attempt < RETRY_ATTEMPTS && RETRY_DELAY_SECONDS > 0 )); then
      sleep "${RETRY_DELAY_SECONDS}"
    fi
    attempt=$((attempt + 1))
  done

  echo "unable to delete previous release asset ${asset_id}: ${inspect_output}" >&2
  return 1
}

if [[ -n "${EXISTING_ASSET_ID}" ]]; then
  if ! rename_asset_or_confirm "${EXISTING_ASSET_ID}" "${PREVIOUS_ASSET_NAME}"; then
    echo "unable to move existing release asset ${EXISTING_ASSET_ID} out of the way" >&2
    exit 1
  fi
fi

if ! rename_asset_or_confirm "${UPLOADED_ASSET_ID}" "${ASSET_NAME}" "${ASSET_SHA256}"; then
  if ! vacate_public_name_from_candidate; then
    echo "warning: unable to vacate ${ASSET_NAME} from rejected release asset ${UPLOADED_ASSET_ID}" >&2
  fi
  if [[ -n "${EXISTING_ASSET_ID}" ]]; then
    if ! rename_asset_or_confirm "${EXISTING_ASSET_ID}" "${ASSET_NAME}"; then
      echo "warning: unable to restore previous release asset ${EXISTING_ASSET_ID} to ${ASSET_NAME}" >&2
    fi
  fi
  echo "unable to promote the verified release asset" >&2
  exit 1
fi

if [[ -n "${EXISTING_ASSET_ID}" ]]; then
  delete_asset_or_confirm "${EXISTING_ASSET_ID}"
fi
