#!/usr/bin/env bash
set -euo pipefail

scan_dir="${1:?Usage: build-sqlite-scan-shell.sh <scan-dir>}"
mkdir -p "$scan_dir"
curl --fail --silent --show-error --location --proto '=https' \
  https://www.sqlite.org/2026/sqlite-amalgamation-3510300.zip \
  --output "$scan_dir/sqlite.zip"
echo "acb1e6f5d832484bf6d32b681e858c38add8b2acdfd42ac5df24b8afb46552b4  $scan_dir/sqlite.zip" | sha256sum --check
unzip -q "$scan_dir/sqlite.zip" -d "$scan_dir"
cc -O2 -DSQLITE_ENABLE_STMT_SCANSTATUS -DSQLITE_ENABLE_STAT4 \
  "$scan_dir/sqlite-amalgamation-3510300/shell.c" \
  "$scan_dir/sqlite-amalgamation-3510300/sqlite3.c" \
  -lpthread -ldl -lm -o "$scan_dir/sqlite3"
