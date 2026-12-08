# Workspace calls · Step zero

**Create is the first cutover. It needs the browser and CLI clients before Central can delete its HTTP route.** The owner used the existing Sign-in create page this morning. Central already serves workspace list over the person link, and Sign-in still uses the HTTP list during device approval.

Central main is `5835d9a86eb75112110ee7ab169354c39838f462`. The Sign-in staging inventory names `794d1483f1494167118afd36a26373a4fe5a90e8`. I read that commit in `/Users/shravansunder/code/projects/switchboard-public` and verified it is still that repository's remote main. The owner report is the staging usage evidence. This audit used source, without a staging request. The governing design is `respec/for-agents/deliverables/06-the-relay-is-gone/design.md`.

## Current callers and authority

Central's signed paths below are POSTs under `/organization-admin/v1/`. The browser forwards create, lookup and change records through Sign-in's cookie routes under `/api/auth/organization-admin/`. The corresponding owner CLI commands use the DPoP relay under `/api/auth/organization-admin/v1/`.

| Operation and private path | Runtime caller that needs it | WHO may do it |
| --- | --- | --- |
| CreateWorkspace · `create-workspace` | `/organization-admin` Create form and `fleet-create-workspace`. Both retain the operation ID and can use lookup after `nameInUse` to recognize their own earlier success. | `workspace:create` and fresh factor. |
| WorkspaceLookup · `workspace-lookup` | `/organization-admin` loads change records then looks up each created workspace to render the list. The page and CLI use the lookup fallback above. `fleet-workspace-lookup` can call it directly. | `organization:view`, with no step-up. |
| ListWorkspaces · `list-workspaces` | Sign-in's `GET /device` loads active workspace choices. `POST /api/auth/machine-login/approve` lists again to validate the submitted selection. Both use `listWorkspacesForPerson`. Central's person call already exists. | `organization:view`, with no step-up for listing. |
| ReadChangeRecords · `change-records` | `/organization-admin` initial load and reload after create. Also `fleet-change-records`. | `organization:readAudit`, with no step-up. |
| RevokeMachineEnrollment · `revoke-machine-enrollment` | Sign-in exposes same-origin POST `/api/auth/organization-admin/revoke-machine-enrollment` when machine login is enabled. The handler sends to Central and then disables its own client on `revoked` or `alreadyEnded`. I found no shipped first-party page control or owner CLI command at this pin. | `machine:revoke` and fresh factor. Sign-in also checks the permission before forwarding. |
| Allow a machine for a workspace | The only shipped grant is the workspace selection inside device approval, via Sign-in's `/internal/device-login-decisions` call. There is no standalone person relay. | The existing device approval checks `machine:enroll`. Central requires a fresh factor for a new approval when the organization already has an enrollment. First enrollment and matching retained replays follow the existing exception. The token vocabulary includes `workspaceAdmin:allowMachine`, with no standalone applying permission or factor rule on main. |
| Withdraw a machine from one workspace | There is no standalone person relay. Ending an enrollment withdraws its active allowances. The owner-revoke path uses the rule above. Automatic ending and supersession are machine lifecycle paths. | Token vocabulary declares `workspaceAdmin:withdrawMachine`. Main has no standalone applying factor rule to carry over. |

Fresh factor means age in **0–900,000 ms inclusive** at Central's injected applying time. Missing and future factors fail. Read the route policy in Central `crates/collaboration-central-core/src/person_request/admin_operations.rs:220–249` and the comparator in `crates/fleet-signin/src/person_proof/admission.rs:174–185,242–253`. Device grant and withdrawal are separate paths in `fleet-machine-login/src/policy/device_login_decision.rs:29–78,91–120` and `allowance_transitions.rs:67–75`.

Sign-in source anchors under `packages/sign-in-core/src` are `better-auth/organization-admin-page.ts:56–84`, `fleet-admin-forwarding.ts:37–48,127–217`, `fleet-admin-relay.ts:15–24`, `device-approval-page.ts:131–146`, and `machine-device-decisions.ts:32–105`. CLI anchors are `packages/sign-in-owner-cli/src/fleet/fleet-cli-commands.ts:24–29,104–126` and `fleet-admin-command.ts:96–126`.

## Signed contract and deletion inventory

Central's files are under `crates/collaboration-central-core/contracts/`. Every named request fixture group has `.fixtures.json`, `.negatives.json`, and `.schema.json`. Shared signed intent artifacts are `OrganizationAdminIntent.{fixtures,negatives,schema}.json`. Shared reply artifacts are `OrganizationAdminResult.{fixtures,negatives,schema}.json`. The generated `central-sign-in.ts` contains the named request types, their phase aliases and the shared intent and reply unions.

| Operation | Body, signed params, and reply to remove when switching | Exclusive Central artifact files and baseline lines |
| --- | --- | --- |
| Create | `CreateWorkspaceRequest`, `CreateWorkspaceParams`, `CreateWorkspace` intent arm, `applied` reply arm. Create-only aliases include `AdminOperationId` and `WorkspaceName` on the signed export. | Request group and `organization-admin-intent-vector.json`. **4 files, 110 lines.** |
| Lookup | `WorkspaceLookupRequest`, empty `WorkspaceLookupParams`, `WorkspaceLookup` intent arm and nullable `found` reply. `WorkspaceView` remains until the last consumer. | Request group. **3 files, 41 lines.** |
| List | `ListWorkspacesRequest`, `ListWorkspacesParams`, `ListWorkspaces` intent arm, `ListWorkspacesResult` and list-only `WorkspacePageRows` aliases. | Request and result groups plus `ListWorkspacesRequest.reads.json`. **7 files, 245 lines.** |
| Change records | `ReadChangeRecordsRequest`, `ReadChangeRecordsParams`, `ReadChangeRecords` intent arm and `records` reply. The change record and its allowance event remain application data. | Request group. **3 files, 55 lines.** |
| Revoke | `RevokeMachineEnrollmentRequest`, `MachineRevocationParams` with verified actor and factor time, `RevokeMachineEnrollment` intent arm, and `MachineEnrollmentRevocationResult/Refusal`. | Request and result groups. **6 files, 137 lines.** Preserve stored revocation and audit vocabulary including the issuer mirror vectors and relevant `RevokePermission` fixtures. |
| Standalone allow and withdraw | No relay body, signed intent arm, reply, export, or dedicated vector. The permission names and `machineAllowanceChanged` records have current uses. | **0 exclusive relay files.** |

Sign-in's vendored `packages/sign-in-core/src/central-link/generated/central-sign-in.gen.ts` and `packages/sign-in-core/contract-fixtures/central-organization-admin/` move with its client change. The latter has request groups for create, lookup and change records plus the shared intent and result groups. Its `OrganizationAdminIntent.canonical.vector.json` is create-only. Remove the matching create, lookup or change-record rows from `OrganizationAdminIntent.vectors.json` only with that operation's cutover. The list and revocation clients use the generated types and local schemas. No separate vendored signed vector for them was found.

## Cutover order

1. **Create first, with the consumers.** Sign-in must provide the authenticated person upgrade and the browser form and owner CLI must send create on it. Prove step-up and reconnect, stable operation ID on uncertain delivery, and successful reload with the existing lookup and change-record reads. Once both clients are usable, replace create and remove its signed relay in the same coordinated cutover. A Central-only route deletion would break the create flow the owner used.
2. **List server is ready.** Cut over the device page's workspace loader and its submit-time selection check before deleting list HTTP. Central's device decision already checks the selected workspace IDs. Preserve the page's view permission and active-selection check when replacing the Sign-in-side lookup. Leave the separate device-login decision operation in place.
3. **Lookup and change records** can follow create when both browser and CLI reads move. Lookup's create recovery role and the page load are proof requirements. **Revoke** needs a caller cutover and an agreed way the Sign-in-owned client disable still happens after Central ends the enrollment. **Standalone allow/withdraw** are later behavior decisions, since there are no relay calls to move.

The create-only cleanup removes its two Central mounts, decoder and signer arms, HTTP application arm, signed fixtures and proof-only tests. It prunes its rows and arms in the shared generators and exports without deleting their other users. Before Rust and test changes, the measured create-only footprint is at least **324 lines** across four exclusive and seven shared contract files. That includes the 110 exclusive lines, 24 create-only TypeScript declaration lines, 79 schema-arm and definition lines and 111 directly tagged shared JSON rows. The complete diff line count depends on how the surviving tests and retained application types are moved. The source scan found 20 host or conformance paths mentioning the create route, constant or type. Stage any transport-neutral extraction and fixture consolidation in reviewable prep patches below 30 files, with the active relay still serving its consumers. Keep the actual cutover create-only and count both file paths and deleted lines before handback.

## Proposed Rust create call

```rust
// CreateOrganizationWorkspaceRpc targets OrganizationId in the existing Envelope.
struct CreateOrganizationWorkspace {
    operation_id: RequestId,          // canonical UUIDv7, also the workspace ID
    name: WorkspaceCreateName,        // reject padding, 1..=256 UTF-8 bytes
    description: WorkspaceCreateDescription, // 0..=2048 UTF-8 bytes
}
enum CreateOrganizationWorkspaceResult {
    Created { workspace: OrganizationWorkspace },
    Refused { reason: CreateOrganizationWorkspaceRefusal },
}
enum CreateOrganizationWorkspaceRefusal {
    NotPermitted,
    SecondFactorRequired { within_seconds: NonZeroU32 },
    NameInUse,
    Conflict,
}
```

Register `createOrganizationWorkspace` in `central-link-protocol` beside list. Keep the same correlation, target and result envelope. A wrong organization or machine link uses existing `WrongTarget`. Corrupt or unavailable application state uses the existing typed link fault. Missing or expired link authority uses `Reconnect`. Malformed frames follow the existing strict decoder. The business reply reports the same created workspace for a matching replay. It needs no separate replay flag.

Tokio and Workerd pass admitted facts to **one** shared `central-person-link` dispatch and one `WorkspaceRuntime` application. Under the Central organization turn, Central checks live floors and expiry, exact target, `workspace:create`, and the existing factor age comparator. Use the same directory, actor lookup, guard, audit record and retained operation batch already used by `organization_workspace_plans.rs`. Sample applying time once. Run event completion once outside the turn. Link admission supplies the actor and organization. The call carries no caller identity, permission, second-factor claim, or per-call proof.

Preserve the 24-hour ledger's existing actor, digest and stored reply bytes. Compute the same create effect identity for the same org, operation ID, name and description, so a client crossing the cutover can recover a pre-cutover result. Keep any required historical digest and reply decoder as internal application details. Retained create replies still need to be readable even after the signed wire export is gone. One write creates the workspace, the person audit record and its retained answer atomically. A changed replay remains a conflict. On an uncertain result the client retries the same operation ID.

Proof for the create cutover is the real two-host person socket and the browser and CLI replacement. Check exact factor cutoff and one millisecond past it, no-permission versus wrong target, duplicate name, same and changed retries, one audit event, lost-reply recovery, and one pre-cutover receipt replay. Prove the removed POST returns 404 and the surviving signed routes and generated contract arms retain their behavior. Implementation waits for the Lead's cutover ruling.

Step zero was delivered to the Lead in Router push 01a20d40-d29a-79e2-9835-1312faaa696a. The recurring wake was cancelled after confirmed delivery.
