# Complete Design: Part 1 `D119` — `session_admission` & `session_full_access` on `durable_action_approvals`

- **Owner Decision:** `P1 / p1-a` (owner review of `2026-12-07`, recorded in `initiative-decisions.ts`), with the earlier owner decisions it keeps: `D95` (`rotate-never-used-secret` crash recovery), `D118` and `D122` (clickable Switchboard `/approvals/<id>` link and `--wait`).
- **Branch:** `feat/p1-d119-session-approvals` off `52b3c0a39` (`v0.1.192`)
- **Task Guidance:** `complete-design` (every domain boundary, storage shape, wire contract, authorization gate, refusal matrix, and proof seam is settled below; Implementer owns internal module decomposition, private helpers, and product tests within `<= 600` lines per `.rs` file).

---

## 1. Governing Outcome & Boundaries

1. **Extend Central's shared `D119` `durable_action_approvals` envelope (migration `0028`, ZERO table rebuild)** with two new closed `DurableActionKind` variants:
   - `SessionAdmission => "session_admission"` (admitting a directly opened interactive chat — Antigravity, Claude, Codex, Cursor — to Central with Person attribution).
   - `SessionFullAccess => "session_full_access"` (approval-gated YOLO create or running-session elevation into full-access mode, e.g. Claude `bypassPermissions`).
2. **Enforce the strict dual authorization gate (`Mac owner ∩ active D92 workspace member`):**
   - For BOTH `session_admission` and `session_full_access`, the ONLY Person who may approve or decline a pending request is the **enrolled Mac owner** (`login_machine_approvals.approved_by_person_id` where `machine_id = ? AND state = 'enrolled'` and `enrollment_id` matches) **WHO IS ALSO** an **active `D92` workspace member** with `WorkspacePermission::UseMachines` in `workspace_id`, presenting a **fresh second factor** (`caller.has_fresh_second_factor()`, within 900s) and unchanged active Sign-in floors.
   - Any other Person (non-owner Org Owner, non-owner Workspace Manager, removed workspace member, or Mac owner who is not an active `D92` member with `UseMachines` in `workspace_id`) is refused fail-closed.
3. **Retire unapproved `host.sock` auto-admit:**
   - `codex-router session admit` / `InteractiveSessionAdmissionService` no longer registers new interactive sessions directly with `SessionCreator::RouterOperator {}`.
   - New interactive admission raises a `session_admission` row on Central (`durable_action_approvals`, 15-minute expiry on Central's injected clock) and only completes `RegisterFleetSession` + `credentials.sqlite` write + `0600` Hop 1 bearer token issuance when presented with an approved, unconsumed `SessionApprovalId` via `SessionCreator::SessionAdmissionApproval { approval_id }`.
   - Central atomically marks `consumedAt = now`, writes `SessionApprovalConsumed` audit, and sets `actor_machine_sessions.created_by_person_id = decided_by_person_id` (using the existing `0028` column).
   - Already-admitted sessions under this Mac's active enrollment keep local re-admission / bearer token repair without requiring a new Central approval.
4. **Approval-gated YOLO (`session_full_access`):**
   - Unapproved `bypassPermissions` create (any caller) or non-OwnerSocket running-session mode elevation remains **fail-closed** (`FullAccessForbidden` / `AuthenticationRequired` / `WrongActor`), zero agent launch and zero mode change. Existing `D76` local `OwnerSocket` settings authority (`provider_full_access_refusal.rs`) is preserved when `full_access_approval_id` is `None`.
   - The Mac raises the request itself through a production entry: `codex-router session request-full-access --workspace <ws> (--create <operation-id> | --elevate <central-session-id> --session <id>) [--harness claude] [--note <text>] [--wait]` over `host.sock` (`OperatorRequest::RequestFullAccess`), which prints the approval id and the owner's Switchboard link.
   - When a request carries `full_access_approval_id: Option<SessionApprovalId>` (including via MCP `conversation_create` / `conversation_client`), Host calls Central's single-use `ConsumeSessionFullAccess` before launching or applying the mode change, naming the **execution workspace**: the workspace the prepared start registers in (create) or the running session's registered workspace (elevation). Central atomically verifies `approved`, `consumedAt IS NULL`, matching `(machine_id, enrollment_id)`, matching target **and matching workspace** (`ApprovalTargetMismatch` otherwise), active workspace allowance, unchanged Sign-in floor revisions (`org_revision == row.org_revision && person_revision == row.person_revision`), and approving Mac owner still holding `Mac owner ∩ active D92 member (UseMachines)`, then marks `consumedAt = now` and writes `SessionApprovalConsumed`. Replays or mismatched targets fail closed.
5. **Dual-host parity & Switchboard Web UI readiness:**
   - All Central RPCs work identically on **Tokio** and **Cloudflare Workerd** (proven by dual-host integration tests).
   - Person WS RPCs (`PersonSessionApprovalRpc`) are exported via Specta to `crates/central-link-protocol/contracts/workspace-governance.ts` so Switchboard Web UI can render one-click `session_admission` and `session_full_access` cards immediately.

---

## 2. Exact Storage & Domain Model Changes (Zero SQLite Table Rebuild)

### 2.1 `crates/workspace-ids`
- Add `SessionApprovalId` (canonical UUIDv7 identifier, same macro/trait pattern as `JoinRequestId`, exported with `specta::Type` under `wire-export`).

### 2.2 `crates/workspace-model/src/workspace_membership/stored_codes.rs`
- Extend `DurableActionKind`:
  - `WorkspaceJoin => "workspace_join"`
  - `SessionAdmission => "session_admission"`
  - `SessionFullAccess => "session_full_access"`
- Extend `GovernanceSubjectKind`:
  - `JoinRequest => "join_request"`
  - `OrgWorkspaceSettings => "org_workspace_settings"`
  - `SessionApproval => "session_approval"`
- Extend `GovernanceEventAction`:
  - Existing variants unchanged.
  - Add:
    - `SessionApprovalRequested => "session_approval_requested"`
    - `SessionApprovalApproved => "session_approval_approved"`
    - `SessionApprovalDeclined => "session_approval_declined"`
    - `SessionApprovalWithdrawn => "session_approval_withdrawn"`
    - `SessionApprovalExpired => "session_approval_expired"`
    - `SessionApprovalConsumed => "session_approval_consumed"`
- **CRITICAL GUARD in `crates/collaboration-central-core/src/workspace_governance_store/join_request_store.rs`:**
  - `read_join_request` MUST filter `WHERE approval_id=? AND kind='workspace_join'` and `decode_row` MUST verify `DurableActionKind::from_stored(code("kind")?) == Ok(DurableActionKind::WorkspaceJoin)` so `session_admission` / `session_full_access` rows never trigger a `corrupt` error on join-request endpoints.

### 2.3 `durable_action_approvals` Row Shape (Migration `0028` Table Unchanged)
- `approval_id`: `SessionApprovalId` (UUIDv7)
- `kind`: `"session_admission"` | `"session_full_access"`
- `workspace_id`: target `WorkspaceId`
- `requester_person_id`: enrolled Mac owner (`login_machine_approvals.approved_by_person_id` where `machine_id = ? AND state = 'enrolled'`)
- `requester_org_revision` / `requester_person_revision`: pinned from `signin_organization_authorization_floors` / `signin_person_authorization_floors` for `requester_person_id` at request time (must be `Active`; otherwise refuse fail-closed).
- `state`: reuses `JoinRequestState` stored codes (`pending` | `approved` | `declined` | `withdrawn` | `expired`). A session approval is never `superseded` (that state belongs to join requests); both the governance reader and the registration reader refuse a stored `superseded` session approval as corrupt.
- `resolution_reason`: reuses `JoinRequestResolution` stored codes (NULL iff `pending`)
- `decided_by_person_id` / `decided_at`: non-NULL iff decided by a Person (`approved` or `declined`)
- `expires_at`: `now + 15 minutes` (900 seconds, using Central's injected clock; never wall clock)
- `detail_json`: strict `#[serde(rename_all = "camelCase", deny_unknown_fields)]`:
  - `SessionAdmissionDetail`:
    - `machine_id: MachineId`
    - `enrollment_id: EnrollmentId`
    - `agent_session_id: SessionId`
    - `harness: HarnessKind`
    - `consumed_at: Option<Timestamp>` (always written as `null` or ISO timestamp)
  - `SessionFullAccessDetail`:
    - `machine_id: MachineId`
    - `enrollment_id: EnrollmentId`
    - `target: SessionFullAccessTarget` (`CreateSession { endpoint_id, operation_id, mode }` | `ElevateSession { central_session_id, agent_session_id, mode }`)
    - `requested_by_session_id: Option<CentralSessionId>`
    - `note: Option<JoinNote>`
    - `consumed_at: Option<Timestamp>`

---

## 3. Exact Wire Contracts (`central-link-protocol`, `fleet-identity-protocol`, `central-person-link`)

### 3.1 `crates/fleet-identity-protocol/src/session_lifecycle.rs`
- Add `SessionCreator::SessionAdmissionApproval { approval_id: SessionApprovalId }` (tagged `kind = "sessionAdmissionApproval"`).
- In `crates/fleet-actor-identity/src/session_register_service.rs` (and Central's `RegisterFleetSession` handler):
  - `RegisterMode::Initial {}` uses the approval once. Atomically inside the registration transaction: verify the `durable_action_approvals` row has `kind = 'session_admission'`, `state = 'approved'`, `consumedAt IS NULL`, is inside its 15-minute window, matches `(machine_id, enrollment_id, agent_session_id, workspace_id, harness)`, and its `decided_by_person_id` is STILL the enrolled Mac owner ∩ active `D92` member with `UseMachines`, standing active at the pinned Sign-in revisions.
  - Mark `consumedAt = now`, insert `SessionApprovalConsumed` governance event, and insert `actor_machine_sessions` with `created_by_person_id = Some(decided_by_person_id)`.
  - **`D95` crash recovery is kept:** when Central committed the initial registration but the Mac never saved the secret (a lost answer or a failed credential save), `RegisterMode::CrashRecovery {}` may name the same approval after it was used. It is accepted only under the same exact binding and live owner/member/revision gate, and only for a live session at that address that the approver created in the approved workspace whose secret is still unconfirmed; `D95`'s state machine then rotates that never-used secret. The approval is never consumed a second time, never admits another chat, and never rotates a secret the session has used. The Mac retries once in `CrashRecovery` when its initial register answers `AlreadyRegistered` or `AdmissionApprovalNotUsable`, so rerunning the same admission with the same `--approval-id` recovers.
  - The registration repository decodes the approval and the Sign-in floors with the same strict rules as Central's governance reader and Sign-in: revisions through `FloorRevision`, states through the floor state parsers, `decided_at` as a real timestamp; damage fails as corrupt.
  - Any mismatch, already-consumed, expired, declined, or revoked membership fails closed with a typed `RegisterSessionRefusal` (never registers).

### 3.2 Machine Link RPC (`CentralCall::SessionActionApproval`, wire name `"sessionActionApproval"`)
- `SessionActionApprovalOp`:
  - `RequestSessionAdmission { operation_id: RequestId, workspace_id: WorkspaceId, agent_session_id: SessionId, harness: HarnessKind }`
  - `RequestSessionFullAccess { operation_id: RequestId, workspace_id: WorkspaceId, target: SessionFullAccessTarget, requested_by_session_id: Option<CentralSessionId>, note: Option<JoinNote> }`
  - `CheckSessionActionApproval { approval_id: SessionApprovalId }`
  - `ConsumeSessionFullAccess { operation_id: RequestId, approval_id: SessionApprovalId, workspace_id: WorkspaceId, target: SessionFullAccessTarget }` (`workspace_id` is the execution workspace; it must equal the approved one)
- `SessionActionApprovalReply`:
  - `Pending { approval: SessionActionApprovalRecord }`
  - `Status { approval: SessionActionApprovalRecord }`
  - `Consumed { approval_id: SessionApprovalId, approved_by_person_id: PersonId, consumed_at: Timestamp }`
  - `Refused { reason: SessionActionApprovalRefusal }`
- `SessionActionApprovalRefusal`:
  - `MachineNotEnrolled`, `WorkspaceNotFound`, `WorkspaceArchived`, `WorkspaceNotAllowed`, `MachineOwnerNotMember`, `MachineOwnerStandingInactive`, `ApprovalNotFound`, `ApprovalNotApproved`, `ApprovalAlreadyConsumed`, `ApprovalTargetMismatch`, `ApprovalExpired`, `OperationConflict`.
- Idempotency: requesting `session_admission` when an unexpired `pending` row already exists for the same `(machine_id, enrollment_id, agent_session_id, workspace_id, harness)` returns that existing `Pending` row without creating a duplicate. Expired pending rows are closed (`expired` + `SystemClock` audit) before creating a new row.

### 3.3 Person Link RPC (`CentralCall::PersonSessionApproval`, wire name `"personSessionApproval"`)
- Add `PersonFrame::PersonSessionApproval` in `central-person-link` and route in `crates/collaboration-central-core/src/person_link_admission/workspace_governance.rs`.
- `PersonSessionApprovalOp`:
  - `ListMyMachineSessionApprovals { workspace_id: Option<WorkspaceId>, kind: Option<SessionApprovalKind>, after: Option<SessionApprovalCursor>, limit: PersonWorkspacePageLimit }`
  - `DecideSessionApproval { operation_id: RequestId, approval_id: SessionApprovalId, decision: JoinRequestDecision }`
  - `WithdrawSessionApproval { operation_id: RequestId, approval_id: SessionApprovalId }`
- `PersonSessionApprovalReply`:
  - `Page { approvals: Vec<SessionActionApprovalRecord>, next: Option<SessionApprovalCursor> }`
  - `Decided { approval: SessionActionApprovalRecord }`
  - `Withdrawn { approval_id: SessionApprovalId }`
  - `Refused { reason: PersonSessionApprovalRefusal }`
- `PersonSessionApprovalRefusal`:
  - `NotPermitted`, `SecondFactorRequired { within_seconds: NonZeroU32 }`, `NotMachineOwner`, `NotMember`, `WorkspaceArchived`, `ApprovalNotFound`, `ApprovalAlreadyTerminal`, `InvalidCursor`, `OperationConflict`.
- **Specta Export:** Register `PersonSessionApprovalOp`, `PersonSessionApprovalReply`, `SessionActionApprovalRecord`, `SessionApprovalKind`, `SessionFullAccessTarget`, and `SessionApprovalCursor` in `crates/central-link-protocol/src/person_link_rpc/workspace_governance_typescript_test.rs` and regenerate `crates/central-link-protocol/contracts/workspace-governance.ts` (`UPDATE_WORKSPACE_GOVERNANCE_TYPES=1`), keeping `workspace_governance_typescript_compile_test.rs` green!

---

## 4. Mac Host & CLI Changes

### 4.1 Retire Unapproved `host.sock` Auto-Admit
- Update `InteractiveAdmissionInput` (`switchboard-session-registration/src/interactive_session_admission.rs`), `OperatorRequest::AdmitSession`, and `codex-router session admit` CLI (`crates/codex-router-cli/src/session_command.rs`) to accept optional `--approval-id <SessionApprovalId>`.
- In `InteractiveSessionCredentials::admit`:
  - If the session already holds a valid local credential under this Mac's active enrollment, preserve local idempotent re-admission / bearer token file repair (no Central call needed).
  - If no local credential exists AND `approval_id` is `None`:
    - Call Central `SessionActionApprovalOp::RequestSessionAdmission` over the machine link.
    - Return a typed pending outcome (`InteractiveAdmissionOutcome::PendingApproval { approval_id, workspace_id, session_id, harness, expires_at }`) — write **ZERO** credential to `credentials.sqlite` and issue **ZERO** Hop 1 bearer token!
    - CLI prints the `approval_id`, the owner's clickable Switchboard link `https://auth.getagentswitchboard.com/approvals/<approval_id>` (`D118`, `D122`), and the instruction to re-run `codex-router session admit --workspace <ws> --approval-id <approval_id>` once approved (the pending record is also emitted under `--json`).
    - `--wait` (`D122`) keeps the command running: it reads the approval over `host.sock` (`OperatorRequest::CheckSessionApproval` → Central `CheckSessionActionApproval`) every 3 seconds on the CLI's one injected clock, within one absolute 16-minute deadline (the approval's 15-minute life plus a minute) that bounds every read and every pause, and once Central reports it `approved` it completes the admission with that id and writes the `0600` token; `declined`, `expired`, `withdrawn` or `used` admits nothing.
  - If `approval_id` is `Some(id)`:
    - Call `RegisterFleetSession` with `SessionCreator::SessionAdmissionApproval { approval_id: id }`.
    - Only on `Registered` save the sealed secret to `credentials.sqlite` and issue the `0600` Hop 1 bearer token file.
- NEVER silently fall back to `SessionCreator::RouterOperator {}` for interactive session admission!

### 4.2 Approval-Gated YOLO (`session_full_access`) on Host
- Add optional `#[serde(default, skip_serializing_if = "Option::is_none")] pub full_access_approval_id: Option<SessionApprovalId>` to `ConversationCreateRequest` and `ProviderSettingsSetRequest` (backwards-compatible optional field).
- In `provider_conversation_create.rs` and `provider_settings_control.rs`:
  - When a request targets a full-access mode (`is_full_access_mode(provider, mode)`):
    - If `full_access_approval_id` is `None` (and for running-session settings, if not `OwnerSocket`): keep existing fail-closed refusal (`FullAccessForbidden` / `AuthenticationRequired` / `WrongActor`).
    - If `full_access_approval_id` is `Some(approval_id)`: call Central `ConsumeSessionFullAccess` with the exact target (`CreateSession` or `ElevateSession`) and the execution workspace. ONLY if Central returns `Consumed` allow the full-access create or mode elevation; if Central refuses (not approved, expired, already consumed, wrong machine/enrollment/target/workspace, or owner no longer active `D92` member), refuse fail-closed BEFORE launching or mutating the provider! A start with no Central registration has no execution workspace and is refused.
  - **Settings authority stays in `collaboration-contracts` (`R004`):** `authorize_running_session_setting` takes `FullAccessApproval::{NotPresented, Presented}` and answers `SettingsDecision::{Apply, ApplyAfterApprovalUsed}`. An authorized actor (Owner, Parent or Delegate) presenting an approval for a full-access mode gets `ApplyAfterApprovalUsed`; without one only the Owner over `OwnerSocket` gets `Apply`. The actor is authorized first, so a caller who may not change the session never spends the owner's approval. The Host only uses the approval when told to. `full_access_mode(provider)` names each agent's one full-access mode (Claude `bypassPermissions`).

---

## 5. Decomposition, Quality & Proof Requirements

1. **File size:** Every new `.rs` file must stay `<= 600` lines, and `node verification/tooling/check-rust-file-size.ts` must pass (`0` errors). Pre-existing files already over 600 lines on `origin/main` (`52b3c0a39`) stay out of scope for splitting so long as they pass `check-rust-file-size.ts`.
2. **Cross-Mac remote create boundary:** `fullAccessApprovalId` is supported on same-Mac MCP `conversation_create` and refused explicitly at the MCP boundary when `targetMachineId` is set (cross-Mac `CreateRemoteSessionRequest` full-access approvals are a separate follow-up).
2. **No wall-clock testing:** All expiry (`15m`) and replay checks use Central's injected clock (`self.execution.now()`).
3. **Version bump:** Do NOT bump workspace version yet (or wait until pre-PR step once tests & review pass; remember to keep `provider_observation.schema.json` in sync if any protocol schema changes).
4. **Required Proof Suite:**
   - Unit tests for `DurableActionKind`, `SessionApprovalId`, `detail_json` strict decoding/corruption refusal, and `join_request_store` kind isolation (`session_admission` ID never breaks `WithdrawJoinRequest` / `DecideJoinRequest`).
   - **Dual-host Central integration tests (Tokio AND Cloudflare Workerd):**
     - `session_admission`: request -> pending -> list by Mac owner -> non-owner refused (`NotMachineOwner`) -> non-workspace-member Mac owner refused (`NotMember`) -> missing 2FA refused (`SecondFactorRequired`) -> Mac owner ∩ active `D92` member approves -> `RegisterFleetSession(SessionAdmissionApproval)` succeeds with `created_by_person_id = owner` -> replay fails closed -> expiry at `now + 15m` closes pending row.
     - `session_full_access`: request -> pending -> Mac owner ∩ active `D92` member approves -> `ConsumeSessionFullAccess` succeeds once -> replay fails closed -> wrong target / wrong machine / wrong execution workspace fails closed -> removed workspace member fails closed at decide and at consume.
     - `D95` recovery: an approved admission's initial registration committed and its answer lost -> the same approval in `CrashRecovery` recovers the same session with a new secret, stays used once, admits no other chat, and recovers nothing once the session has used its secret.
   - **Mac Host + CLI integration tests (`codex-router-host` & `codex-router-cli`):**
     - Unapproved `codex-router session admit` via `host.sock` returns `PendingApproval` and writes ZERO credentials / ZERO token file.
     - Approved `codex-router session admit --approval-id <id>` registers via `SessionAdmissionApproval`, writes `0600` token file, and works end-to-end on Hop 1 MCP.
     - `bypassPermissions` create and running-session elevation fail closed without approval, succeed once with approved `session_full_access` ID, and fail closed on replay.
     - The full production lifecycle: the Host's request entry raises the full-access approval, the owner approves, the served MCP `conversation_create` uses it once, and the Mac's status read reports it `used`.
     - A lost approved registration recovers on the Mac with the same `--approval-id`, while another chat is refused.
     - CLI: the printed Switchboard link; `--wait` finishing an approved admission and admitting nothing when declined or expired, on an injected clock; `request-full-access` parsing, link and `--wait`.
     - Corrupt stored approval and Sign-in floor rows are refused at the registration boundary.
   - **Specta TS export & compile check:** `central-link-protocol` `workspace_governance_typescript` + `workspace_governance_typescript_compile_test`.
   - **Architecture & cycle ratchet:** `cargo nextest run -p workspace-architecture-check --run-ignored only`.
