# SQLite query cost

For every PR matching the `sqlite-query-cost` row in [VERIFICATION.md](../../../../VERIFICATION.md),
the 🔬 Verifier traces each affected call from its entry point through the
last database read or write. Include unchanged statements whose plan can
change under a new migration. If the change affects no query, identify what
you inspected and explain why the caller's database work cannot change.

## Inspect the query plans

1. Create an isolated store from the production migrations. Use
   `workspace_migrator()`, `central_migrator()`, `kek_ledger_migrator()`
   or the owning local store's schema. For Codex inventory, build a synthetic
   `state_5.sqlite` with the [catalog fixture's table and indexes](../../../../crates/codex-native-integration/src/stored_thread_catalog_test.rs).
2. Run `EXPLAIN QUERY PLAN` for every new or changed statement with its real
   bind shape. Check first and cursor pages separately. Map aliases to tables
   and keep the raw output, including subqueries.
3. Explain each `SCAN`, including `SCAN <alias> USING INDEX`. State what
   bounds the input and show where the bound applies. A first page can walk
   an ordered index up to its limit. A sort or `DISTINCT` before that limit
   can still consume a role's entire history. Check whether `json_each`
   expands a bounded request or runs once for every stored row.

Reject unexplained table or index scans, unindexed JSON walks over stored
rows and unbounded `SELECT` or `DELETE` operations. For a bounded table,
cite the enforced maximum and its source.

## Measure the whole call at two sizes

Keep the requested page size, active targets and expected result size fixed.
Grow each relevant history from 100 to 5,000 rows.

- Add unrelated rows, including rows older than the cursor. Run the first
  page (`after = None`) and a page below the cursor.
- Grow matching rows independently. For `board_inbox.rs`, give the reader a
  project role and a deliverable role. Address posts to both and overlap
  direct recipients. Grow the history of posts by other authors. Check
  exact IDs, order, duplicates and continuation.
- For point lookups exercise a late hit and a miss. For pruning in
  `workspace_request_log.rs`, grow the expired backlog and check which
  rows survive the batch.

Count SQLite VM instructions with `SqliteConnection::lock_handle()` and
`set_progress_handler(1, ...)` around the measured operation, then remove
the handler. For Durable Object SQLite consume the cursor and record
`rowsRead` and `rowsWritten`. Exclude seeding. Sum all queries and pages
the caller issues. An indexed `StoredThreadCatalog::contains_active_thread`
lookup alone cannot catch an `admit_caller()` loop that repeatedly calls
`read_page()`.

Require positive work and `work[5000] < 2 * work[100]` for every point
lookup, unrelated history, matching history by other authors (including
held roles) and bounded prune. Check for O(1) work per point lookup and
O(page size) per active target or prune batch. Report every failure even
if all queries use indexes.

When a joined table supplies the filter that excludes the caller's own
writes, measure that cost separately. Put K consecutive self-authored rows
before the same visible results. Hold other users' rows fixed, vary K, then
hold K fixed and grow unrelated and other-author histories. Record both
counts and plans for each comparison. An O(K) cost qualifies only if the
extra visits are confined to the caller's excluded writes. Disclose the
measurements and bound in both the receipt and PR description and obtain
explicit acceptance from the 🦁 Lead or owner. Otherwise report a failure.
This exception never covers scanning other users' rows or sorting the
entire history of a role.

## Return the receipt

Give the 🔎 Reviewer the pinned SHA, commands and exit codes, exact SQL or
immutable file locations, bind shapes, migration versions and raw plan lines.
For each workload record the results, both counts, metric, ratio, scan
rationale and gaps. Identify any behavior the probe did not reach.

## Nightly reproduction

From the repository root with verification dependencies installed, run

```sh
node verification/tooling/nightly-sqlite-perf-do-cost.ts --rows 50000
```

Use `--json` for the workflow receipt. The runner compares local SQLite
and local workerd using synthetic data. An inbox result of
`pending_migration_0004_workspace_post_addressees` means the indexed inbox
has no measurement on that schema. A prune result of
`pending_pr1_bounded_request_log_prune` means the source still ships the
unbounded delete. Neither pending result counts as measured coverage.
Run the two-size check above on the change's actual caller as well.
