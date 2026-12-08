# Identifier schema gaps at main

**32 of 33 scalar identifier types have looser schemas than their Rust readers. Seven tracked files would change for an all-scalar parity fix that keeps the existing exporters and updates the manifest and its assertions.** Four of the seven are generated JSON Schemas, one is a generated manifest, one is the identifier source and one is the hand-written manifest/assertion source. The same seven files are touched by the two session identifiers alone. The other 30 loose UUIDv7 types add changes within the same identifier source and, where published, the same MCP snapshot. `SessionRef` is a composite with an inherited gap. Counting that address as a type produces **33 loose shapes of 34**. It adds no independent reader mismatch or file.

Fetched and verified `origin/main` at `17af688ecdf378de9a2caf2e328509879e6df409`. Counts concern the existing publication paths, with schema-only attributes and unchanged valid wire values. This is a source prediction. No test, export, build or product file edit was performed.

## 1. Every identifier reader and schema

Line references in this table are to `crates/workspace-ids/src/lib.rs`. **U** is `:12–22,33–49`: private String field, Serde `try_from = "String"`, and checked TryFrom/FromStr. UUID must parse, be version 7 and RFC 4122 variant, and match its canonical lowercase hyphenated spelling byte for byte. **S** is `:14–20`: derived JsonSchema from the string representation with no format, pattern or length unless an invocation adds it. Documentation on a type adds a description. Derives for Specta are independent. Row numbers identify the exact macro invocations.

| Scalar or address | Rust reader | Current JsonSchema | Agreement |
|---|---|---|---|
| WorkspaceId | U, :76 | S, :76 | Looser |
| RequestId | U, :77 | S, :77 | Looser |
| MachineId | U, :78–81 | Derived string, description and `#[schemars(extend("pattern" = …))]`, :79 | Agrees under the house regex semantics |
| RouterRunId | U, :82–84 | S plus description, :82–84 | Looser |
| ApprovalRequestId | U, :85–87 | S plus description, :85–87 | Looser |
| CentralSessionId | U, :88–90 | S plus description, :88–90 | Looser |
| SessionOperationId | Specialized U, :51–72,91–93,122–137. Same accepted set, separate malformed/version/variant/spelling refusal reasons | S plus description in emitted Load schemas, :91–93. No executable UUID constraint | Looser |
| PersonId | U, :94 | S, :94 | Looser |
| AreaId | U, :95 | S, :95 | Looser |
| ProjectId | U, :96 | S, :96 | Looser |
| InitiativeId | U, :97 | S, :97 | Looser |
| ActorIdentityId | U, :98 | S, :98 | Looser |
| ProjectRoleId | U, :99 | S, :99 | Looser |
| DeliverableId | U, :100 | S, :100 | Looser |
| DeliverableRoleId | U, :101 | S, :101 | Looser |
| DependencyId | U, :102 | S, :102 | Looser |
| IssueId | U, :103 | S, :103 | Looser |
| ThreadId | U, :104 | S, :104 | Looser |
| ThreadMemberId | U, :105 | S, :105 | Looser |
| PostId | U, :106 | S, :106 | Looser |
| WorkLogEntryId | U, :107 | S, :107 | Looser |
| WorkLogTagId | U, :108 | S, :108 | Looser |
| BacklogItemId | U, :109 | S, :109 | Looser |
| ReferenceId | U, :110 | S, :110 | Looser |
| LinkId | U, :111 | S, :111 | Looser |
| ChangeId | U, :112 | S, :112 | Looser |
| ReadMarkId | U, :113 | S, :113 | Looser |
| MessageId | U, :114–115 | S, :114–115 | Looser |
| NotificationWindowId | U, :116 | S, :116 | Looser |
| NotificationWindowItemId | U, :117 | S, :117 | Looser |
| WakeId | U, :118 | S, :118 | Looser |
| AutomationId | U, :119 | S, :119 | Looser |
| SessionId | Serde/String then TryFrom, :139–166. Nonempty, at most 4096 UTF-8 bytes, no NUL. Preserves input exactly | Derived described string, :139–149. No length, byte keyword or NUL pattern | Looser |
| SessionRef (composite) | Custom Deserialize map visitor, :195–229. Closed pair of machineId and sessionId, delegates to child readers | Derived closed object with required named fields and child refs, :185–198 | Object shape agrees. Inherits loose SessionId |
| AdmittedLocalSession (admission wrapper, excluded) | Built by admission owner from SessionRef, :232–244. No Serde reader | No JsonSchema derive/impl, :232–244 | Outside wire identifier count |

MachineId's literal pattern is `^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$`. The version and variant nibble checks are explicit. Reader tests cover representative general UUIDv7, MachineId, SessionRef and typed SessionOperationId error cases in `crates/workspace-ids/src/identifier_test.rs:8–89,91–131,133–180`; the SessionRef schema test checks child refs and string type, not absence of stricter keywords.

For SessionId, the house form is string, `minLength: 1`, `maxLength: 4096` as a necessary character bound, NUL-only exclusion, and `x-maxUtf8Bytes: 4096` as the actual byte cap. See `crates/fleet-identity-protocol/src/identity_values.rs:62–79` for the generic form and its tests' keyword implementation, and `crates/switchboard-session-payloads/src/item_identifiers.rs:32–55` for the session reader bundle's form. Item identifiers exclude more control characters than workspace SessionId. Copying their actual regex would be stricter than SessionId; ordinary spaces, newlines and any other non-NUL character remain legal under that reader. For regex implementations with line-end `$` behavior, check end-of-input explicitly as the item schema does (:10), especially for UUIDs. A bare mappable character bound is insufficient for multibyte values.

## 2. Publication and byte pins

Counted actual generated definitions by matching named schema objects and their source, not any field called sessionId or any homonymous DTO. Short paths below are crate-relative to the crate named in their row.

| Tracked artifact | Actual identity and validation at the pin | Pin and external surface |
|---|---|---|
| `switchboard-session-payloads/contracts/Item.schema.json:596–614` | Loose workspace SessionId via typed SessionRef. No SessionOperationId in this root. | `tests/integration/contract_artifacts.rs:41–94,482–508`, `session_read_contract_artifacts_match_generation`. Session read consumer contract. |
| `switchboard-session-payloads/contracts/LoadRequest.schema.json:3–43` | Both loose session scalars. SessionOperationId has descriptive text, without a UUID pattern. | Same generator and manifest semantics assertion. Session read consumer contract. |
| `switchboard-session-payloads/contracts/LoadQuery.schema.json:3–43` | Both loose session scalars. | Same generator and manifest semantics assertion. Session read consumer contract. |
| `switchboard-session-payloads/contracts/session-read-contract.json:8–45` | Records both reader/schema mismatches, and the inherited SessionRef gap. It is prose embedded in generated JSON, not a JSON Schema. | Same generator plus `tests/integration/contract_manifest.rs:58–101,103–158`. External contract metadata. |
| `switchboard-session-payloads/contracts/{Item.fixtures.json,Item.negatives.json,Item.reads.json,LoadRequest.fixtures.json,LoadQuery.fixtures.json}` | Serialized values/refusal/read witnesses, not copied type definitions. Tool caller SessionRef can embed a workspace session ID. Load fixtures use a valid session and canonical operation ID. Existing malformed inherited-ID witnesses are in Rust assertions :142–158, not added to these JSON files. | All five pinned by the same generator, `contract_artifacts.rs:46–94,272–402`. In the published bundle, but valid canonical fixture bytes remain. |
| `collaboration-mcp/src/mcp_server/snapshots/main_success_schemas.json:17–19` | Message inbox/send/status carry the **workspace** machineId/sessionId pair, loose workspace SessionId and 22 distinct loose workspace UUID types across those three definitions (including MessageId and RequestId). Other tool branches can contain a bounded endpoint-local SessionId with the same name. Provenance: `crates/collaboration-protocol/src/message_tools.rs:8–14`, `crates/workspace-model/src/lib.rs:29` onward and `central_mail.rs:5–11`. | `src/mcp_server/tests/inspect_snapshot_tests.rs:124–150`, `success_schema_branches_match_main_golden_snapshot` and `main_success_schema_keeps_export_bytes`. The golden itself is tracked internally; these tool schemas leave through advertised MCP results/clients may copy subsets. Message input schemas also derive from live DTOs; the snapshot explicitly records success output. |
| `fleet-identity-protocol/contracts/session-lifecycle.ts:10–23,38–45,61–80` | Both workspace session scalars are TypeScript string aliases. CentralSessionId is also a string alias. Create and End operation-target use SessionOperationId; Bind payload and reply use SessionId. Source `src/session_lifecycle.rs:5–32,109–110,138–145`. | `tests/integration/session_typescript.rs:10–35`, `session_lifecycle_types_match_generated_typescript` under wire-export. Generated public lifecycle types. No schema keywords appear in the TypeScript output. |
| `approval-request-protocol/contracts/approval-requests.ts:36,74,102,308–310,374` | Workspace ApprovalRequestId, CentralSessionId and RouterRunId aliases are strings. Neither workspace SessionOperationId nor agent SessionId is a declaration in this export. Central Session ID is distinct. | `tests/integration/typescript_export.rs:13–69`, Specta byte gate and `UPDATE_APPROVAL_TYPES`. Wire declarations consumed at `verification/targets/workerd-approval-store-witness.ts:1–7` and `workerd-approval-stop-markers.test.ts:5`; compile-time input, not runtime schema. |
| `central-link-protocol/contracts/message-settlement.ts:3,22` | Workspace MessageId string alias used by delivery receipts. See `src/link_delivery.rs:5` for provenance. | `src/message_settlement_typescript_test.rs:9–28,47–55`, `message_settlement_typescript_matches_the_serde_wire` with `UPDATE_MESSAGE_SETTLEMENT_TYPES`. Wire declaration. |
| `collaboration-central-core/contracts/central-sign-in.ts:207,377` and Central identity JSON | Sign-in has MachineId string alias (MachineId already has house pattern in JSON Schema). Sign-in PersonId points to RecordId with its own canonical schema at `contracts/PersonId.schema.json:3–7`; no loose workspace SessionId or SessionOperationId. | `src/signin_wire_export_test.rs:326–335`, `central_signin_types_match_generated_serde_wire` / `UPDATE_CENTRAL_SIGNIN_TYPES`. `contracts/README.md:3–25,34–64` expressly instructs external Sign-in pin and copy. This export has no change under either proposed session schema edit. |
| `collaboration-mcp/src/mcp_server/snapshots/provider_observation.schema.json` | Already-bounded endpoint-local SessionId under the observation/event identity graph, no workspace SessionOperationId. It does not carry the workspace session address above. | `src/mcp_server/provider_observation_schema_test.rs:21–31,110–129`, `published_schema_matches_the_rust_types`, `published_observation_schema_keeps_export_bytes`; `BLESS_PROVIDER_OBSERVATION_SCHEMA`. Public typed observation schema, unaffected by the workspace-id schema change. |
| `collaboration-mcp/N11/advertised_schema_{bound_with_codex_definitions,opaque_without_codex_definitions}.json` and `src/mcp_server_node_tap_session_inspect_tool.json:49–54,172–177` | Native/endpoint session schema fixtures. Named SessionId is already bounded and neither fixture family cites the workspace SessionOperationId. | `src/mcp_server_node_tap_test.rs:565–638` verifies the N11 projected advertised shapes. The isolated node tap session-inspect specimen is loaded at `src/mcp_server_node_tap_test.rs:528–542`. Internal witnesses, no change. |
| `fleet-identity-protocol/contracts/{RemoteStartAnswer,RemoteStartOutcome,RemoteStartResult,ReportRemoteStart,ReportSessionActivity,RequestRemoteStart,SessionActivityEntry,SessionRef,StartRequestedSession}.schema.json` | These already carry bounded **message_board** SessionId, separate from workspace SessionId. See `src/remote_start.rs:3,10,82,102,132`, `tests/integration/identity_value_contracts.rs:28–34`. | Fleet contract artifact gate `tests/support/contract_artifacts.rs:128–145`, `UPDATE_FLEET_IDENTITY_CONTRACTS`. Published Fleet JSON/fixtures, unaffected by workspace SessionId. |
| ACP and Codex verification schemas | `protocol-schemas/acp-protocol/stable-schema.json`, `verification/schemas/acp-schema-1.9.1.json` and native Codex experimental schema use vendor types/definitions. A name match is not workspace-id provenance. | Vendor schema export and vendor conformance are outside this byte change. |

The 22 loose workspace UUID definitions carried by the MCP success snapshot are ActorIdentityId, AreaId, AutomationId, BacklogItemId, ChangeId, DeliverableId, DeliverableRoleId, DependencyId, InitiativeId, IssueId, LinkId, MessageId, PostId, ProjectId, ProjectRoleId, ReferenceId, RequestId, ThreadId, ThreadMemberId, WakeId, WorkLogEntryId and WorkspaceId. Mutation of the shared UUID macro makes their generated schema nodes narrower in those same three branches. For the remaining bare UUID types, no further affected JSON Schema was found. Searched pinned tracked JSON for every named `*Id` definition, `$defs` and relevant name pairs; traced Rust re-exports plus Specta registrations, checked identity/approval protocol roots, generated types, N11 fixtures and schema inventory under `verification/`. Generic RequestId, PersonId and SessionRef are particularly unsafe names to equate across crates.

## 3. Files that would change

This list counts a complete, consistent parity change for the **existing** export set. It does not count new exports/tests, optional additional documentation, or copies in another repository. For two session types alone, the list is identical. If each landed independently, SessionOperationId takes five of these paths (lib, two Load schemas, manifest, manifest source) and SessionId takes all seven. For all scalar IDs, the common UUID macro must preserve MachineId's existing schema and descriptions.

| # | Tracked path | How its bytes would change |
|---|---|---|
| 1 | `crates/workspace-ids/src/lib.rs` | Written by hand. Tighten leaf schema definitions, preserving Rust read/serialize behavior and Specta derivation. |
| 2 | `crates/switchboard-session-payloads/contracts/Item.schema.json` | SessionId; `UPDATE_SESSION_READ_CONTRACT=1` with `session_read_contract_artifacts_match_generation`. |
| 3 | `crates/switchboard-session-payloads/contracts/LoadRequest.schema.json` | Both; same generator. |
| 4 | `crates/switchboard-session-payloads/contracts/LoadQuery.schema.json` | Both; same generator. |
| 5 | `crates/switchboard-session-payloads/contracts/session-read-contract.json` | Updated schema/reader parity descriptions and inherited SessionRef note. Same generator, after hand-written manifest source is updated. |
| 6 | `crates/switchboard-session-payloads/tests/integration/contract_manifest.rs` | Written by hand. :21–50 names the existing gaps; :123–157 explicitly asserts absence of patterns/bounds and accepts malformed values at schema layer. Update those semantics together. |
| 7 | `crates/collaboration-mcp/src/mcp_server/snapshots/main_success_schemas.json` | Workspace SessionId and, on full sweep, the 22 loose workspace UUIDs in its message branches. `UPDATE_MAIN_SUCCESS_SCHEMA_SNAPSHOT=1` under `success_schema_branches_match_main_golden_snapshot`; exact byte check `main_success_schema_keeps_export_bytes`. |

Exporter locations `switchboard-session-payloads/tests/integration/contract_artifacts.rs:482–508` and `collaboration-mcp/src/mcp_server/tests/inspect_snapshot_tests.rs:124–150`. No TypeScript exporter needs a regen solely for these Schemars attributes. Specta exports the Serde integer/string/object shape rather than Schemars validation metadata. There is no added serialized field and no effect on canonical fixture data. The existing workspace ID test for two strings survives, because the schemas would still be strings.

## 4. Who could break

- **Existing explicit parity assertions.** The generated session-read tests currently expect non-UUIDs, uppercase UUIDs, empty session IDs, over-byte-limit multibyte strings and NUL to pass schema but fail Rust. These assertions and the four JSON Schema byte gates would fail until updated (`contract_manifest.rs:123–157`, two owner tests in §2). Valid typed Rust readers and writers are unchanged.
- **External validators for incoming session work.** A generated validator would reject malformed UUID spellings before the server. A SessionId validator that enforces the custom byte keyword would reject multibyte payloads beyond 4096 bytes. A generic JSON Schema validator can ignore an unknown keyword and still admit those values. This is an interoperability difference even when obvious empties or NUL are rejected locally. The session-read test registers the byte rule (`crates/switchboard-session-payloads/tests/integration/contract_schema.rs:20–47`), as does Fleet's validator (`crates/fleet-identity-protocol/tests/support/schema_validation.rs:22–42`); external Zod consumers are directed to use TextEncoder (`crates/fleet-identity-protocol/contracts/README.md:23–28`). Validate the producer's intended regex dialect and byte extension in the consumer rather than reading `maxLength` as bytes.
- **Known AgentStudio terminal generator.** Read-only cross-check of the existing terminal checkout, `packages/agentstudio-gateway-client/generate-contract.ts:73–92,111–115`. It records a regexp and TextEncoder refinement, and imports only provider_session_inspect and events_observe from its copied `crates/agentstudio-gateway/contract/router-success-schemas.json` (definitions at :110–122,637–649). These use endpoint SessionId with the rule already present. The changed message branches are outside that specific copy. The session-read package itself is intended for a client generator, as stated in the published manifest lines 68–76; no checked-in consumer of the three new roots was found by searching the named TUI source/docs and this repo's `verification/` for `session-read-contract|LoadRequest.schema.json|LoadQuery.schema.json|Item.schema.json`.
- **TypeScript users.** Session lifecycle/approval/message settlement aliases stay assignable from any string, so a TypeScript-only caller does not gain validation. Foreign projects that hand-map those aliases or independently resolve runtime JSON Schema need their own validation policy. No new Specta runtime validator is produced. See each byte pin in §2 and the session aliases at `fleet-identity-protocol/contracts/session-lifecycle.ts:61–69`.
- **MCP clients.** Known affected schema surfaces are live message-tool inputs/results and three success snapshot branches. Strict validators loaded from discovery can reject values that were schema-valid but could never be read as their Rust type. A client expecting byte-identical schema can report drift even with valid values. Native app-server binding tooling (`verification/tooling/codex-bindings/codex-schema.ts:152–178,358–397`) consumes vendor app-server schemas and does not establish a runtime parser for the workspace types. Searched `verification/` for `x-maxUtf8Bytes|SessionOperationId|session-read-contract|main_success_schemas`; outside the contract gates, no separate runtime producer/parser of these new read roots was found.

## 5. Piece boundaries

- **SessionOperationId** can be tightened in the identifier source and the Load read package without altering the already-copied Sign-in or AgentStudio inspect/observe snapshots, approval declarations, or lifecycle TypeScript bytes. The Load schemas and manifest are themselves published session-read contracts and will change for consumers that pin that new bundle.
- **SessionId** also alters the MCP **message** schema as well as the three session-read schemas. It can ship in the same change as SessionOperationId if the bundle is the review unit, or as a second publication step if message-client coordination is separate. There is no dependency that forces the two Rust constraints to ship in different commits.
- **The other 30 scalar gaps** are a separate scope decision. One parity change in the shared UUID macro can remove the repetitions, but also tightens numerous message-result definitions; some identifiers are not exported in JSON today. A session-only piece can leave them unchanged. On present evidence, none of the proposed schema-only edits requires changing the specific existing external Sign-in TypeScript or AgentStudio inspector/observer copies. Any consumer of the new session-read JSON or of the affected message schemas has its own pin to update.

## Re-finds

- `#[schemars(extend("pattern" =` in `crates/workspace-ids/src/lib.rs:79`.
- `value.is_empty() || value.len() > 4096` in `crates/workspace-ids/src/lib.rs:156`.
- `/\$defs/SessionOperationId/pattern` (literal dollar in source) in `crates/switchboard-session-payloads/tests/integration/contract_manifest.rs:125`.
