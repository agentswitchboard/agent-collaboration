# fleet-sync-lease column map, LO (b9da4b5) to LN (0b27429)

Paths: `M` = `crates/fleet-sync-lease/migrations/`; `S` = `crates/fleet-sync-lease/src/`.
LO checkout = `~/.cargo/git/checkouts/agent-fleet-sync-cc91c80fb7295419/b9da4b5`, LN = `.../0b27429`.
Line numbers are from `cat -n`; for 0001-0004 they are identical at both revisions (see section 0).
Neither revision has any FOREIGN KEY. The only CHECKs are `replayed IN (0,1)` (LN 0006:20, 0006:113).

## 0. Verified facts

- 0001-0004 are byte-identical. `diff -q` of each pair printed nothing, and the sha1s match:
  0001 `ecbbf683...`, 0002 `d9a8baed...`, 0003 `8211021a...`, 0004 `5a245081...`.
  LO has only these four files in `M`; LN adds 0005 (91 lines) and 0006 (128 lines).
- 0005/0006 backfill in place; they do not assume empty tables. Every typed table is made by
  `ALTER TABLE x RENAME TO x_legacy`, then `CREATE TABLE x`, then `INSERT INTO x ... SELECT ... FROM x_legacy`,
  then `DROP TABLE x_legacy` (0005:2-91, 0006:3-5, 0006:28-29, 0006:30-53, 0006:54-89, 0006:91-127).
  A copy at LO shape plus the LO ledger rows is therefore upgraded by LN's own migrations.
- LN's runner validates the legacy JSON before the typed DDL.
  - `S/lease_migration.rs:57-62` runs versions up to 4, then `validate_legacy_rows`, then the remainder.
  - `S/legacy_registry_rows.rs:67-295` is the validator. It decodes every legacy row with the current domain types,
    and `validate_grant` checks that a database row and its lease row agree (lines 118-122).
  - Hard failures that would abort the migration:
    - a `_fleet_sync_transfers` row with no matching `_fleet_sync_transfer_admissions` row (error "admission", lines 255-257);
    - the `database`/`attempt`/`token`/`peer` key column differing from the id inside `record` (several places);
    - `expires_at < last_renewed_at` (line 112);
    - epoch history that fails `decode_history` (lines 143-146);
    - a floor row that does not parse as a decimal epoch (lines 125-134).
  - Central's own runner calls it before versions 5 and 6 of corpus `fleet-sync-lease`
    (`crates/collaboration-central-core/src/object_bootstrap.rs:547-549`, in the codex-router worktree).
- The guards `CASE WHEN database=json_extract(record,'$.database') THEN database END` (0005:18, 0005:54, 0005:68)
  yield NULL into a NOT NULL PK on a key/record mismatch. The migration aborts instead of normalizing.
- `S/registry_records.rs` lines 1-170 are identical at LO and LN (diff empty). They hold `DatabaseRecord`,
  `DatabaseLifecycle`, `RegistryLease`, `EpochHistory`, `RenewalAttempt`, `TransferIntent` and `TransferRecord`.
  So the JSON shapes that 0005/0006 read are the shapes LO wrote.
- Migration ledger (applied-migration record):
  - Both revisions' library runner `fleet-sync-service/src/registry_host.rs` uses the sqlx `Migrator`
    with history table `_fleet_sync_registry_migrations`.
    - LO `registry_host.rs:23-27`: `Migrator::with_migrations(LEASE_MIGRATOR...)` then `dangerous_set_table_name("_fleet_sync_registry_migrations")`.
    - LN `registry_host.rs:22`: `LEASE_MIGRATOR.with_history_table("_fleet_sync_registry_migrations")`.
  - The sqlx ledger shape is identical at both revisions (`crates/sqlx-turso-core/src/migrate.rs`, files identical by diff, lines 56-63):
    `version BIGINT PRIMARY KEY, description TEXT NOT NULL, installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    success BOOLEAN NOT NULL, checksum BLOB NOT NULL, execution_time BIGINT NOT NULL`.
  - The default table name is `_sqlx_migrations` (used by other corpora in tests, e.g. LO `fleet-sync-writer/tests/database_migrations.rs:136`).
  - UNKNOWN: which of these production central at LO actually used for the lease corpus. I did not inspect production's deployed code.
  - Central's own runner (codex-router worktree, not the library) uses a different ledger:
    `crates/collaboration-central-core/core_migrations/0000_migration_history.sql:1-13`, table `central_schema_migrations`.
    Columns: `row_id TEXT PK` (UUIDv7), `corpus TEXT`, `version INTEGER`, `description TEXT`, `installed_on INTEGER`,
    `success INTEGER CHECK(0,1)`, `checksum BLOB`, `execution_time INTEGER`, `created_at`, `updated_at`, `UNIQUE(corpus,version)`.
    The lease corpus name is `"fleet-sync-lease"` (`object_bootstrap.rs:4`).
    `apply_corpus` (`object_bootstrap.rs:474-`) compares each saved checksum with the corpus migration
    (`object_bootstrap.rs:518-527`). It raises "applied migration is absent from the corpus" and "migration checksum changed".
    Its rows are written by `insert_migration_history` (`object_bootstrap.rs:577-`).
    So a one-time copy must write `central_schema_migrations` rows for corpus `fleet-sync-lease`, versions 1-4 (if the new Fleet object
    should run 5-6 itself) or 1-6 (if the copy is already at LN shape). Checksums must equal the sqlx `checksum` of the shipped migration.
    Rows copied from `_fleet_sync_registry_migrations` will not satisfy it as-is: that table has no `corpus`, `row_id`, `created_at` or `updated_at`.
  - `central_schema_migrations` is also read by `read_migration_history` (generated_bootstrap.rs). Not read further.

## 1. _fleet_sync_databases (lifecycle, import provenance, registry revision counter)

LO: 0001:1-4. LN: 0005:3-17 (rebuild), 0005:18 (backfill).
LO columns: `database TEXT NOT NULL PRIMARY KEY`, `record TEXT NOT NULL` (JSON `DatabaseRecord`: database, lifecycle, revision{epoch,change}, changed_at).
LN columns: all columns below; PK `database`; no UNIQUE besides PK; no FK/CHECK.

| LN column | source | transform | LO file:line | LN file:line |
|---|---|---|---|---|
| database TEXT NN PK | LO `database` | as is, but NULL (so NOT NULL error) if it differs from `$.database` in record | 0001:2 | 0005:4, 0005:18 |
| lifecycle_kind TEXT NN | LO `record` | `json_extract(record,'$.lifecycle.state')` (registered/unheld/retiring/retired) | 0001:3 | 0005:5, 0005:18 |
| origin_kind TEXT | LO `record` | `json_extract(record,'$.lifecycle.origin.kind')`; NULL unless state=registered | 0001:3 | 0005:6, 0005:18 |
| origin_epoch TEXT | LO `record` | `NULLIF(record -> '$.lifecycle.origin.value.position.epoch','null')` (`->` keeps the JSON number as exact text) | 0001:3 | 0005:7, 0005:18 |
| origin_sequence TEXT | LO `record` | `NULLIF(record -> '$.lifecycle.origin.value.position.sequence','null')` | 0001:3 | 0005:8, 0005:18 |
| import_digest TEXT | LO `record` | `coalesce(json_extract(record,'$.lifecycle.importedFrom.digest'), json_extract(record,'$.lifecycle.importDigest'))` | 0001:3 | 0005:9, 0005:18 |
| retiring_attempt TEXT | LO `record` | `json_extract(record,'$.lifecycle.attempt')` | 0001:3 | 0005:10, 0005:18 |
| retired_at INTEGER | LO `record` | `json_extract(record,'$.lifecycle.at')` | 0001:3 | 0005:11, 0005:18 |
| revision_epoch TEXT NN | LO `record` | `NULLIF(record -> '$.revision.epoch','null')` | 0001:3 | 0005:12, 0005:18 |
| revision_change TEXT NN | LO `record` | `NULLIF(record -> '$.revision.change','null')` | 0001:3 | 0005:13, 0005:18 |
| changed_at INTEGER NN | LO `record` | `json_extract(record,'$.changed_at')` | 0001:3 | 0005:14, 0005:18 |
| created_at INTEGER NN | new | value is `$.changed_at` (backfill); default `CAST(unixepoch('subsec')*1000 AS INTEGER)` | none | 0005:15, 0005:18 |
| updated_at INTEGER NN | new | value is `$.changed_at`; same default | none | 0005:16, 0005:18 |

Registry revision counter = `revision_epoch` + `revision_change` in this table (LO: `$.revision` inside `record`). There is no separate counter table.
It is advanced by `advance_revision` (LN `S/registry_records.rs:73-96`, same text at LO), which rejects epoch regression (lines 79-84).
Preserved by the copy: yes, needed (the same fields move with the row).

## 2. _fleet_sync_leases (current lease)

LO: 0001:5-8. LN: 0005:21-29 (rebuild), 0005:30 (backfill).
LO columns: `database TEXT NN PK`, `record TEXT NN` (JSON `RegistryLease`: database, holder, epoch, expires_at, last_renewed_at; `S/registry_records.rs:112-118`).

| LN column | source | transform | LO file:line | LN file:line |
|---|---|---|---|---|
| database TEXT NN PK | LO `database` | as is (not cross-checked in SQL; the validator checks it, `legacy_registry_rows.rs:109`) | 0001:6 | 0005:22, 0005:30 |
| holder TEXT NN | LO `record` | `json_extract(record,'$.holder')` (holder peer) | 0001:7 | 0005:23, 0005:30 |
| epoch TEXT NN | LO `record` | `NULLIF(record -> '$.epoch','null')` (the lease number) | 0001:7 | 0005:24, 0005:30 |
| expires_at INTEGER NN | LO `record` | `json_extract(record,'$.expires_at')` | 0001:7 | 0005:25, 0005:30 |
| last_renewed_at INTEGER NN | LO `record` | `json_extract(record,'$.last_renewed_at')` | 0001:7 | 0005:26, 0005:30 |
| created_at INTEGER NN | transformed, from another table | `coalesce((SELECT json_extract(h.record,'$.granted_at') FROM _fleet_sync_epoch_history h WHERE h.database=l.database AND h.epoch=(l.record -> '$.epoch')), json_extract(record,'$.last_renewed_at'))`. This reads LO `_fleet_sync_epoch_history` before it is rebuilt (0005:41 runs later), so order matters. | 0001:7, 0001:19-24 | 0005:27, 0005:30 |
| updated_at INTEGER NN | LO `record` | `json_extract(record,'$.last_renewed_at')` | 0001:7 | 0005:28, 0005:30 |

## 3. _fleet_sync_epoch_floor (epoch floor)

LO: 0001:9-12. LN: 0005:33-38, backfill 0005:39.
LO: `database TEXT NN PK`, `epoch TEXT NN` (decimal text; `S/registry_storage.rs:150-158` reads it as `Epoch`).

| LN column | source | transform | LO file:line | LN file:line |
|---|---|---|---|---|
| database TEXT NN PK | LO `database` | as is | 0001:10 | 0005:34, 0005:39 |
| epoch TEXT NN | LO `epoch` | as is | 0001:11 | 0005:35, 0005:39 |
| created_at INTEGER NN | new | migration time `CAST(unixepoch('subsec')*1000 AS INTEGER)` | none | 0005:36, 0005:39 |
| updated_at INTEGER NN | new | migration time, same expression | none | 0005:37, 0005:39 |

"Never lowered" is enforced in Rust by `save_floor`, which errors `epoch floor regression` if the stored value is greater than the new one (LO `S/registry_storage.rs:159-171`). The floor row must be carried as is.
Writers: registration (`registration_rules.rs:259`), import (`import_rules.rs:185`), holder change (`change_checks.rs:340`), floor repair (`floor_repair.rs:98`). Readers include `change_checks.rs:277-299`.

## 4. _fleet_sync_epoch_history (lease history)

LO: 0001:19-24. LN: 0005:42-53, backfill 0005:54.
LO: `database TEXT NN`, `epoch TEXT NN`, `record TEXT NN` (JSON `EpochHistory`: database, epoch, holder, granted_at, ended_at position or null; `S/registry_records.rs:121-127`), `PRIMARY KEY(database,epoch)`.

| LN column | source | transform | LO file:line | LN file:line |
|---|---|---|---|---|
| id TEXT NN PK | new | generated: DEFAULT `printf('%08x-%04x-7%03x-%04x-%012x', ...)`, a UUIDv7-shaped value from `unixepoch('subsec')` and `random()`. The backfill INSERT omits it, so each row gets a fresh id. | none | 0005:43, 0005:54 |
| database TEXT NN | LO `database` | as is, but NULL if it differs from `$.database` or `epoch` differs from `$.epoch` | 0001:20 | 0005:44, 0005:54 |
| epoch TEXT NN | LO `epoch` | as is | 0001:21 | 0005:45, 0005:54 |
| holder TEXT NN | LO `record` | `json_extract(record,'$.holder')` | 0001:22 | 0005:46, 0005:54 |
| granted_at INTEGER NN | LO `record` | `json_extract(record,'$.granted_at')` | 0001:22 | 0005:47, 0005:54 |
| ended_epoch TEXT | LO `record` | `NULLIF(record -> '$.ended_at.epoch','null')` | 0001:22 | 0005:48, 0005:54 |
| ended_sequence TEXT | LO `record` | `NULLIF(record -> '$.ended_at.sequence','null')` | 0001:22 | 0005:49, 0005:54 |
| created_at INTEGER NN | LO `record` | `json_extract(record,'$.granted_at')` | 0001:22 | 0005:50, 0005:54 |
| updated_at INTEGER NN | LO `record` | `json_extract(record,'$.granted_at')` | 0001:22 | 0005:51, 0005:54 |
| UNIQUE(database,epoch) | replaces the LO composite PK | constraint | 0001:23 | 0005:52 |

History is read by `renew` to tell a stale former holder (`StaleEpoch`) from `NotWriter` (`S/renew_rules.rs:118-128` at LO), and by `holder_change`/`epoch_history.rs`. Carry it.

## 5. _fleet_sync_renewal_attempts (renewal attempts; in-flight/idempotency)

LO: 0001:13-18. LN: 0006:4-27, backfill 0006:28.
LO: `database`, `attempt`, `record` (JSON `RenewalAttempt`: request, holder, answer), `PRIMARY KEY(database,attempt)`.

| LN column | source | transform | LO file:line | LN file:line |
|---|---|---|---|---|
| id TEXT NN PK | new | UUIDv7-shaped DEFAULT (same printf expression) | none | 0006:5 |
| database TEXT NN | LO `database` | as is | 0001:14 | 0006:6, 0006:28 |
| attempt TEXT NN | LO `attempt` | as is | 0001:15 | 0006:7, 0006:28 |
| request_epoch TEXT NN | LO `record` | `NULLIF(record -> '$.request.epoch','null')` | 0001:16 | 0006:8, 0006:28 |
| holder TEXT NN | LO `record` | `json_extract(record,'$.holder')` | 0001:16 | 0006:9, 0006:28 |
| answer_kind TEXT NN | LO `record` | `json_extract(record,'$.answer.kind')` | 0001:16 | 0006:10, 0006:28 |
| recorded_epoch TEXT | LO `record` | `NULLIF(record -> '$.answer.value.recorded.epoch','null')` | 0001:16 | 0006:11, 0006:28 |
| recorded_expires_at INTEGER | LO `record` | `json_extract(record,'$.answer.value.recorded.expiresAt')` | 0001:16 | 0006:12, 0006:28 |
| current_database TEXT | LO `record` | `json_extract(..., '$.answer.value.current.database')` | 0001:16 | 0006:13, 0006:28 |
| current_holder TEXT | LO `record` | `json_extract(..., '$.answer.value.current.holder')` | 0001:16 | 0006:14, 0006:28 |
| current_state TEXT | LO `record` | `json_extract(..., '$.answer.value.current.state')` | 0001:16 | 0006:15, 0006:28 |
| current_epoch TEXT | LO `record` | `NULLIF(record -> '$.answer.value.current.epoch','null')` | 0001:16 | 0006:16, 0006:28 |
| current_remaining_ms TEXT | LO `record` | `NULLIF(record -> '$.answer.value.current.remainingMs','null')` | 0001:16 | 0006:17, 0006:28 |
| current_expires_at INTEGER | LO `record` | `json_extract(..., '$.answer.value.current.expiresAt')` | 0001:16 | 0006:18, 0006:28 |
| transfer_in_progress TEXT | LO `record` | `json_extract(..., '$.answer.value.transferInProgress')` | 0001:16 | 0006:19, 0006:28 |
| replayed INTEGER CHECK(0,1) | LO `record` | `json_extract(..., '$.answer.value.replayed')` | 0001:16 | 0006:20, 0006:28 |
| refusal_kind TEXT | LO `record` | `json_extract(..., '$.answer.value.kind')` | 0001:16 | 0006:21, 0006:28 |
| refusal_current_epoch TEXT | LO `record` | `coalesce(record -> '$.answer.value.value.currentEpoch', NULLIF(record -> '$.answer.value.value.current','null'))` | 0001:16 | 0006:22, 0006:28 |
| refusal_ended_epoch TEXT | LO `record` | `NULLIF(record -> '$.answer.value.value.epochEndedAt.epoch','null')` | 0001:16 | 0006:23, 0006:28 |
| refusal_ended_sequence TEXT | LO `record` | `NULLIF(record -> '$.answer.value.value.epochEndedAt.sequence','null')` | 0001:16 | 0006:24, 0006:28 |
| created_at / updated_at INTEGER NN | new | migration time | none | 0006:25, 0006:28 |
| UNIQUE(database,attempt) | replaces the LO composite PK | constraint | 0001:17 | 0006:26 |

## 6. _fleet_sync_transfers (holder-change attempts)

LO: 0001:25-30 plus `phase`, `phase_history` (0002:1-2) plus `cleanup_failed` (0003:1). Partial unique index `_fleet_sync_one_transfer ON (database) WHERE outcome IS NULL` (0001:31).
LO columns: `attempt TEXT NN PK`, `database TEXT NN`, `intent TEXT NN`, `outcome TEXT`, `phase TEXT`, `phase_history TEXT`, `cleanup_failed TEXT`.
LN: 0006:55-86, backfill 0006:87; index recreated 0006:90 as `WHERE outcome_kind IS NULL`. The legacy table's old index disappears when the legacy table is dropped (0006:89).

| LN column | source | transform | LO file:line | LN file:line |
|---|---|---|---|---|
| attempt TEXT NN PK | LO `attempt` | as is | 0001:26 | 0006:56, 0006:87 |
| database TEXT NN | LO `database` | as is | 0001:27 | 0006:57, 0006:87 |
| new_epoch TEXT | LO `intent` | `NULLIF(intent,'null')` (intent holds the reserved epoch as JSON text) | 0001:28 | 0006:58, 0006:87 |
| outcome_kind TEXT | LO `outcome` | `json_extract(outcome,'$.kind')` | 0001:29 | 0006:59, 0006:87 |
| cancelled_by TEXT | LO `outcome` | `$.value.by` | 0001:29 | 0006:60 |
| granted_epoch TEXT | LO `outcome` | `NULLIF(outcome -> '$.value.epoch','null')` | 0001:29 | 0006:61 |
| granted_start_epoch / granted_start_sequence TEXT | LO `outcome` | `NULLIF(outcome -> '$.value.start.epoch'/'.sequence','null')` | 0001:29 | 0006:62-63 |
| granted_expires_at INTEGER | LO `outcome` | `$.value.expiresAt` | 0001:29 | 0006:64 |
| pending_transfer TEXT | LO `outcome` | `$.value.transfer` | 0001:29 | 0006:65 |
| failure_reason TEXT | LO `outcome` | `$.value.reason` | 0001:29 | 0006:66 |
| refusal_kind TEXT | LO `outcome` | `$.value.kind` | 0001:29 | 0006:67 |
| refusal_last_renewed_at, refusal_last_seen INTEGER | LO `outcome` | `$.value.value.lastRenewedAt`, `.lastSeen` | 0001:29 | 0006:68-69 |
| refusal_gate_code, refusal_gate_detail TEXT | LO `outcome` | `$.value.value.reason.code`, `.detail` | 0001:29 | 0006:70-71 |
| refusal_transfer TEXT | LO `outcome` | `$.value.value.transfer` | 0001:29 | 0006:72 |
| refusal_migration_state TEXT | LO `outcome` | `$.value.value.state` | 0001:29 | 0006:73 |
| refusal_store_fingerprint TEXT | LO `outcome` | `$.value.value.store.fingerprint` | 0001:29 | 0006:74 |
| refusal_holder TEXT | LO `outcome` | `$.value.value.holder` | 0001:29 | 0006:75 |
| refusal_superseded_by TEXT | LO `outcome` | `$.value.value.by` | 0001:29 | 0006:76 |
| refusal_migration, refusal_store_version, refusal_supported_version TEXT | LO `outcome` | `NULLIF(outcome -> '$.value.value.migration' / '.store.version' / '.supported','null')` | 0001:29 | 0006:77-79 |
| phase_kind TEXT NN | LO `phase` | `json_extract(phase,'$.phase')` (LO `phase` is nullable; NULL here fails NOT NULL) | 0002:1 | 0006:80, 0006:87 |
| phase_final_epoch / phase_final_sequence TEXT | LO `phase` | `NULLIF(phase -> '$.finalPosition.epoch'/'.sequence','null')` | 0002:1 | 0006:81-82 |
| cleanup_failure_reason TEXT | LO `cleanup_failed` | `json_extract(cleanup_failed,'$.reason')` | 0003:1 | 0006:83 |
| cleanup_failed_at INTEGER | LO `cleanup_failed` | `json_extract(cleanup_failed,'$.at')` | 0003:1 | 0006:84 |
| created_at INTEGER NN | LO `phase_history` | `coalesce(json_extract(phase_history,'$[0].enteredAt'), migration time)` | 0002:2 | 0006:85, 0006:87 |
| updated_at INTEGER NN | LO `cleanup_failed`, `phase_history` | `max(coalesce(cleanup_failed.at, first enteredAt, now), coalesce(last enteredAt, first enteredAt, now))` | 0002:2, 0003:1 | 0006:85, 0006:87 |

Note: LN `_fleet_sync_transfers` has no `intent`, `outcome`, `phase`, `phase_history` or `cleanup_failed` column; their contents are spread over the columns above and the two tables below.

## 7. _fleet_sync_transfer_phase_history (new table in LN)

LO: none. LN: 0006:2, backfill 0006:88.

| LN column | source | transform | LO file:line | LN file:line |
|---|---|---|---|---|
| id TEXT NN PK | new | UUIDv7-shaped DEFAULT | none | 0006:2 |
| attempt TEXT NN | LO `_fleet_sync_transfers.attempt` | as is | 0001:26 | 0006:2, 0006:88 |
| position INTEGER NN | LO `phase_history` | `json_each(t.phase_history)` key (array index) | 0002:2 | 0006:2, 0006:88 |
| phase_kind TEXT NN | LO `phase_history` | `json_extract(j.value,'$.phase.phase')` | 0002:2 | 0006:2, 0006:88 |
| final_epoch / final_sequence TEXT | LO `phase_history` | `NULLIF(j.value -> '$.phase.finalPosition.epoch'/'.sequence','null')` | 0002:2 | 0006:2, 0006:88 |
| entered_at INTEGER NN | LO `phase_history` | `$.enteredAt` | 0002:2 | 0006:2, 0006:88 |
| created_at, updated_at INTEGER NN | LO `phase_history` | `$.enteredAt` | 0002:2 | 0006:2, 0006:88 |
| UNIQUE(attempt,position) | new | constraint | none | 0006:2 |

## 8. _fleet_sync_transfer_admissions (admitted transfer requests)

LO: 0002:3-10 plus `target_schema TEXT NOT NULL DEFAULT 'null'` (0004:5). LO columns: `attempt TEXT NN PK`, `operation TEXT NN UNIQUE`, `request TEXT NN`, `requested_by TEXT NN`, `admitted_at TEXT NN`, `follow_up TEXT`, `target_schema`.
LN: 0006:31-51, backfill 0006:52.

| LN column | source | transform | LO file:line | LN file:line |
|---|---|---|---|---|
| attempt TEXT NN PK | LO `attempt` | as is | 0002:4 | 0006:32, 0006:52 |
| operation TEXT NN UNIQUE | LO `operation` | `json_extract(operation,'$')` (strips JSON quoting) | 0002:5 | 0006:33, 0006:52 |
| request_kind TEXT NN | LO `request` | `json_extract(request,'$.kind')` | 0002:6 | 0006:34, 0006:52 |
| database TEXT NN | LO `request` | `$.value.database` | 0002:6 | 0006:35, 0006:52 |
| from_epoch TEXT | LO `request` | `NULLIF(request -> '$.value.fromEpoch','null')` | 0002:6 | 0006:36 |
| to_peer, claimant, reason TEXT | LO `request` | `$.value.to`, `$.value.claimant`, `$.value.reason` | 0002:6 | 0006:37-39 |
| preview_token, preview_holder TEXT | LO `request` | `$.value.preview.token`, `.holder` | 0002:6 | 0006:40-41 |
| preview_fence, preview_acked_epoch, preview_acked_sequence TEXT | LO `request` | `NULLIF(request -> '$.value.preview.fence' / '.acked.epoch' / '.acked.sequence','null')` | 0002:6 | 0006:42-44 |
| preview_last_seen INTEGER | LO `request` | `$.value.preview.lastSeen` | 0002:6 | 0006:45 |
| requested_by TEXT NN | LO `requested_by` | `json_extract(requested_by,'$')` | 0002:7 | 0006:46, 0006:52 |
| admitted_at INTEGER NN | LO `admitted_at` (TEXT) | `json_extract(admitted_at,'$')` | 0002:8 | 0006:47, 0006:52 |
| target_schema_max_version TEXT | LO `target_schema` | `NULLIF(target_schema -> '$.maxVersion','null')` | 0004:5 | 0006:48, 0006:52 |
| follow_up TEXT | LO `follow_up` | `json_extract(follow_up,'$')` | 0002:9 | 0006:49, 0006:52 |
| created_at, updated_at INTEGER NN | LO `admitted_at` | `json_extract(admitted_at,'$')` | 0002:8 | 0006:50, 0006:52 |

## 9. _fleet_sync_lifecycle_attempts (registration/import/retire attempts)

LO: 0001:37-42; partial unique index `_fleet_sync_one_lifecycle_attempt ON (database) WHERE outcome IS NULL` (0001:43).
LO columns: `attempt TEXT NN PK`, `database TEXT NN`, `intent TEXT NN` (JSON `LifecycleIntent`), `outcome TEXT` (JSON).
LN: 0006:92-125, backfill 0006:126; index recreated 0006:128 as `WHERE outcome_kind IS NULL`.

| LN column | source | transform | LO file:line | LN file:line |
|---|---|---|---|---|
| attempt TEXT NN PK | LO `attempt` | as is | 0001:38 | 0006:93, 0006:126 |
| database TEXT NN | LO `database` | as is | 0001:39 | 0006:94, 0006:126 |
| intent_kind TEXT NN | LO `intent` | `$.kind` | 0001:40 | 0006:95, 0006:126 |
| writer TEXT | LO `intent` | `$.request.writer` | 0001:40 | 0006:96 |
| origin_kind TEXT | LO `intent` | `$.request.origin.kind` | 0001:40 | 0006:97 |
| import_digest TEXT | LO `intent` | `$.request.digest` | 0001:40 | 0006:98 |
| origin_epoch, origin_sequence TEXT | LO `intent` | `NULLIF(intent -> '$.request.origin.value.position.epoch'/'.sequence','null')` | 0001:40 | 0006:99-100 |
| expect_fence, expect_acked_epoch, expect_acked_sequence TEXT | LO `intent` | `NULLIF(intent -> '$.request.expectFence' / '.expectAcked.epoch' / '.expectAcked.sequence','null')` | 0001:40 | 0006:101-103 |
| outcome_kind TEXT | LO `outcome` | `$.kind` | 0001:41 | 0006:104 |
| answer_kind, failure_reason TEXT | LO `outcome` | `$.answer.kind`, `$.answer.reason` | 0001:41 | 0006:105-106 |
| lease_database, lease_holder, lease_state TEXT | LO `outcome` | `$.answer.value.lease.database/holder/state` | 0001:41 | 0006:107-109 |
| lease_epoch, lease_remaining_ms TEXT | LO `outcome` | `NULLIF(outcome -> '$.answer.value.lease.epoch'/'.remainingMs','null')` | 0001:41 | 0006:110-111 |
| lease_expires_at INTEGER | LO `outcome` | `$.answer.value.lease.expiresAt` | 0001:41 | 0006:112 |
| replayed INTEGER CHECK(0,1) | LO `outcome` | `$.answer.value.replayed` | 0001:41 | 0006:113 |
| refusal_kind TEXT | LO `outcome` | `$.answer.value.kind` | 0001:41 | 0006:114 |
| gate_code, gate_detail TEXT | LO `outcome` | `$.answer.value.value.reason.code/.detail` | 0001:41 | 0006:115-116 |
| existing_digest, offered_digest TEXT | LO `outcome` | `$.answer.value.existing/.offered` | 0001:41 | 0006:117-118 |
| current_epoch TEXT | LO `outcome` | `NULLIF(outcome -> '$.answer.value.value.current','null')` | 0001:41 | 0006:119 |
| retired_at INTEGER | LO `outcome` | `$.answer.value.at` | 0001:41 | 0006:120 |
| mismatch_fence, mismatch_acked_epoch, mismatch_acked_sequence TEXT | LO `outcome` | `NULLIF(outcome -> '$.answer.value.value.fence' / '.acked.epoch' / '.acked.sequence','null')` | 0001:41 | 0006:121-123 |
| created_at, updated_at INTEGER NN | new | migration time | none | 0006:124, 0006:126 |

## 10. _fleet_sync_takeover_previews

LO: 0001:32-36 (`token PK`, `database NN`, `record NN`). LN: 0005:57-67, backfill 0005:68.

| LN column | source | transform | LO file:line | LN file:line |
|---|---|---|---|---|
| token TEXT NN PK | LO `token` | as is; NULL (aborts) if it differs from `$.preview.token` or `database` differs from `$.database` | 0001:33 | 0005:58, 0005:68 |
| database TEXT NN | LO `database` | as is | 0001:34 | 0005:59, 0005:68 |
| fence TEXT NN | LO `record` | `NULLIF(record -> '$.preview.fence','null')` | 0001:35 | 0005:60 |
| acked_epoch, acked_sequence TEXT NN | LO `record` | `NULLIF(record -> '$.preview.acked.epoch'/'.sequence','null')` | 0001:35 | 0005:61-62 |
| holder TEXT NN | LO `record` | `$.preview.holder` | 0001:35 | 0005:63 |
| last_seen INTEGER | LO `record` | `$.preview.lastSeen` | 0001:35 | 0005:64 |
| created_at, updated_at INTEGER NN | new | migration time | none | 0005:65-66, 0005:68 |

## 11. _fleet_sync_transfer_cancels

LO: 0002:11-14 (`attempt PK`, `record NN`). LN: 0005:71-78, backfill 0005:79.

| LN column | source | transform | LO file:line | LN file:line |
|---|---|---|---|---|
| attempt TEXT NN PK | LO `attempt` | as is | 0002:12 | 0005:72, 0005:79 |
| cancelled_by TEXT NN | LO `record` | `$.by` | 0002:13 | 0005:73 |
| reason TEXT NN | LO `record` | `$.reason` | 0002:13 | 0005:74 |
| cancelled_at INTEGER NN | LO `record` | `$.at` | 0002:13 | 0005:75 |
| created_at, updated_at INTEGER NN | LO `record` | `$.at` | 0002:13 | 0005:76-77, 0005:79 |

## 12. _fleet_sync_schema_support

LO: 0004:1-4 (`peer PK`, `record NN`). LN: 0005:82-89, backfill 0005:90.

| LN column | source | transform | LO file:line | LN file:line |
|---|---|---|---|---|
| peer TEXT NN PK | LO `peer` | as is | 0004:2 | 0005:83, 0005:90 |
| session_id TEXT NN | LO `record` | `$.sessionId` | 0004:3 | 0005:84 |
| attach_seq TEXT NN | LO `record` | `NULLIF(record -> '$.attachSeq','null')` | 0004:3 | 0005:85 |
| max_version TEXT NN | LO `record` | `NULLIF(record -> '$.support.maxVersion','null')` | 0004:3 | 0005:86 |
| created_at, updated_at INTEGER NN | new | migration time | none | 0005:87-88, 0005:90 |

## 13. Which tables carry "same holder, same lease number, never lowered"

Must carry (state that defines authority):
- `_fleet_sync_leases`: holder, epoch, expires_at, last_renewed_at (section 2).
- `_fleet_sync_epoch_floor`: the never-lowered floor (section 3). `save_floor` errors on regression (LO `S/registry_storage.rs:159-171`).
  Import and registration refuse to create a database that already has a floor or lease (`import_rules.rs:157-171` LN-equal text at LO; `registration_rules.rs:220-226`).
- `_fleet_sync_databases`: lifecycle, origin and import provenance, and the revision counter (section 1).
  `validate_grant` requires that a database row and its lease row agree on database and epoch, and that Registered has a lease and Unheld has none
  (`S/registry_records.rs:57-71`). Copying a lease without its database row, or vice versa, fails LN's validator.
- `_fleet_sync_epoch_history`: needed so a former holder's renew gets `StaleEpoch` rather than `NotWriter`
  (`S/renew_rules.rs:118-128` at LO) and for epoch continuity checks in `epoch_history.rs`. Treat as must carry. It also supplies `_fleet_sync_leases.created_at` in the 0005 backfill (0005:30).

May be dropped (in-flight or derived work), with caveats:
- `_fleet_sync_renewal_attempts`: only a replay cache. `renew` returns the saved answer for a repeated `(database, attempt)` (`renew_rules.rs:64-84` at LO). Without it, a retried attempt is evaluated fresh against the current lease.
  Dropping loses replay determinism for retries that were already answered; it does not change the lease. Caveat: it is also the "identity has different contents" check (line 65-69).
- `_fleet_sync_lifecycle_attempts`: records of completed registration/import/retire requests used as idempotency. Open ones (outcome NULL) are in flight (`active_lifecycle.sql`; `import_rules.rs:63-95`).
  Dropping completed ones loses replay of the old answer; the database row still decides (`existing_import`). Not verified for registration/retirement; read only `import_rules.rs`.
- `_fleet_sync_transfers` + `_fleet_sync_transfer_admissions` + `_fleet_sync_transfer_cancels` + `_fleet_sync_transfer_phase_history`: holder-change workflow. Open rows are in flight (`active_transfer.sql`; `renew_rules.rs:60-63`).
  If dropped together, the lease is unaffected, but a reserved epoch is gone. The floor row already holds the reserved value (`change_checks.rs:299-340` saves `next` into the floor), so the floor stays and a later transfer simply takes a higher epoch.
  Caveat: LN's validator requires every transfer to have an admission (`legacy_registry_rows.rs:255-257`), so these tables must be copied or dropped as a group, never partially.
  Finished transfers (outcome set) are only history.
- `_fleet_sync_takeover_previews`: short-lived tokens for takeover (`preview_rules.rs`). May be dropped; holders must request a new preview. Not read in detail.
- `_fleet_sync_schema_support`: per-peer reported schema support (`schema_support_rules.rs`). Re-reported by peers on attach, so may be dropped. UNKNOWN: whether any gate reads absence as refusal; I did not read `schema_support_rules.rs` or the transfer gates.

## 14. Open questions

1. Which ledger did production central at LO write for the lease corpus: the library's `_fleet_sync_registry_migrations` (registry_host.rs) or central's `central_schema_migrations`? I could not determine this from the library checkouts. The Fleet object's runner expects `central_schema_migrations` rows (corpus `fleet-sync-lease`, UNIQUE(corpus,version), UUIDv7 `row_id`, checksum equal to the sqlx checksum).
2. Copy at LO shape (and let LN migrations 5-6 run in Fleet) or copy at LN shape? The first needs ledger rows for 1-4 only and relies on the LN backfill plus validator. The second needs 1-6 and carries the generated `id` columns (new ids) and the `created_at`/`updated_at` values itself.
3. `_fleet_sync_epoch_history.id` and the other new `id` columns are generated by the printf default (UUIDv7-shaped, not from a real UUID library). A TypeScript copy at LN shape needs its own UUIDv7 generator.
4. `created_at`/`updated_at` backfills use the migration clock in 7 of the tables (0005:39, 0005:68, 0005:90, 0006:28, 0006:126). Those columns are not reproducible from LO data.
5. Rows that LN's validator would reject (key vs record mismatch, missing admission, `expires_at < last_renewed_at`) must be found in a dry run against a copy of production before the one-time copy.
6. Not read: `epoch_history.rs`, `preview_rules.rs`, `schema_support_rules.rs`, `retirement_rules.rs` internals, and LN's `checked_queries/` SQL, so the in-flight classification for previews, schema support and lifecycle replay is from table shape and `renew_rules.rs`/`import_rules.rs` only.
