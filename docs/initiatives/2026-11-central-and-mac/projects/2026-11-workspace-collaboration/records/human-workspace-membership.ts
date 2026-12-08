import { defineNeed, defineRule, defineRealization, defineCheck } from '../design-sdk.generated.ts';

export default [
  defineNeed({
    id: 'N3',
    title: 'Multi-person workspaces enforce active Central membership on every human action',
    statement:
      'Org members hold Central-owned WorkspaceRole presets (workspace_manager, workspace_operator, and reserved workspace_member) resolved centrally to concrete WorkspacePermission checks, while Org Owners can discover unjoined workspaces and explicitly self-join with immediate D92 revocation.',
    governedBy: ['initiative/D17', 'initiative/D92', 'initiative/D106', 'initiative/D116', 'initiative/D123'],
  }),

  defineRule({
    id: 'R4',
    title: 'Central owns workspace_members, workspace_member_events, and the shared durable action approval envelope with UUIDv7 keys and Rust-validated enums',
    statement:
      'Migration 0028 stores workspace_members (with Rust-validated WorkspaceRole = workspace_manager | workspace_operator | reserved workspace_member resolved centrally to WorkspacePermission and monotonic membership_generation), internal workspace_member_events, and the shared durable Central action approval envelope for workspace_join (strictly separate from live approval_lifecycle_requests per D119), with UUIDv7 keys and zero SQL enum CHECKs so corrupt rows fail loudly in Rust.',
    governedBy: ['initiative/D17', 'initiative/D92', 'initiative/D116', 'initiative/D119', 'initiative/D123', 'D3', 'D4'],
    serves: ['N3'],
  }),

  defineRule({
    id: 'R5',
    title: 'Active workspace membership and explicit Owner-witness separation gate every Person-facing workspace path',
    statement:
      'Central enforces active workspace_members (and membership_generation) across every Person-facing path including ListOrganizationMachines and CreateSession registration, migrates Owner witnesses to JoinAnyWorkspace with fail-closed mixed-version rollout, and fences revoked reattachments across re-add.',
    governedBy: ['initiative/D92', 'initiative/D116', 'D3', 'D5'],
    serves: ['N3'],
  }),

  defineRule({
    id: 'R6',
    title: 'Creator auto-enrollment on fresh create, archived-workspace guards, and explicit audited Org Owner self-join',
    statement:
      'Fresh workspace creation atomically enrolls the creator as Workspace Manager (never on replay), archived workspaces refuse new joins/adds, unjoined Org Owners gain access only via audited JoinWorkspaceAsOwner with 900s 2FA, and pre-0028 workspaces get zero SQL backfill.',
    governedBy: ['initiative/D116', 'D3', 'D4'],
    serves: ['N3'],
  }),

  defineRule({
    id: 'R7',
    title: 'Workspace Manager mutations validate org-active targets, preserve a last org-active manager, and enforce caller-first 24h replay',
    statement:
      'Active Workspace Managers mutate membership with 900s 2FA after org-floor target validation, members leave voluntarily without 2FA with exact caller-bound Left lost-reply recovery, Central checks caller authority first and blocks leaving zero org-active managers.',
    governedBy: ['initiative/D116', 'D4', 'D5'],
    serves: ['N3'],
  }),

  defineRule({
    id: 'R8',
    title: 'Directory and machine visibility hide unjoined workspaces from non-owners behind closed typed wire contracts',
    statement:
      'ListOrganizationWorkspaces (via OrganizationWorkspaceListEntry) and ListOrganizationMachines filter unjoined workspaces before pagination/wire-budgeting for non-owners, LookupOrganizationWorkspace returns Absent on hidden workspaces, and WorkspaceMembershipRpc uses closed camelCase payloads and workspace-scoped cursors.',
    governedBy: ['initiative/D92', 'initiative/D116', 'D3', 'D5'],
    serves: ['N3'],
  }),

  defineRule({
    id: 'R9',
    title: 'Live agent approvals enforce workspace provenance, durable action requests use the shared Central envelope, and unused unproven_call is retired',
    statement:
      'Live provider approvals and questions stay in approval_lifecycle_requests and require authoritative machine_session provenance (D119), unused unproven_call is retired after M2 Release 1a + DEL-15 land (D120), durable Central action requests (workspace_join in 0028, session_join in D118) use the shared durable Central approval envelope (D119), live WorkspacePermission checks gate both replay paths and RecordOwnerDecision (returning NotFound on hidden), and bot approvals stay readable via WorkspaceBotRpc.',
    governedBy: ['initiative/D92', 'initiative/D116', 'initiative/D119', 'initiative/D120', 'initiative/D123', 'D3', 'D5'],
    serves: ['N3'],
  }),

  defineRealization({
    id: 'M3',
    title: 'Central migration 0028 (workspace_members, shared durable action approval envelope), WorkspaceRole->WorkspacePermission resolver, and strict Rust codecs',
    statement:
      'Add Central migration 0028 creating workspace_members (WorkspaceRole = workspace_manager | workspace_operator | reserved workspace_member with one central WorkspaceRole -> WorkspacePermissionSet resolver per D123 and internal validated MembershipGeneration from 1 to MAX_SAFE_INTEGER), workspace_member_events, the shared durable Central action approval envelope for workspace_join (D119), and nullable authorized_membership_generation, decoding rows in Rust before eligibility and failing corrupt on invalid values.',
    realizes: ['R4'],
  }),

  defineRealization({
    id: 'M4',
    title: 'Paired Sign-in three-role grant matrix, Central-first exclusion activation gate, and Owner-witness migration',
    statement:
      'Add FleetPermission::JoinAnyWorkspace paired with Sign-in three-role grants activated only after zero 0027 Central instances serve (using monotonic floor revisions to invalidate old attachments and 0028-aware Central recovery), migrating Owner witnesses off DecideApproval.',
    realizes: ['R5', 'R6'],
  }),

  defineRealization({
    id: 'M5',
    title: 'Closed WorkspaceMembershipRpc payloads, hidden/missing equivalence, creator enrollment, and Left replay',
    statement:
      'Add closed WorkspaceMembershipRpc payloads/cursors across Person WS, CLI, and Specta (returning NotMember for hidden and unknown workspaces on membership-gated calls), wire fresh-create enrollment with committed_write_reply, enforce archived/target/last-manager guards, and allow caller-bound Left replay.',
    realizes: ['R6', 'R7', 'R8'],
  }),

  defineRealization({
    id: 'M6',
    title: 'Active-membership, incarnation, and Owner-standing enforcement across all Person paths',
    statement:
      'Enforce live workspace_members across List/LookupOrganizationWorkspace, ListOrganizationMachines, WorkspaceCollaborationRpc, WorkspaceBotRpc, SetMachineWorkspaceAllowance, AuthorizeSessionReattachment replay + claim generation checks, and CreateSession registration (binding person, generation, floor revisions, and deadline).',
    realizes: ['R5', 'R8'],
  }),

  defineRealization({
    id: 'M7',
    title: 'Workspace-scoped fleet-approvals queries, shared durable action envelope, unproven_call retirement, and no-disclosure RecordOwnerDecision guard',
    statement:
      'Route live provider approvals via machine_session provenance (retiring unused unproven_call per D120), route workspace_join through the shared durable Central action approval envelope (D119), check concrete WorkspacePermission variants (D123), filter 100-row approval pages before lookahead, gate both decide/replay paths, and return NotFound for hidden RecordOwnerDecision.',
    realizes: ['R5', 'R9'],
  }),

  defineCheck({
    id: 'V3',
    title: 'Create atomicity, mixed-version safety, applying-time CreateSession/reattach incarnation fencing, and manager races',
    statement:
      'Dual-host Tokio and Cloudflare Workerd tests prove atomic create enrollment, mixed-version non-Owner refusal, applying-time CreateSession and re-add-resistant reattach fencing, and LastWorkspaceManager vs mutual-removal ordering.',
    journey: 'verification.html#del-04',
    unverified:
      'Planned — unbuilt on main (6766fecb1). Local dual-host proof uses test-issued Sign-in attachments; rollout evidence that Phase 2 Sign-in grant activation is withheld until zero 0027 Central serving instances remain, browser UI, and hosted migration remain separate operational proofs.',
    cases: [
      {
        given: 'an Org Manager creating Workspace W (positive), a forced rollback fault, an identical operation_id replay, AND the new Owner-witness & monotonic revision-fence checks (non-Owner token holding DecideApproval targeting Owner-only CreateSession, AuthorizeSessionReattachment, and RecordOwnerDecision, plus a monotonic floor-revision bump invalidating a pre-cutover attachment)',
        expect:
          'fresh create atomically commits directory + active workspace_manager + created event; forced rollback leaves zero partial rows; replay returns retained workspace without duplicate events and AnswerLost stays retryable; new Central refuses non-Owner DecideApproval on all three Owner-only paths and monotonic floor revision bump forces reconnect on stale attachments (rejects split create, broadened Owner authority, or surviving pre-cutover attachments)',
      },
      {
        given: 'an otherwise-authorized joined Org Owner who (a) dispatches Person CreateSession and loses EITHER workspace membership OR Owner org/person floor standing (while remaining an active workspace member at the same generation) BEFORE Mac registration consumes the grant, and (b) issues AuthorizeSessionReattachment for active session S, is removed and re-added (bumped membership_generation) — plus a migrated pre-0028 authorization with NULL generation — and retries BOTH AuthorizeSessionReattachment operation_id replay AND Mac B ReattachSession claim',
        expect:
          'positive controls succeed before change; in (a) SessionService::register_with_grants_staged refuses registration at the applying boundary for both workspace removal and Owner-standing loss without holding the turn across CallMac; in (b) BOTH AuthorizeSessionReattachment replay (NotPermitted, requiring a fresh operation_id) AND ReattachSession claim (OwnerStandingChanged) refuse stale-generation and migrated-NULL authorizations while session S stays Active on Central (rejects pre-dispatch-only checks, omitted Owner floor recheck, or returning unusable retained handles)',
      },
      {
        given: 'three separate per-surface post-removal write and replay cases on BOTH Tokio and Workerd — (1) WorkspaceCollaborationRpc, (2) WorkspaceBotRpc, and (3) SetMachineWorkspaceAllowance — where an otherwise-authorized active WorkspaceManager establishes a successful write and exact replay, loses workspace membership in W while retaining all org permissions, and then submits BOTH a fresh write AND an exact operation_id replay (plus unrelated Workspace C positive control)',
        expect:
          'pre-removal write and exact replay succeed on each surface; after removal from W, EVERY surface refuses BOTH the fresh write AND the exact replay before retained-result disclosure with zero state mutation on owning-store readback while unrelated Workspace C continues working (rejects omitting live membership or retained-replay gates on any of the three surfaces)',
      },
      {
        given: 'two competing active Workspace Managers racing LeaveWorkspace (or self-demotion) AND a separate race where Manager A and Manager B issue mutual RemoveMember concurrently on both Tokio and Workerd',
        expect:
          'competing self-leaves serialize under the org turn so the first succeeds and the second fails LastWorkspaceManager; mutual removals serialize so the first succeeds and the second fails caller authorization (NotMember) BEFORE the last-manager count (rejects non-atomic counts or target-before-caller ordering)',
      },
    ],
    checks: ['R4', 'R5', 'R6', 'R7'],
  }),

  defineCheck({
    id: 'V4',
    title: '100-row approval pagination, dual replay & RecordOwnerDecision equivalence, provenance corruption, and bot read isolation',
    statement:
      'Dual-host Tokio and Cloudflare Workerd tests prove 100-row interleaved approval pagination, joined-Owner RecordOwnerDecision NotFound equivalence, retained-only replay revocation without DecideApproval, corrupt provenance detection, and WorkspaceBotRpc read isolation.',
    journey: 'verification.html#del-04',
    unverified: 'Planned — unbuilt on main (6766fecb1). Dual-host local proof only; live browser approval UI verified separately.',
    cases: [
      {
        given: 'at least 101 visible machine_session approvals in joined Workspace A (e.g. 105 A rows) interleaved with 40 hidden approvals in unjoined Workspace B crossing the real fixed 100-row Person page boundary (with unproven_call retired per D120), walked by a Member with DecideApproval and an unjoined Org Owner (with mid-walk removal before page 2)',
        expect:
          'joined Member receives exact 100 Workspace A rows on page 1 with accurate next cursor, receives the remaining 5 Workspace A rows on page 2 (or zero after mid-walk removal), decides Workspace A without 2FA, and never sees Workspace B; unjoined Org Owner sees zero Workspace B rows until JoinWorkspaceAsOwner on Workspace B (rejects post-page filtering or truncated visible continuation)',
      },
      {
        given: 'three separate otherwise-authorized live-attachment cases: (1) joined Member WITH DecideApproval proving decide_person_request retained replay succeeds before removal and fails body NotVisible after removal; (2) joined Member WITHOUT DecideApproval proving replay_person_decision retained-only retry succeeds before removal and fails link NotPermitted after removal; and (3) joined Org Owner proving RecordOwnerDecision read/record/replay succeeds before removal and returns byte-identical body NotFound for both hidden and missing proposals after removal',
        expect:
          'all three pre-removal controls succeed on their distinct dispatch paths; all three post-removal retries refuse before conflict or disclosure with zero mutation to decision or delivery-debt state and preserved Workspace-before-Central turn order (rejects leaked retained receipts, untested replay branch, or proposal existence disclosure)',
      },
      {
        given: 'a machine_session lifecycle row missing its approval_requests provenance row, and a Workspace Bot approval in workspace_bot_approval_requests',
        expect:
          'missing provenance on machine_session fails loudly with corrupt(...); Workspace Bot approvals are readable solely via WorkspaceBotRpc by active members of bot.workspace_id and hidden from unjoined callers (rejects null-provenance fallback or leaked bot approvals)',
      },
    ],
    checks: ['R5', 'R9'],
  }),

  defineCheck({
    id: 'V5',
    title: 'Directory & machine allowance scoping, closed WorkspaceMembershipRpc payloads, wrong-workspace cursors, and Specta parity',
    statement:
      'Dual-host tests verify interleaved ListOrganizationWorkspaces, ListOrganizationMachines allowance filtering before wire budget, Absent on hidden Lookup, closed camelCase payloads, and wrong-workspace cursor rejection across Person WS, CLI, and Specta.',
    journey: 'verification.html#del-04',
    unverified: 'Planned — unbuilt on main (6766fecb1).',
    cases: [
      {
        given: 'an org with interleaved joined/unjoined workspaces across multiple pages (mid-walk removal) AND enrolled machines holding one joined Workspace A allowance plus enough large-named unjoined Workspace B allowances to exceed MACHINE_PAGE_BODY_BUDGET_BYTES if counted before filtering',
        expect:
          'Member ListOrganizationWorkspaces returns full active-only pages; Member ListOrganizationMachines projects ONLY Workspace A in allowedWorkspaces AND fits all expected machine IDs with exact next cursor on page 1 (proving hidden allowances were stripped BEFORE wire-budget sizing) while Org Owner sees the budgeted full page; LookupOrganizationWorkspace returns byte-identical Absent for missing and hidden IDs (rejects post-budget filtering, machine-list workspace leaks, or post-limit filtering)',
      },
      {
        given: 'exact WorkspaceMembershipRpc JSON requests/replies (AddMember -> Member, RemoveMember -> Removed, LeaveWorkspace -> Left, ListMembers -> MembersPage, and every closed refusal variant including SecondFactorRequired.withinSeconds) serialized across Person WS, CLI, and Specta',
        expect:
          'every request, reply, WorkspaceMemberRecord, MembershipCursor, and refusal round-trips identically in camelCase with deny_unknown_fields across Rust, CLI, and TypeScript Specta bindings (rejects ambiguous RemoveMember replies or snake_case leakage)',
      },
      {
        given: 'ListMembers walked with limit = 2 across 5 members (mid-walk removal), a MembershipCursor from Workspace A supplied to Workspace B, and an unjoined caller (non-Owner or unjoined Org Owner) invoking AddMember, UpdateMemberRole, RemoveMember, LeaveWorkspace, and ListMembers on BOTH a hidden existing workspace ID and a non-existent workspace ID (including archived hidden workspaces)',
        expect:
          'active member walks deterministic membership_id ASC pages; wrong-workspace cursor returns InvalidCursor; unjoined callers receive byte-identical NotMember for BOTH hidden existing (including archived) and non-existent workspace IDs across all membership-gated calls, while WorkspaceNotFound is emitted only on JoinWorkspaceAsOwner for missing workspaces (rejects workspace-existence disclosure via NotMember vs WorkspaceNotFound or cursor/archived leaks)',
      },
    ],
    checks: ['R8'],
  }),

  defineCheck({
    id: 'V6',
    title: 'Production-history 0027->0028 upgrade, corrupt decoding, target/archived/2FA/re-add/Left-replay & 24h boundaries',
    statement:
      'Dual-host tests reopen a real production-history 0001..=0027 store onto 0028, proving explicit Owner adoption, Rust corruption checks, target/archived/2FA/re-add transitions, caller-bound Left lost-reply replay, and exact 24h expiry boundaries.',
    journey: 'verification.html#del-04',
    unverified: 'Planned — unbuilt on main (6766fecb1). Hosted Cloudflare production migration and live Sign-in cutover verified separately.',
    cases: [
      {
        given: 'a real production-history 0001..=0027 Central store containing existing workspaces reopened onto 0001..=0028 on both Tokio and Workerd, plus corrupt role/state/added_via/removal-pair rows and out-of-range (0, -1, > MAX_SAFE_INTEGER) or exhausted (MAX_SAFE_INTEGER) MembershipGeneration rows',
        expect:
          '0028 applies cleanly with zero guessed backfill; pre-0028 workspaces fail closed until an Org Owner adopts each via JoinWorkspaceAsOwner; scoped reads decode stored rows and internal MembershipGeneration before eligibility and fail loudly with corrupt(...) on invalid values and fail closed on generation exhaustion (rejects backfill heuristics, silent SQL filtering, or unchecked integer overflow)',
      },
      {
        given: 'AddMember/UpdateMemberRole on unknown/inactive/cross-org targets, UpdateMemberRole/RemoveMember on absent or already-removed targets, AddMember/UpdateMemberRole/JoinWorkspaceAsOwner on an archived workspace vs LeaveWorkspace/RemoveMember/ListMembers on an archived workspace, and admin writes without 900s 2FA vs LeaveWorkspace without 2FA',
        expect:
          'unknown/inactive/cross-org targets return TargetPersonInactive; absent/removed Update/Remove targets return TargetNotMember; archived workspaces refuse Add/Update/Join with WorkspaceArchived while allowing Leave/Remove/List; admin writes without 900s 2FA return SecondFactorRequired while LeaveWorkspace succeeds without 2FA (rejects missing target/archived/2FA checks)',
      },
      {
        given: 'a LeaveWorkspace commit whose reply is lost, followed by (a) exact same-caller same-operation_id same-workspace retry at 23h59m59s, (b) changed-intent retry with the same operation_id, (c) exact retry at 24h00m00s, and (d) an active Manager replaying a non-Leave write before vs after removal',
        expect:
          'exact LeaveWorkspace retry within < 24h returns the caller-bound Left { workspaceId, personId } receipt with zero workspace data or new effect; changed-intent retry after leave returns NotMember (never OperationConflict); exact 24h00m00s boundary expires; non-Leave replays remain strictly refused NotMember after removal (rejects stranded lost Leave replies or weakened post-removal revocation)',
      },
    ],
    checks: ['R4', 'R6', 'R7'],
  }),
];
