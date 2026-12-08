# Fleet central tables: column map, O (2636806a5) to N (b2a0d2280)

Conventions

- Paths are relative to `crates/collaboration-central-core/`. `O:` = commit 2636806a5, `N:` = commit b2a0d2280. SQL line numbers are from `cat -n` of the plain copies under `/private/tmp/2026-11-central-migration/sql/{O,N}/crates/collaboration-central-core/`.
- `message_board` types (`Workspace`, `Board`, `ProjectDirectoryEntry`, `Adr`, `RecordEnvelope`, `RepositoryRef`, `ArtifactRef`, `RecordTime`, ids) are unchanged between O and N for the files read (`git diff O N` on board_identity, record_time, record_positions, board_metadata, workspace_adrs, authority_roles, project_feed is empty; repository_identity differs only in a path check at `crates/message-board/src/repository_identity.rs:73` and a test module). So O payload JSON shapes below also describe what N's Rust decodes into.
- All of these ids are `uuid_v7_identity!` types (`crates/message-board/src/board_identity.rs:21-83` at O), so every existing id in O rows is already canonical lowercase UUIDv7. A key that is already UUIDv7 stays the key.

## O payload JSON shapes (what the TS migration reads)

O stores `serde_json::to_string(record)` of `message_board::Record` (`O: src/fleet_record_store.rs:101`). `Record` is `#[serde(tag="kind", content="record", rename_all="camelCase")]` (`crates/message-board/src/project_feed.rs:33-38` at O). So the payload is `{"kind":"workspace","record":{...}}`. O's own SQL confirms the paths: `json_extract(?1,'$.record.envelope.id')` (`O: sql/fleet/put_workspace.sql:1`).

Envelope (`project_feed.rs:23-30`): `$.record.envelope.{id, scope{workspace,board,project}, actor, request, position, time}`.

- `actor` (`RecordedActor`, tag `kind`, camelCase, `authority_roles.rs:19-36`):
  - `{"kind":"human","humanId":H}`
  - `{"kind":"session","session":{"endpoint":{"serviceId":S,"endpointId":E},"sessionId":X}}` (`board_identity.rs:202-214`)
  - `{"kind":"router","component":"subscriptionDelivery"|"archiveObservation","installation":I}` (`authority_roles.rs:69-75`)
- `position` (`RecordPlacement`, tag `kind`, content `position`, `record_positions.rs:106-131`): `{"kind":"fleet","position":{"position":<int>,"origin":{"installation":I,"machine":M}}}`. Fleet position is JSON integer `$.record.envelope.position.position.position`; origin is `...position.position.origin.{installation,machine}`.
- `time` (`RecordTime`, tag `kind`, content `value`, `record_time.rs:7-17`): `{"kind":"router","value":"<RFC3339 Z>"}` or `{"kind":"legacyUnknown"}`.
- `request`: `RequestId` string or null.

Rendering differences to be aware of: the O `router_time` COLUMN was written with `DateTime::to_rfc3339()` (`+00:00` suffix) (`O: src/fleet_record_codec.rs:66-68`), while chrono serde in the payload uses the `Z` form. The O `repository_attachments.router_time` came from `json_extract(header,'$.time.value')` so it is the `Z` form (`O: sql/fleet/attach_repository.sql:1`). N's decoder accepts BOTH `to_rfc3339()` and `to_rfc3339_opts(AutoSi, true)` (`N: src/fleet_record_codec.rs:39-44`), so copying the O column as-is is valid in either form. N itself writes `to_rfc3339()` (`N: src/fleet_record_codec.rs:65-67`).

N column storage classes: N reads every Fleet column with a class check (`N: src/fleet_column_codec.rs:6-48`, `src/fleet_row_codec.rs:8-24`). Text columns must be SQLite TEXT, integer columns must be SQLite INTEGER with canonical decimal text. N's writers bind strings and `CAST(?n AS INTEGER)` for integer columns (e.g. `N: sql/fleet/put_workspace.sql:1`). The TS migration must therefore insert real INTEGERs for `fleet_position`, `repository_count`, `repository_file_count`, `created_at`, `updated_at`, `ordinal`, and real TEXT for `revision`, `effects_count`, `copy_epoch`, etc.

Common N columns, defined once (apply to workspaces, boards, project_directory, adrs):

| N column | Source | Transform |
|---|---|---|
| `actor_kind` | O payload `$.record.envelope.actor.kind` | copy (`human`/`session`/`router`; N values `"human"`, `"session"`, `"router"`, `N: src/fleet_column_codec.rs:99-131`) |
| `actor_human_id` | `$.record.envelope.actor.humanId` | copy; NULL unless kind=human |
| `actor_service_id` | session: `$.actor.session.endpoint.serviceId`; router: `$.actor.installation` | copy per kind; NULL for human (`N: fleet_column_codec.rs:107-131`) |
| `actor_endpoint_id` | session: `$.actor.session.endpoint.endpointId` | copy; NULL otherwise |
| `actor_session_id` | session: `$.actor.session.sessionId` | copy; NULL otherwise |
| `actor_router_component` | router: `$.actor.component` | RENAME camelCase to snake_case: `subscriptionDelivery`->`subscription_delivery`, `archiveObservation`->`archive_observation` (`N: fleet_column_codec.rs:124-129`; O camelCase from `authority_roles.rs:72`) |
| `request_id` | `$.record.envelope.request` | copy (nullable) |
| `fleet_position` | `$.record.envelope.position.position.position` | JSON integer to SQLite INTEGER (N binds `position.get().to_string()` then `CAST(.. AS INTEGER)`, e.g. `N: src/fleet_workspace_store.rs:84`, `sql/fleet/put_workspace.sql:1`) |
| `router_time` | O column `router_time` | copy as is (NULL when basis legacy_unknown) |
| `time_basis` | O column `time_basis` | copy (`router`/`legacy_unknown`, same strings: `O: fleet_record_codec.rs:70-76`, `N: fleet_record_codec.rs:69-75`) |
| `origin_installation`, `origin_machine` | O columns of same name | copy |
| `import_digest` | O column `import_digest` | copy (N decode rejects `legacy_unknown` rows with NULL `import_digest`, `N: fleet_workspace_codec.rs:98-103`) |
| `created_at`, `updated_at` | NEW | INTEGER epoch milliseconds. N's Rust writes `now.timestamp_millis()` for both on insert (`N: sql/fleet/put_workspace.sql:1` binds `?19` to both; `src/fleet_workspace_store.rs:90`). Must satisfy `check_millis` (`N: fleet_row_codec.rs:8-24`). Value for migration is a decision (see open questions). |

---

## 1. `workspaces` -> `fleet_workspaces`  (CARRY)

O: `core_migrations/0003_fleet_records.sql:1-10`. N: `core_migrations/0003_fleet_records.sql:1-22`.

| N column | Source | Transform | O file:line | N file:line |
|---|---|---|---|---|
| `workspace_id` PK | O `workspace_id` | copy | O 0003:2 | N 0003:2 |
| `name` UNIQUE | O `name` | copy (O derived it from `$.record.name`, `O: sql/fleet/put_workspace.sql:1`) | O 0003:3 | N 0003:3 |
| `description` NOT NULL | O `payload` `$.record.description` | JSON string to TEXT (may be empty string; `Description` min 0, `board_metadata.rs:65-72`) | `O: board_metadata.rs:138` | N 0003:4, `N: fleet_workspace_store.rs:66` |
| `state` NOT NULL | `$.record.state` | copy; both are lowercase `active`/`archiving`/`archived` (O `WorkspaceState` camelCase of single words, `board_metadata.rs:105-111`; N `fleet_workspace_codec.rs:138-143`) | | N 0003:5 |
| `repository_count` NOT NULL | `$.record.repositories` | `json_array_length`, INTEGER; must equal number of child rows in section 2 and be <= 16 (`N: fleet_workspace_codec.rs:24-34`) | | N 0003:6 |
| actor_* (6 cols), `request_id`, `fleet_position` | payload envelope | see common table | | N 0003:7-14 |
| `router_time`, `time_basis`, `origin_installation`, `origin_machine`, `import_digest` | O columns | copy | O 0003:5-9 | N 0003:15-19 |
| `created_at`, `updated_at` | new | see common | none | N 0003:20-21 |

O column with no N destination: `payload` (TEXT JSON) is exploded into the typed columns above; the JSON itself is dropped.

Constraints: PK `workspace_id`; UNIQUE `name`; all NOT NULL as listed. No FKs on this table. Unique `name` already held in O.

## 2. (inside `workspaces.payload`) -> `fleet_workspace_repository_refs`  (NEW in N; CARRY as part of workspace)

N: `0003_fleet_records.sql:23-34`. Rows exist one per element of O `$.record.repositories[]`, in array order (`N: fleet_workspace_store.rs:94-125`).

| N column | Source | Transform | N file:line |
|---|---|---|---|
| `row_id` PK | new | fresh UUIDv7 (N draws from injected `IdSource`, validated `uuid_v7`, `N: fleet_workspace_store.rs:114`, `src/fleet_row_ids.rs:15-28`) | N 0003:24 |
| `workspace_id` FK -> fleet_workspaces | parent | copy | N 0003:25 |
| `ordinal` | array index | 0-based, contiguous (`N: fleet_workspace_codec.rs:167-173`) | N 0003:26 |
| `reference_kind` | `$.record.repositories[i].kind` | copy: `origin` or `local` (O `RepositoryRef` tag `kind`, `repository_identity.rs:105-114`) | N 0003:27 |
| `normalized_origin` | `...[i].normalizedOrigin` | copy (origin only; NULL for local) | N 0003:28 |
| `service_id` | `...[i].serviceId` | copy (local only) | N 0003:29 |
| `common_directory` | `...[i].commonDirectory` | copy (local only) | N 0003:30 |
| `created_at`, `updated_at` | new | same ms value as the parent write (N binds one `now`, `N: fleet_workspace_store.rs:121`) | N 0003:31-32 |

Constraint: UNIQUE(workspace_id, ordinal). Decode rejects other field combinations (`N: fleet_workspace_codec.rs:216-226`): origin row needs origin only; local row needs service+directory only.

## 3. `boards` -> `fleet_boards`  (CARRY)

O: `0003:11-23`. N: `0003:35-61`.

| N column | Source | Transform | O file:line | N file:line |
|---|---|---|---|---|
| `board_id` PK | O `board_id` | copy | O 0003:12 | N 0003:36 |
| `workspace_id` FK | O `workspace_id` | copy | O 0003:13 | N 0003:37 |
| `name` | O `name` | copy | O 0003:14 | N 0003:38 |
| `description` | `$.record.description` | TEXT | | N 0003:39 |
| `board_kind` | `$.record.kind.kind` | copy: `initiative`/`area` (`O: board_metadata.rs:113-123`; N `fleet_board_store.rs:78-83`) | | N 0003:40 |
| `initiative_goal` | `$.record.kind.goal` | TEXT, NULL for area | | N 0003:41 |
| `initiative_done_when` | `$.record.kind.doneWhen` | TEXT, NULL for area (O field `done_when` camelCase) | | N 0003:42 |
| `state` | `$.record.state` | copy: `open`/`closed`/`archiving`/`archived` (`O: board_metadata.rs:96-103`, `N: fleet_board_codec.rs:133-139`) | | N 0003:43 |
| actor_*, `request_id`, `fleet_position`, router_time, time_basis, origin_*, import_digest, created_at, updated_at | | see common table | O 0003:15-20 | N 0003:44-58 |

Constraints: PK `board_id`; UNIQUE(workspace_id,name); UNIQUE(board_id,workspace_id) (needed as FK target); FK `workspace_id` -> `fleet_workspaces`. N decode requires area rows to have NULL goal/done_when and initiative rows to have both (`N: fleet_board_codec.rs:96-109`). O `payload` dropped.

## 4. `project_directory` -> `fleet_project_directory`  (CARRY identity columns; projections NOT CARRIED)

O: `0003:24-37` plus `0004_directory_copy_summary.sql:1` and `0005_claim_lease_projection.sql:1`. N: `0003:62-84` plus `0004:1-5` and `0005:1-15`.

Identity columns (CARRY):

| N column | Source | Transform | O file:line | N file:line |
|---|---|---|---|---|
| `project_id` PK | O `project_id` | copy (O derived from `$.record.envelope.id`, `O: sql/fleet/put_project.sql:1`) | O 0003:25 | N 0003:63 |
| `workspace_id` FK | O `workspace_id` | copy (`$.record.envelope.scope.workspace`) | O 0003:26 | N 0003:64 |
| `board_id` | O `board_id` | copy (`$.record.board`) | O 0003:27 | N 0003:65 |
| `name` | O `name` | copy (`$.record.title`; N maps `name`<->`title`, `N: fleet_directory_codec.rs:120-123`, `fleet_directory_store.rs:54`) | O 0003:28 | N 0003:66 |
| actor_*, request_id, fleet_position, router_time, time_basis, origin_*, import_digest, created_at, updated_at | | common table | O 0003:30-34 | N 0003:67-81 |

Constraints: PK; UNIQUE(board_id,name); composite FK (board_id,workspace_id) -> fleet_boards(board_id,workspace_id) (both O 0003:36 and N 0003:83). N has no direct FK from `workspace_id` alone besides the composite plus `REFERENCES fleet_workspaces` at N 0003:64.

Projection columns (NOT CARRIED; central rebuilds):

| O column | O JSON | N destination columns | Evidence |
|---|---|---|---|
| `copy_summary` (0004:1), JSON of `CopyDirectorySummary {database, summary, position, ackedAt}` (`O: src/copy_receiver_rules.rs:11-19`) | one JSON string | `copy_epoch`, `copy_sequence`, `copy_acked_at` (INTEGER ms), `copy_latest_time_basis` (`router`/`legacy_unknown`), `copy_latest_record_at` (RFC3339) (N 0004:1-5; written `N: src/copy_directory_summary.rs:114-137`) | `ackedAt` is `SyncTime`; its JSON encoding is UNKNOWN (not read). |
| `lease_projection` (0005:1), JSON of `LeaseProjection {snapshot, incarnation, holder, digest}` (`O: src/lease_projection.rs:23-39`) | one JSON string | `lease_epoch`, `lease_change`, `lease_incarnation`, `lease_changed_at`, `lease_lifecycle_kind`, `lease_origin_kind`, `lease_origin_epoch`, `lease_origin_sequence`, `lease_import_digest`, `lease_retiring_attempt_id`, `lease_retired_at`, `lease_holder_machine_id`, `lease_holder_service_id`, `lease_expires_at`, `lease_digest` (N 0005:1-15; mapping `N: src/fleet_lease_columns.rs:36-99`) | exact O JSON paths for `snapshot.*` UNKNOWN (types in `fleet_sync_lease`, not read) |

If the TS migration leaves all `copy_*` and `lease_*` NULL, N's readers treat the row as having no summary/projection (`N: fleet_lease_columns.rs:106-` `optional_text` path; `N: copy_directory_summary.rs:103` `decode(row)?` returns Option). I only read the head of the lease decoder (to line 140); whether an all-NULL set is accepted for every lifecycle state is UNKNOWN beyond that.

## 5. `workspace_adrs` -> `fleet_workspace_adrs`  (CARRY: workspace decision records)

O: `0003:38-48`. N: `0003:85-111`.

| N column | Source | Transform | O file:line | N file:line |
|---|---|---|---|---|
| `adr_id` PK | O `adr_id` | copy (`$.record.envelope.id`) | O 0003:39 | N 0003:86 |
| `workspace_id` FK | O `workspace_id` | copy (`$.record.workspace`) | O 0003:40 | N 0003:87 |
| `title` | O `title` | copy (`$.record.title`) | O 0003:41 | N 0003:88 |
| `text` | `$.record.text` | TEXT (immutable Markdown, `O: workspace_adrs.rs:26`, immutability check `O: fleet_record_store.rs:95-97`) | | N 0003:89 |
| `status` | `$.record.status` | copy: `proposed`/`accepted`/`superseded`/`withdrawn` (`O: workspace_adrs.rs:10-17`, `N: fleet_adr_store.rs:77-83`) | | N 0003:90 |
| `supersedes_adr_id` | `$.record.supersedes` | copy or NULL; self-FK to `fleet_workspace_adrs(adr_id)` | | N 0003:91 |
| `made_in_kind` | `$.record.madeIn.kind` | copy (camelCase string, e.g. `taskLinkEvent`; N writes `serde_json::to_value(RecordKind)`, `N: fleet_adr_store.rs:58-66`, same enum camelCase `O: record_references.rs:10-37`); NULL when `madeIn` is null | | N 0003:92 |
| `made_in_record_id` | `$.record.madeIn.id` | copy or NULL; must be NULL iff kind NULL (`N: fleet_adr_codec.rs:113-132`) | | N 0003:93 |
| `revision` | `$.record.revision` | JSON integer to TEXT decimal (N binds `revision.get().to_string()` and decode requires TEXT class and canonical decimal, `N: fleet_adr_store.rs:87`, `fleet_adr_codec.rs:133-139`); note the column is declared TEXT | | N 0003:94 |
| `repository_file_count` | `$.record.repositoryFiles` | `json_array_length`, INTEGER, <= 16 and equal to child count (`N: fleet_adr_codec.rs:25-35`) | | N 0003:95 |
| actor_*, request_id, fleet_position, router_time, time_basis, origin_*, import_digest, created_at, updated_at | | common table | O 0003:43-47 | N 0003:96-110 |

Constraints: PK `adr_id`; FK `workspace_id`; self-FK `supersedes_adr_id`. Insert order must put a superseded ADR before its superseder unless FK enforcement is deferred (FK enforcement mode of the storage is UNKNOWN; not checked).

## 6. (inside `workspace_adrs.payload`) -> `fleet_adr_repository_files`  (NEW in N; CARRY with the ADR)

N: `0003:112-122`. One row per element of `$.record.repositoryFiles[]` (`ArtifactRef {repository, path, commit}`, `O: fact_records.rs:31-37`), in order (`N: fleet_adr_store.rs:106-119`).

| N column | Source | Transform | N file:line |
|---|---|---|---|
| `id` PK | new | fresh UUIDv7 (`N: fleet_adr_store.rs:109`, validated by `check_private_id`, `fleet_row_codec.rs:26-32`) | N 0003:113 |
| `adr_id` FK | parent | copy | N 0003:114 |
| `ordinal` | array index | 0-based contiguous | N 0003:115 |
| `repository_origin` | `...[i].repository` | copy (NormalizedOrigin string) | N 0003:116 |
| `path` | `...[i].path` | copy | N 0003:117 |
| `commit_sha` | `...[i].commit` | copy or NULL | N 0003:118 |
| `created_at`, `updated_at` | new | same ms as parent write | N 0003:119-120 |

Constraint: UNIQUE(adr_id,ordinal).

## 7. `repository_attachments` -> `fleet_repository_attachments`  (CARRY)

O: `0003:49-59`. N: `0003:123-139`. This is a separate association index from `workspace.repositories`: both are populated on import (`O: fleet_record_store.rs:123-135`, `N: fleet_record_store.rs:112`) and by live attach/detach (`O: fleet_scope_apply.rs:130,143`, `N: fleet_scope_apply.rs:132,146`).

| N column | Source | Transform | O file:line | N file:line |
|---|---|---|---|---|
| `attachment_id` PK | O `attachment_id` | copy (already UUIDv7, checked at `O: fleet_repository_store.rs:32-35`) | O 0003:50 | N 0003:124 |
| `workspace_id` FK | O `workspace_id` | copy | O 0003:51 | N 0003:125 |
| `reference_kind` | O `repository_reference` JSON `$.kind` | `origin`/`local` | O 0003:52 | N 0003:126 |
| `normalized_origin` | `$.normalizedOrigin` | copy; NULL for local | | N 0003:127 |
| `service_id` | `$.serviceId` | copy; NULL for origin | | N 0003:128 |
| `common_directory` | `$.commonDirectory` | copy; NULL for origin | | N 0003:129 |
| `router_time` | O `router_time` | copy (O value is `Z` form; accepted by N, see top) | O 0003:53 | N 0003:130 |
| `time_basis` | O `time_basis` | copy (`router`/`legacy_unknown`; O mapped `legacyUnknown`->`legacy_unknown`, `O: sql/fleet/attach_repository.sql:1`) | O 0003:54 | N 0003:131 |
| `origin_installation`, `origin_machine` | O columns | copy | O 0003:55-56 | N 0003:132-133 |
| `import_digest` | O `import_digest` | copy | O 0003:57 | N 0003:134 |
| `created_at`, `updated_at` | new | ms | none | N 0003:135-136 |

O `repository_reference` TEXT JSON is dropped after exploding. Constraints: O UNIQUE(workspace_id, repository_reference). N has two partial unique indexes: `(workspace_id, normalized_origin) WHERE reference_kind='origin'` and `(workspace_id, service_id, common_directory) WHERE reference_kind='local'` (N 0003:138-139). Reading order in N is resorted by canonical JSON string (`N: fleet_repository_store.rs:120-128`) so insertion order does not matter.

## 8. `fleet_feed` -> `fleet_feed` (+ `fleet_feed_repository_refs`, `fleet_feed_adr_repository_files`)  (NOT CARRIED)

O: `0003:60-70`; columns `entry_id, position UNIQUE, record_id, payload, router_time, time_basis, origin_installation, origin_machine, as_of`. N: `0003:140-202` (38 columns plus two child tables). N shreds the feed entry into typed columns: `record_kind`, `workspace_id`, `board_id`, actor_*, `envelope_request_id`, name/description/workspace_state/board_*/adr_*/etc., and `ledger_request_id` FK -> `fleet_request_decisions` (`N: sql/fleet/append_fleet_feed.sql:1`). Sources would be O `payload` (`$.position`, `$.record.record.envelope.*`, `O: sql/fleet/append_fleet_feed.sql:1`); I did not map the payload-to-column shredding for each of the 38 columns because the design says the feed is derived and rebuilt by central. Child tables have new UUIDv7 `row_id`s. Classification: NOT CARRIED. Caveat in open questions about `fleet_feed_state` and positions.

## 9. `fleet_feed_state` -> `fleet_feed_state`  (NOT CARRIED, but see open question)

O: `0003:71-76` (`state_id, name UNIQUE, last_position, retained_through`). N: `0003:203-210`: same four columns plus `created_at`,`updated_at`. N initializes `('fleet', 0, 0)` at creation (`N: sql/fleet/initialize_fleet_feed_state.sql:1`; O same without timestamps `O: sql/fleet/initialize_fleet_feed_state.sql`). Column copy is trivial (`state_id`, `name`, `last_position`, `retained_through` as-is; `created_at`,`updated_at` new ms). Classification: feed bookkeeping, NOT CARRIED, but if carried records keep their O `fleet_position` values, the feed head must be reconciled (open question 3).

## 10. `fleet_request_decisions` -> `fleet_request_decisions`  (NOT CARRIED: request receipts)

O (final shape after the rebuild in `0003:78-99`): `request_id PK, canonical_hash, payload, router_time NOT NULL, time_basis, workspace_id NOT NULL, board_id, origin_installation, origin_machine`. The original `0001_fleet_decisions.sql:1-7` is superseded by the 0003 rebuild.

N: `0001_fleet_decisions.sql:1-25`: `request_id PK, canonical_hash, workspace_id, board_id, actor_* (6), envelope_request_id, fleet_position INTEGER NOT NULL, router_time, time_basis, origin_*, created_at, updated_at, decision_kind NOT NULL, change_kind, effects_count, effects_digest, reason_count INTEGER NOT NULL`.

| N column | Source |
|---|---|
| `request_id`, `canonical_hash`, `workspace_id`, `board_id`, `router_time`, `time_basis`, `origin_*` | O columns, copy |
| actor_*, `envelope_request_id`, `fleet_position` | O `payload` `$.envelope.actor`, `$.envelope.request`, `$.envelope.position.position.position` (a ledger entry is a bare `RequestLedgerEntry`, not wrapped in `{kind,record}`: O's SQL uses `$.envelope.scope.workspace`, `O: 0003:93`) |
| `decision_kind`, `change_kind`, `effects_count`, `effects_digest`, `reason_count` | derived from O `payload` decision body; exact JSON paths UNKNOWN (RequestLedgerEntry / StoredDecision shape not read; N writer is `N: sql/insert_fleet_decision.sql:1`, codec `N: src/fleet_ledger_codec.rs` not read) |
| `created_at`,`updated_at` | new |

Classification: NOT CARRIED. Note FK dependents: `fleet_creation_decisions.creating_request`, `fleet_feed.ledger_request_id`, `fleet_decision_receipts.request_id`, `fleet_decision_reasons.request_id`.

## 11. `fleet_decision_receipts` -> `fleet_decision_receipts`  (NOT CARRIED)

O: `0002:1-7`: `receipt_id PK, request_id, ordinal, effect (JSON DecisionEffect)`, UNIQUE(request_id,ordinal); written `O: sql/insert_fleet_decision_receipt.sql`. No FK in O. N: `0002:1-13`: adds FK `request_id` -> `fleet_request_decisions`, and typed `record_kind`, `record_id`, `fleet_position`, `origin_installation`, `origin_machine`, `created_at`, `updated_at`. `record_kind`/`record_id`/`fleet_position`/origin come from O `effect` JSON; paths UNKNOWN (DecisionEffect shape not read). Classification: NOT CARRIED.

## 12. NEW in N: `fleet_decision_reasons`, `fleet_decision_reason_evidence`

N `0001:26-92`. No O table; O keeps reasons inside `fleet_request_decisions.payload`. NOT CARRIED (follows decisions). Column-level source UNKNOWN (not traced).

## 13. `claim_reservations` -> `lease_claim_reservations`  (NOT CARRIED: lease projection state)

O `0005:9-13`: `attempt_id PK, project_id, state TEXT (JSON ClaimReservationState)`. N `0005:17-24`: `attempt_id PK, project_id FK -> fleet_project_directory, state_kind NOT NULL, outcome, created_at, updated_at`.

| N column | Source / transform |
|---|---|
| `attempt_id`, `project_id` | copy |
| `state_kind`, `outcome` | from O `state` JSON: `Active` -> (`active`, NULL); `Settled{outcome:Granted}` -> (`settled`,`granted`); `Settled{outcome:Refused}` -> (`settled`,`refused`) (N mapping `N: src/fleet_claim_store.rs:112-120`; the exact O JSON text of the enum is UNKNOWN, I read only its serde_json use `O: fleet_claim_step.rs:198`) |
| `created_at`,`updated_at` | new |

## 14. `claim_settlement_receipts` -> `lease_claim_settlement_receipts`  (NOT CARRIED)

O `0005:15-23`: `receipt_id PK, operation_id, step_name, attempt_id FK, project_id, result TEXT JSON`, UNIQUE(operation_id,step_name). N `0005:26-39`: adds FK on `project_id`, `result_kind`, `stored_epoch`, `stored_incarnation`, `stored_change`, `created_at`, `updated_at`; `result` JSON is exploded (`N: src/fleet_claim_store.rs:55-67`; result JSON paths UNKNOWN).

## 15. `lease_incarnation_fence` -> (no core table in N)  (NOT CARRIED; flagged)

O `0005:3-7`: `fence_id PK, name UNIQUE, incarnation TEXT`; row `name='registry'` (`O: sql/fleet/read_lease_incarnation.sql`). N has no `lease_incarnation_fence` anywhere in core migrations (`git grep` at N finds none); the fence appears as registry-corpus table `lease_incarnation(row_id, name UNIQUE, incarnation INTEGER, created_at TEXT, updated_at TEXT)` row `name='fleet'` (`N: registry_migrations/0002_lease_incarnation.sql:1-7`, `N: sql/read_registry_incarnation.sql:1`, `sql/store_registry_incarnation.sql:1`). O's registry corpus had `registry_lease_incarnation` name `'registry'` (`O: registry_migrations/0002:1-5`, `O: sql/read_registry_incarnation.sql`). Outside the requested Fleet scope; the mapping `lease_incarnation_fence`(O core) / `registry_lease_incarnation`(O registry) -> `lease_incarnation`(N registry) is not established. Note N's `created_at`/`updated_at` here are TEXT, unlike every other N table (INTEGER).

## 16. `archive_reports` -> `fleet_archive_reports`  (NOT CARRIED)

O `0006:1-7`: `report_id PK, board_id FK boards, project_id FK project_directory, report TEXT JSON`, UNIQUE(board_id,project_id). N `0006:1-12`: `report_id PK, board_id FK fleet_boards, project_id FK fleet_project_directory, epoch NOT NULL, commit_sequence NOT NULL, installation NOT NULL, reported_at NOT NULL (RFC3339), created_at, updated_at`, same UNIQUE. N writes from the report struct: `report.position.epoch`, `report.position.sequence`, `report.installation`, `report.reported_at.to_rfc3339()`, `created_at = reported_at.timestamp_millis()` (`N: src/fleet_archive_step.rs:50-60`). So from O JSON `report`: `$.position.epoch`, `$.position.sequence`, `$.installation`, `$.reportedAt` by that struct's serde names (the report struct's serde attributes were not read; paths UNKNOWN but field names are as in the Rust). O wrote `serde_json::to_string(&self.report)` (`O: fleet_archive_step.rs:55`).

## 17. `creation_decisions` -> `fleet_creation_decisions`  (NOT CARRIED: creation records)

O `0007:1-5`: `project_id PK, creating_request UNIQUE FK fleet_request_decisions, carrier_installation`. N `0007:1-7`: same three plus `created_at`,`updated_at` (INTEGER ms). Direct copy plus new timestamps (`N: sql/insert_creation_decision.sql:1`). Carrying requires the referenced ledger rows (section 10).

## 18. `feed_readers` -> `fleet_feed_readers`  (NOT CARRIED: reader records)

O `0008:1-5`: `reader_id PK, installation UNIQUE, last_read_position INTEGER`. N `0008:1-7`: same plus `created_at`,`updated_at`. Direct copy plus new timestamps (`N: sql/fleet/store_feed_reader.sql:1`).

## 19. `central_schema_migrations` (migration history)  (NOT CARRIED; bookkeeping)

O `0000:1-7`: `row_id, corpus, version TEXT, checksum TEXT, UNIQUE(corpus,version)` (`O: sql/insert_migration_history.sql`). N `0000:1-13`: `version INTEGER`, `description`, `installed_on INTEGER`, `success INTEGER CHECK(success IN (0,1))`, `checksum BLOB`, `execution_time INTEGER`, `created_at`, `updated_at` (`N: sql/insert_migration_history.sql:1`). Not a data copy; N's migrator writes its own rows. How an in-place conversion should reconcile O's history is UNKNOWN (not read the migrator).

## 20. `central_schema_migration_failures`  (NOT CARRIED; bookkeeping)

O `0009:1-8`: `row_id PK, corpus UNIQUE, version TEXT, reason, at TEXT`. N `0009:1-10`: `version INTEGER`, `reason`, `created_at`, `updated_at`, `failed_at` INTEGER ms; `O.at` (TEXT, format UNKNOWN) -> `failed_at` would need parsing. Not carried.

## 21. `admin_imports` -> `fleet_admin_imports` (+ `fleet_admin_import_manifest_tables`)  (NOT CARRIED: import records)

O `admin_import_migrations/0010:1-8`: `import_id PK, project_id, digest, header TEXT JSON, phase TEXT JSON`, UNIQUE(project_id,digest). N `0010:1-34`: typed columns + new child table. Sources from O JSON (`AdminImportHeader`, camelCase, `O: src/admin_import_contract.rs:11-20`; `AdminImportPhase` tag `kind` camelCase `:28-34`):

| N column | Source |
|---|---|
| `import_id`, `project_id`, `digest` | copy |
| `provenance_installation`, `provenance_machine` | `header.provenance.{installation,machine}` (`ImportProvenance` field names per `N: admin_import_writes.rs:47-48`) |
| `declared_owner` | `header.declaredOwner` |
| `manifest_epoch`, `manifest_sequence` | `header.manifest.position.{epoch,sequence}` (`N: admin_import_writes.rs:50-51`); serialized form of those newtypes UNKNOWN |
| `schema_version`, `schema_fingerprint` | `header.manifest.schema.{version,fingerprint}` |
| `pages` | `header.pages` |
| `manifest_table_count` | length of `header.manifest.tables` |
| `summary_kind` | constant `'project_summary'` (`N: admin_import_writes.rs:56`) |
| `summary_time_basis`, `summary_record_at` | `header.summary` -> `ProjectSummary{latestRecordAt}`: `router`/`legacy_unknown` + RFC3339 (`N: admin_import_writes.rs:36-40`) |
| `phase_kind` | `phase.kind` lowercased: `reserved`/`published`/`complete` (`N: admin_import_writes.rs:93-97`) |
| `published_epoch`, `published_sequence` | `phase.position.{epoch,sequence}` for published/complete, else NULL |
| `created_at`,`updated_at` | new ms |

`fleet_admin_import_manifest_tables` is NEW: one row per `header.manifest.tables[i]` with new UUIDv7 `row_id`, `ordinal`, `table_name`, `row_count` (TEXT), `table_digest` (`N: admin_import_writes.rs:66-78`).

## 22. `_copy_summary` (copy_migrations/0001)

Identical at O and N: `database_id PK, record TEXT` (`copy_migrations/0001_copy_summary.sql:1-4`, written `O: sql/copy_summary/store_copy_summary.sql:1`). Not a Fleet central table; if migrated at all it is a straight copy. Not classified by the design; UNKNOWN.

## 23. NEW in N, no O source

`fleet_workspace_repository_refs`, `fleet_adr_repository_files`, `fleet_feed_repository_refs`, `fleet_feed_adr_repository_files`, `fleet_decision_reasons`, `fleet_decision_reason_evidence`, `fleet_admin_import_manifest_tables`. All are child tables of an exploded O JSON column; `row_id`/`id` is a fresh UUIDv7 and timestamps are new.

---

## Classification summary

| O table | N table | Class |
|---|---|---|
| workspaces | fleet_workspaces (+ repository_refs) | CARRY |
| boards | fleet_boards | CARRY |
| project_directory (identity cols) | fleet_project_directory | CARRY |
| project_directory.copy_summary / lease_projection | copy_* / lease_* cols | NOT CARRIED (copy_summary unclear, see Q5) |
| workspace_adrs | fleet_workspace_adrs (+ repository_files) | CARRY |
| repository_attachments | fleet_repository_attachments | CARRY |
| fleet_feed, fleet_feed_state | fleet_feed*, fleet_feed_state | NOT CARRIED (head reconcile, Q3) |
| fleet_request_decisions, fleet_decision_receipts | same names (+ reasons) | NOT CARRIED |
| claim_reservations, claim_settlement_receipts, lease_incarnation_fence | lease_claim_*; fence moved to registry | NOT CARRIED |
| archive_reports, creation_decisions, feed_readers, admin_imports | fleet_* | NOT CARRIED |
| central_schema_migrations, ..._failures | same | bookkeeping |

## Open questions

1. `created_at`/`updated_at` value for migrated rows: N always writes `now` ms. Choices: migration time, or the record's `router_time` in ms when basis is `router`. Both satisfy `check_millis`. Needs a decision; no N rule found.
2. FK enforcement mode of the storage during the copy is UNKNOWN. Safe insert order: workspaces, boards, project_directory, adrs (supersedes targets first), attachments, workspace_repository_refs, adr_repository_files.
3. Not carrying the feed: carried rows keep their O `fleet_position`. N's `fleet_feed_state` starts at `last_position=0`. Whether central requires `last_position`/`retained_through` to cover carried positions, and whether it rebuilds feed entries from records, was not determined (I did not read `fleet_feed_store`/`fleet_feed_maintenance` in N). Also `fleet_feed.ledger_request_id` FK and record `request_id` columns point at ledger rows that will not exist.
4. Not carrying `fleet_request_decisions` drops replay authority for old request ids (a replayed old request would be re-decided). Design says accepted; confirm this holds for requests whose `request_id` is referenced by carried `request_id` columns (those columns have no FK, so no constraint failure).
5. `copy_summary` (project replication position, ack time) is not in the design's CARRY list but is not obviously "derived": it comes from the Copy object, not Fleet. Leaving it NULL may be fine; unconfirmed whether N's readers (`fleet_directory_read`) tolerate NULL for a project whose copy exists.
6. All-NULL `lease_*` columns for a row whose project is held: whether N's `fleet_lease_columns::decode` treats NULL as "no projection" for every path was read only to line 140 of the decoder.
7. `lease_incarnation_fence`/registry incarnation: an incarnation counter is a monotonic fence. Dropping it may let N restart from a lower value; the O-to-N mapping into registry `lease_incarnation` (INTEGER incarnation, TEXT timestamps) was not traced.
8. JSON shapes UNKNOWN (types outside files read): `RequestLedgerEntry`/`StoredDecision`, `DecisionEffect`, archive report struct serde names, `ClaimReservationState` text, claim result, `SyncTime`, `ReplicationPosition`, `LeaseProjection.snapshot`. Needed only if those NOT CARRIED tables are later carried.
9. Registry corpus tables (`registry_migrations` 0001-0004 at O, 0001-0002 at N) and session corpus tables are outside the requested core 0001-0009 + 0010 scope and were not mapped (O has `lease acknowledgements` and `notice_marks` tables with no N counterpart).
10. N `registry_migrations/0002` uses TEXT `created_at`/`updated_at`, unlike all other N tables (INTEGER). Possible inconsistency in N; not in scope.
