# Column map: production central (O) → main (N)

- O = `2636806a5` (production central), library LO = agent-fleet-sync `b9da4b5`.
- N = `b2a0d2280` (main), library LN = `0b27429`.
- Paths are under `crates/collaboration-central-core/` unless prefixed. `O:` and `N:` anchors are `git show <commit>:<path>` line numbers. `LO:` and `LN:` are paths in `~/.cargo/git/checkouts/agent-fleet-sync-cc91c80fb7295419/<rev>/`.
- Design: `codex-router.design-central-storage-reset/docs/specs/2026-11-09-d1-in-place-migration/` (PD1–PD7), with the Lead's PD3/PD1/PD5/PD6 update of 2026-11-09 (01a1c065).
- Status: Phase 0, read-only. Sections 3 and 4 were drafted by two research helpers. I spot-checked them; the anchors are theirs, and the open questions at the end are mine.

**Legend:** **copy** = byte-exact; **transform** = derived, and the rule is stated; **new** = no O source, and the value is stated; **drop** = not carried.

---

## 1. Machine enrollment (PD3): O LeaseRegistryObject → N Fleet object

O `registry_migrations/0001_machine_enrollments.sql:1–12` → N `registry_migrations/0001_machine_enrollments.sql:1–14`. The N row must pass `StoredMachine::decode` (N `src/machine_enrollment_record.rs:30–86`), and `service_for_stored_peer` (`:117–126`).

| N column | Source | Rule | O | N |
|---|---|---|---|---|
| machine_id (PK) | peer_id | **copy**. STOP if it isn't a canonical UUIDv7: `PeerId::try_from` (N `machine_enrollment_record.rs:37–38`; LN `fleet-sync-protocol/src/replication_ids.rs:60–73` requires canonical v7, same as LO `:60–70`) | 0001:2 | 0001:2 |
| service_id (UNIQUE) | service_id | **copy**; must parse as `ServiceId` (`:39–40`) | :3 | :3 |
| machine_label | machine_label | **copy**; `MachineLabel` must round-trip unchanged (`:41–46`), otherwise STOP | :4 | :4 |
| access_client_id (UNIQUE) | access_client_id | **copy**, byte-exact (`AccessClientId::new`, `:47–49`) | :5 | :5 |
| credential_hash (UNIQUE) | credential_hash | **copy**, byte-exact; `valid_hash`: non-empty, no surrounding whitespace, no control characters (`:50–53`, `:88–90`) | :6 | :6 |
| state | state | **copy**; only `enrolled` or `revoked`, anything else STOPs (`:54–58`) | :7 | :7 |
| expires_at | expires_at | **copy**; O wrote `DateTime::to_rfc3339()` (O `src/machine_enrollment.rs:342,369,382`), and N parses it as `DateTime<Utc>` (`:59–61`) | :8 | :8 |
| last_seen_at | last_seen | **copy** when it is millisecond-exact RFC 3339, which both O (O `machine_enrollment.rs:574–579`) and N (`:92–105`) require; otherwise STOP | :9 | :9 |
| last_revocation_operation_id | last_revocation_operation | **copy**; must be a canonical UUIDv7 `OperationId` (LN `runtime-primitives/src/call_identity.rs:59–71`, unchanged from LO), otherwise STOP. Never rewritten. | :10 | :10 |
| last_enrollment_operation_id | last_enrollment_operation | **copy**, with the same v7 rule; STOP otherwise | :11 | :11 |
| created_at | — | **new**: one recorded migration-run time for the whole run, `to_rfc3339()` text, the same shape N writes (N `src/fleet_storage_fixture.rs:108–110` shows `+00:00` form) | — | :12 |
| updated_at | — | **new**: the same run time | — | :13 |

The holder check (R7): every lease grant's holder PeerId must have a row here. Otherwise STOP and name the machine.

## 2. Lease incarnation (PD3)

| O | N | Rule |
|---|---|---|
| `registry_lease_incarnation(row_id TEXT PK, name UNIQUE, incarnation TEXT)`, `name='registry'` (O `registry_migrations/0002_lease_incarnation.sql:1–5`; O `sql/read_registry_incarnation.sql:1`, `sql/store_registry_incarnation.sql:1`), in the Registry object | `lease_incarnation(row_id TEXT PK, name UNIQUE, incarnation INTEGER, created_at TEXT, updated_at TEXT)`, `name='fleet'` (N `registry_migrations/0002_lease_incarnation.sql:1–7`; N `sql/read_registry_incarnation.sql:1`, `sql/store_registry_incarnation.sql:1`), in the Fleet object | **transform**: one row. row_id = a new UUIDv7 (N checks it: `checked_row_id`, N `src/fleet_lease_projection_step.rs:144`). name = `'fleet'`. incarnation = **max**(O Registry `registry_lease_incarnation.incarnation`, O Fleet `lease_incarnation_fence.incarnation`), as canonical decimal (N rejects non-canonical text and values over i64: `:146–158`). created_at and updated_at = the run time, RFC 3339. |
| `lease_incarnation_fence(fence_id, name, incarnation)`, `name='registry'`, in the Fleet object (O `core_migrations/0005_claim_lease_projection.sql:3`; O `sql/fleet/{read,store,insert}_lease_incarnation.sql`; bumped as max(previous, at_least)+1 at O `src/fleet_lease_step.rs:43–58`) | (no N table; see §3) | **drop** after its value is folded into the max above |

Why the max: N bumps `lease_incarnation` by +1 on every lease change (N `fleet_lease_projection_step.rs:136–164`), and the projection orders (epoch, incarnation, change) (O/N `src/lease_projection.rs:10–15`). Carrying the highest value either O object published keeps every Router's retained projection at or below central's. **To confirm in review** (open question Q2): O published the Fleet fence's value to Routers. The Registry's value was the Registry's own copy.

## 3. Registry bookkeeping with no N home (drop)

| O table | O anchor | N | Rule |
|---|---|---|---|
| registry_lease_acknowledgements(row_id, project_id UNIQUE, version) | O `registry_migrations/0003_lease_acknowledgements.sql:1–5`; `sql/{read,store}_registry_lease_ack.sql` | none (cross-object Registry→Fleet publication acks; N has one store) | **drop** |
| registry_notice_marks(database_id PK, mark) | O `registry_migrations/0004_notice_marks.sql:1–4`; `sql/{read,store}_registry_notice_mark.sql` | none | **drop** (notices aren't carried: U8/R13) |

## 4. Library lease tables (PD3): LO → LN, Registry object → Fleet object

→ **See `column-map-lease.md`** (helper draft). I spot-checked two of its claims myself:
- LO→LN 0001–0004 are byte-identical (`cmp`).
- LN `0005_typed_registry_core.sql` renames each legacy table, `INSERT … SELECT`s it typed, then drops the legacy table (lines 2, 18–19, 20, 30–31, 32, 39–40). That is a backfill in place.

**Rule (resolves Q1):** the Worker copies the old Registry's library lease tables **byte-exact, at LO's shape**, into the Fleet object. It then writes `fleet-sync-lease` set records for versions **1–4 only**, with checksums equal to `LEASE_MIGRATOR`'s (identical LO→LN). Main's own bootstrap then:
- runs `fleet_sync_lease::validate_legacy_rows` (N `src/object_bootstrap.rs:524–545`);
- applies 0005/0006.

So the JSON→typed transform is the library's tested migration, not Worker code. No new lease number, and floors and history are copied as they are.

**Carry:** `_fleet_sync_databases`, `_fleet_sync_leases`, `_fleet_sync_epoch_floor`, `_fleet_sync_epoch_history`.

**In-flight, may be dropped:**
- the renewal and lifecycle attempt tables;
- the transfer group, as a unit, since main's validator rejects a transfer without its admission;
- takeover previews;
- schema support.

Inventory STOPs instead of dropping when an open transfer or retirement exists for a held project, because R1 must name the real holder.

**Check before migrate:** 0005 uses `unixepoch('subsec')` (line 39), which needs SQLite ≥ 3.42. Confirm workerd's SQLite runs it, on staging (S1).

## 5. Fleet graph tables (PD4): O Fleet → N Fleet

→ **See `column-map-fleet.md`** (helper draft, spot-checked).

## 6. Migration records (PD1/PD5): every object

### 6a. What O stored

`central_schema_migrations(row_id TEXT PK, corpus TEXT, version TEXT, checksum TEXT, UNIQUE(corpus,version))` (O `core_migrations/0000_migration_history.sql:1–7`):
- version is canonical decimal text (O `src/object_bootstrap.rs:388–394`);
- checksum is `serde_json::to_string(&migration.checksum[..])`, a JSON array of byte values such as `"[12,250,...]"` (O `object_bootstrap.rs:479–481`), written at `:439–445`.

`central_schema_migration_failures(row_id, corpus UNIQUE, version TEXT, reason, at TEXT)` (O `core_migrations/0009_migration_failures.sql:1–8`).

The set names are identical at O and N:
- `fleet-sync-lease`, `fleet-sync-receiver`, `fleet-sync-session`, `fleet-sync-delivery`, `central-fleet` (O `object_bootstrap.rs:33–41`; N `:86–94`);
- `central-registry`, `central-session` (N `:298–318`);
- `central-copy-summary` (failure records only; N `src/copy_receiver_rules.rs:112–113`).

### 6b. Target: one sqlx-standard table per set (PD1)

Columns are exactly sqlx's: `version BIGINT PK, description TEXT NOT NULL, installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP, success BOOLEAN NOT NULL, checksum BLOB NOT NULL, execution_time BIGINT NOT NULL`, with a per-set table name (sqlx 0.9 `migrator.rs:111–120`). Table naming is PD1's call. **Proposal:** `_sqlx_migrations_<set with - → _>`, e.g. `_sqlx_migrations_central_fleet`.

Records are **exactly main's versions and checksums** (Lead, 01a1c065):
- `description` is the set's Migration description. N's central sets are at `object_bootstrap.rs:330–450`; the library sets come from `LEASE_MIGRATOR`, `RECEIVER_MIGRATOR`, `SESSION_MIGRATOR` and `DELIVERY_MIGRATOR`.
- `checksum` is the Migration's checksum bytes (N `object_bootstrap.rs:603–605`).
- `success` = 1.
- `installed_on` = the migration run time, in the text form SQLite's `CURRENT_TIMESTAMP` gives (`YYYY-MM-DD HH:MM:SS`), which is what sqlx's column default writes (sqlx-sqlite-0.9.0 `src/migrate.rs:93–100`).
- `execution_time` = 0. This records "not measured", not a recovered timing; old rows hold neither value (Advisor report §Fix 1).

| Object | Set | Records written | Source |
|---|---|---|---|
| ProjectCopy (each) | fleet-sync-receiver | versions 1–3 | **transform** from O rows: decode the JSON byte array to raw bytes and **check they equal** `RECEIVER_MIGRATOR`'s checksum for that version (receiver 0001–0003 byte-identical LO→LN per the Advisor's blob compare). Unequal, missing or unknown version → STOP and name the object. |
| ProjectCopy | central-copy-summary | none | Its applied record is the library's `_fleet_sync_hook_migrations` (LO/LN receiver `0002_replicated_schema.sql:3`), **not touched**. |
| Fleet | central-fleet | versions 1–10, N's descriptions and checksums | **new**: O's central-fleet rows have O's (rewritten) checksums, so they are not copied. They're written only after the Worker has transformed the tables to N's shape (§5); N refuses changed checksums (N `object_bootstrap.rs:496–505`). |
| Fleet | central-registry | versions 1, 2 only | **new**. O's registry 0003/0004 records are **not** written (Lead 01a1c065). |
| Fleet | fleet-sync-lease | LN's versions, per §4 | **new** (LN checksums; 0001–0004 equal LO's). |
| Fleet | fleet-sync-session, central-session, fleet-sync-delivery | none | Their tables don't exist in O's Fleet object. N's bootstrap creates them empty on first open (mail and notices aren't carried: R13). |
| Retired Registry, Connection, Mailbox | — | none | Read only; deleted by PD7 step 5. |

O `central_schema_migration_failures` → **drop** rows. At the cutover it must hold no row for a carried set; any row → STOP and name the object. (Whether the table itself stays is an open PD1 question; the design keeps it.)

### 6c. Untouched by the Worker (library-owned, migrated by N itself)

These are the journal tables: `_fleet_sync_schema`, `_fleet_sync_operations` and `_fleet_sync_steps`. N's `migrate_store` upgrades journal v1→v2 before bootstrap (Advisor §Other changed bookkeeping; LN `durable-steps/src/durable_object_store.rs:42–69`). The Worker leaves them alone, but see Q3.

---

## Open questions (mine, for the reviews)

1. **Where the lease rows' schema version comes from.** Should the lease tables be written at LN's final shape with records 1–6, or at LO's shape with records 1–4, letting N apply 0005/0006 (which backfill in place)? The second keeps the transform in the library's own tested migrations. It depends on §4's finding that 0005/0006 backfill existing rows. Recommendation: LO shape + 1–4, if the backfill holds.
2. **Which incarnation Routers saw.** The incarnation max (§2) needs a check of which O value reached Routers' retained projections.
3. **Open journal operations.** The Fleet object's journal may hold open operations under O's task names. N would try to resume them. Inventory must list open operations per object, and the run STOPs (or drains on old central first) if any exist.
4. **O's Fleet `central_schema_migrations` row for 0010** (admin imports) exists only if O ran it. Inventory reports the exact applied set per object; anything other than O's full set → STOP.
