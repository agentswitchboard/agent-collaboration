import { defineRuling, defineChoice } from './design-sdk.generated.ts';

export default [
  defineRuling({
    id: 'D1',
    title: 'Bilateral workspace collaboration (Proposed -> Active -> Revoked) with O(1) shared-thread index and three-checkpoint enforcement',
    sources: [
      {
        href: '../../work-logs/worklog-2026-11-28.html#workspace-collaboration-D1',
        excerpt: 'workspace_collaborations',
      },
    ],
    statement: 'Cross-workspace collaboration uses a bilateral workspace_collaborations state-machine-core table (Proposed -> Active -> Revoked) requiring both workspaces to approve. The scoped default covers cross-workspace DMs and shared or invited threads while keeping internal projects and work logs private unless invited. CentralObject maintains an O(1) workspace_shared_threads discovery index and enforces live allowance plus live bilateral collaboration at all three checkpoints: direct_send_requests enqueue, workspace_drain notice fanout, and mail_delivery_authority delivery.',
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-accepted',
      decidedOn: '2026-11-28',
      source: {
        href: '../../work-logs/worklog-2026-11-28.html#workspace-collaboration-D1',
        excerpt: 'workspace_collaborations',
      },
    },
  }),
  defineRuling({
    id: 'D2',
    title: 'Separated four-subtype actor_identities model (persons, machine sessions, Switchboard bots, external bots)',
    sources: [
      {
        href: '../../work-logs/worklog-2026-11-28.html#workspace-collaboration-D2',
        excerpt: 'actor_switchboard_bots',
      },
    ],
    statement: 'actor_identities separates four distinct subtypes: actor_persons (person_id), actor_machine_sessions (machine_id, workspace_id NOT NULL), actor_switchboard_bots (Pi durable harness / OSS harness, bot_id, workspace_id NOT NULL — strictly one home workspace, bot sessions stay internal to the bot, obeying the exact same workspace boundary and bilateral W <-> W2 rule as actor_machine_sessions), and actor_external_bots (separate webhook/connector adapter system such as grokbot, external_bot_id, no home workspace, explicit external_bot_workspace_grants, webhook plumbing strictly outside Central\'s pure workspace-rules — scoped as its own later deliverable).',
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-accepted',
      decidedOn: '2026-11-28',
      source: {
        href: '../../work-logs/worklog-2026-11-28.html#workspace-collaboration-D2',
        excerpt: 'actor_switchboard_bots',
      },
    },
  }),
  defineChoice({
    id: 'D3',
    title: 'Paired Sign-in three-role grant matrix, FleetPermission::JoinAnyWorkspace, and Owner-witness migration',
    question:
      'How should Sign-in org permissions and Central Owner-only witnesses evolve to support D116 three-role org grants without broadening Owner-only authority?',
    options: [
      {
        id: 'paired-three-role-and-owner-witness',
        title:
          'Paired three-role Sign-in grant matrix (owner + JoinAnyWorkspace, manager, member with ViewOrganization + DecideApproval) AND migrate retained Owner-only witnesses (AuthorizeSessionReattachment, Person CreateSession, RecordOwnerDecision) from DecideApproval to JoinAnyWorkspace',
      },
      {
        id: 'join-any-only-no-member-grants',
        title: 'Add JoinAnyWorkspace only and leave Sign-in member grants empty',
      },
      {
        id: 'issue-decide-approval-without-witness-change',
        title: 'Issue DecideApproval to Members without migrating Central Owner-only witnesses off DecideApproval',
      },
    ],
    recommended: {
      option: 'paired-three-role-and-owner-witness',
      by: { alias: 'mac-lead', role: 'lead' },
    },
    authority: {
      state: 'agent-decided',
      by: { alias: 'mac-lead', role: 'lead' },
      weight: 'design',
      chosen: 'paired-three-role-and-owner-witness',
      decision:
        'Treat the Sign-in three-role grant matrix (owner: all existing org grants + JoinAnyWorkspace; manager: ViewOrganization, CreateWorkspace, DecideApproval, AllowMachine, WithdrawMachine; member: ViewOrganization, DecideApproval) as a strict two-phase rollout: (Phase 1) deploy new 0028-aware Central enforcing JoinAnyWorkspace on AuthorizeSessionReattachment, Person CreateSession, and RecordOwnerDecision plus workspace_members across ALL serving Central instances until zero 0027 instances remain serving; (Phase 2) only after all 0027 serving instances are excluded, activate the Sign-in three-role grant set and advance the monotonic org floor revision to invalidate prior attachments. Because SQLx/Workerd refuses unknown applied migration versions (VersionMissing), post-0028 recovery keeps a 0028-aware Central binary and reverts Sign-in non-Owner grants + monotonic floor revision rather than rolling back in place to the 0027 binary. PersonSocketAttachment continues carrying permissions, revisions, expiry, and optional second factor while Central reads live floors separately.',
      rationale:
        'At 6766fecb1, Sign-in only defines owner and empty member, and Central uses DecideApproval as the Owner witness on three Owner-only paths. Migrating those witnesses to JoinAnyWorkspace makes D116 sound with zero privilege escalation.',
      decidedOn: '2026-12-05',
      sourceKind: 'author',
    },
  }),
  defineChoice({
    id: 'D4',
    title: 'Last org-active Workspace Manager protection and explicit Owner adoption for pre-0028 workspaces (zero SQL backfill)',
    question:
      'How should Central prevent orphaned workspaces and handle pre-0028 workspaces during migration 0028 cutover?',
    options: [
      {
        id: 'last-org-active-manager-and-explicit-adoption',
        title:
          'Block leaving zero active workspace_managers with an active org floor (checking live caller authority first) + zero SQL backfill with explicit Owner adoption via JoinWorkspaceAsOwner',
      },
      {
        id: 'heuristic-sql-backfill-in-0028',
        title: 'Backfill pre-0028 workspaces inside migration 0028 using signin_change_records heuristics',
      },
    ],
    recommended: {
      option: 'last-org-active-manager-and-explicit-adoption',
      by: { alias: 'mac-lead', role: 'lead' },
    },
    authority: {
      state: 'agent-decided',
      by: { alias: 'mac-lead', role: 'lead' },
      weight: 'design',
      chosen: 'last-org-active-manager-and-explicit-adoption',
      decision:
        'Block any demotion or removal that would leave zero active workspace_managers with an active org floor (LastWorkspaceManager), ordering live caller authority before target/count inspection so mutual removals fail caller auth before LastWorkspaceManager; perform zero guessed SQL backfill for pre-0028 workspaces and document explicitly that existing workspaces stay closed to human callers until the paired Sign-in release issues JoinAnyWorkspace and an Org Owner adopts each workspace via JoinWorkspaceAsOwner (added_via = owner_self_join).',
      rationale:
        'Central does not store historical Sign-in role assignments; explicit Owner adoption guarantees verified provenance and avoids granting access to stale or demoted accounts.',
      decidedOn: '2026-12-05',
      sourceKind: 'author',
    },
  }),
  defineChoice({
    id: 'D5',
    title: '900s 2FA on admin writes only, separate bot vs session-free unproven_call approvals, and list-specific directory projection',
    question:
      'Which operations require 900s 2FA, how should bot vs session-free unproven_call approvals route, and how should ListOrganizationWorkspaces expose caller membership?',
    options: [
      {
        id: 'admin-2fa-separate-bot-list-entry',
        title:
          'Keep 900s 2FA on admin writes only (none on LeaveWorkspace or ordinary approval decisions), gate bot approvals at WorkspaceBotRpc and route only session-free unproven_call to JoinAnyWorkspace + DecideApproval, and add a list-specific OrganizationWorkspaceListEntry',
      },
      {
        id: 'mutate-shared-workspace-struct-and-2fa-all',
        title:
          'Add caller_membership directly to shared OrganizationWorkspace (changing Create/Lookup replies) and require 2FA on LeaveWorkspace and approval decisions',
      },
    ],
    recommended: {
      option: 'admin-2fa-separate-bot-list-entry',
      by: { alias: 'mac-lead', role: 'lead' },
    },
    authority: {
      state: 'agent-decided',
      by: { alias: 'mac-lead', role: 'lead' },
      weight: 'design',
      chosen: 'admin-2fa-separate-bot-list-entry',
      decision:
        'Reuse Central’s existing 900-second fresh-2FA rule on admin mutations only (no 2FA on voluntary LeaveWorkspace or ordinary Person approval decisions); keep Workspace Bot approvals readable solely at WorkspaceBotRpc rather than Person approval lifecycle queries; route provider approvals through their machine_session approval_requests provenance row and route only validated parked unproven_call rows (holder_session_id IS NULL and zero runtime provenance) to JoinAnyWorkspace + DecideApproval (treating an unproven_call with a holder or provenance as corrupt); and use OrganizationWorkspaceListEntry { workspace, caller_membership } solely on ListOrganizationWorkspaces while filtering ListOrganizationMachines allowedWorkspaces before wire-budgeting so CreateOrganizationWorkspace and LookupOrganizationWorkspace wire payloads remain unchanged.',
      rationale:
        'Matches existing Central 2FA ergonomics, matches live fleet-approvals and workspace_bot_store table layouts without fake joins, and preserves strict deny_unknown_fields Create/Lookup decoders.',
      decidedOn: '2026-12-05',
      sourceKind: 'author',
    },
  }),
  defineChoice({
    id: 'D6',
    title: 'Spec the complete Org + Workspace Data & Access model properly before coding DEL-04 (no piecemeal split)',
    question:
      'Review 6f8967cb specifies that an Organization Manager can discover unjoined workspaces, ask to join them when not already a manager, and edit org-level workspace settings (while Organization Members only see workspaces they are invited to). Should we ship DEL-04 in pieces now and bolt those on later, or spec the complete Data & Access model properly before coding?',
    options: [
      {
        id: 'ship-del04-now-followup-org-manager-with-d118',
        title: 'Ship DEL-04 in pieces now (Org Owner self-join + Creator auto-Manager + Member isolation) and add Org Manager discovery, org-level settings, and ask-to-join later',
      },
      {
        id: 'spec-complete-data-and-access-before-coding',
        title: 'Stop piecemeal splitting — write and review the complete Org + Workspace Data & Access specification (discovery, org-level settings, ask-to-join, and isolation across Sign-in & Central) before coding DEL-04',
      },
    ],
    recommended: {
      option: 'ship-del04-now-followup-org-manager-with-d118',
      by: { alias: 'mac-lead', role: 'lead' },
    },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-words',
      decidedOn: '2026-12-05',
      chosen: 'spec-complete-data-and-access-before-coding',
      decision:
        'Do not ship Workspace Collaboration in piecemeal splits: hold DEL-04 implementation until the complete Org + Workspace Data & Access specification across Sign-in and Central (covering Org Owner/Manager/Member workspace discovery, org-level workspace settings, ask-to-join requests, and member isolation) is properly written and passes design review.',
      source: {
        href: '../../decisions-2026-12-05-owner-review.html#D6-answer',
        excerpt: 'thsi need sto be spect out rpperly this invovles data and access i canthayve you slop this togeter in peices',
        verbatim: true,
      },
    },
  }),
  defineRuling({
    id: 'D7',
    title: 'Treat all workspace members as active actors who influence the system and agents',
    sources: [
      {
        href: '../../decisions-2026-12-05-owner-review.html#D7-answer',
        excerpt: 'we shoukdl assume in a workspace all memebers in a workspace are actors who influece the system and agents',
        verbatim: true,
      },
    ],
    statement:
      'In a Switchboard workspace, assume all admitted members (humans, workspace bots, and machine sessions) are active actors who influence the system and its agents. Workspace membership admission is the primary trust boundary, and the complete Data & Access specification (D6) must model member interactions with agents, sessions, threads, approvals, and machine scope together rather than treating workspace members as passive read-only viewers.',
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-words',
      decidedOn: '2026-12-05',
      source: {
        href: '../../decisions-2026-12-05-owner-review.html#D7-answer',
        excerpt: 'we shoukdl assume in a workspace all memebers in a workspace are actors who influece the system and agents',
        verbatim: true,
      },
    },
  }),
  defineChoice({
    id: 'D8',
    title: 'Machine workspace allowances: org hardware trust plus emergency kill-switch vs workspace-local allowance',
    question:
      'When an Org Member is promoted to Workspace Manager of a workspace, should attaching a company Mac or VM to that workspace still require org-level AllowMachine (Org Owner/Org Manager), or should any Workspace Manager be able to bind any org machine?',
    options: [
      {
        id: 'org-hardware-trust-plus-kill-switch',
        title:
          'Option A (Recommended): Adding a machine requires BOTH org AllowMachine (Org Owner/Org Manager) AND active Workspace Manager; Org Owner/Org Manager may withdraw a machine from any workspace as an emergency kill-switch without joining',
      },
      {
        id: 'any-workspace-manager-binds-any-machine',
        title:
          'Option B: Any active Workspace Manager may attach or detach any enrolled org machine to their workspace without org-level AllowMachine',
      },
    ],
    recommended: {
      option: 'org-hardware-trust-plus-kill-switch',
      by: { alias: 'mac-lead', role: 'lead' },
    },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-accepted',
      decidedOn: '2026-12-06',
      chosen: 'org-hardware-trust-plus-kill-switch',
      decision:
        'Settled per Owner Review 2302cece (initiative/D126): attaching an enrolled machine to a workspace requires BOTH org-level AllowMachine (Org Owner/Org Manager) AND active Workspace Manager, while Org Owner/Org Manager retains an unjoined emergency kill-switch to withdraw a machine from any workspace.',
      source: {
        href: '../../decisions-2026-12-06-non-m3-owner-review.html#q3',
        excerpt: 'Option A (initiative/D126, Owner Review 2302cece)',
      },
    },
  }),
  defineChoice({
    id: 'D9',
    title: 'Unjoined Org Manager workspace settings boundary',
    question:
      'Which workspace settings may an unjoined Org Manager edit without becoming an admitted workspace member?',
    options: [
      {
        id: 'directory-and-lifecycle-metadata-only',
        title:
          'Option A (Recommended): Directory & lifecycle metadata only (name, description, archive/unarchive) plus Ask-to-Join — zero private content or member/bot/collaboration mutations without joining (machine withdrawal stays governed independently by D8)',
      },
      {
        id: 'metadata-plus-roster-and-bots-without-joining',
        title:
          'Option B: Directory metadata plus workspace member roster and bot management without joining (note: explicitly relaxes DA-R2 zero-unjoined-content privacy boundary)',
      },
    ],
    recommended: {
      option: 'directory-and-lifecycle-metadata-only',
      by: { alias: 'mac-lead', role: 'lead' },
    },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-accepted',
      decidedOn: '2026-12-06',
      chosen: 'directory-and-lifecycle-metadata-only',
      decision:
        'Settled per Owner Review 2302cece (initiative/D126): an unjoined Org Manager may edit only directory and lifecycle metadata (name, description, archive/unarchive) and submit Ask-to-Join requests, with zero access to private workspace content or member/bot/collaboration mutations without joining.',
      source: {
        href: '../../decisions-2026-12-06-non-m3-owner-review.html#q4',
        excerpt: 'Option A (initiative/D126, Owner Review 2302cece)',
      },
    },
  }),
  defineChoice({
    id: 'D10',
    title: 'Cross-member destructive session removal inside a workspace under D7',
    question:
      'Under D7 every active Workspace Member can start, read, prompt, steer, and approve workspace agents. Who may hard-remove or terminate another member’s live session (RemoveSession)?',
    options: [
      {
        id: 'creator-or-workspace-manager',
        title:
          'Option A (Recommended): The session’s own durable creator OR an active joined Workspace Manager (no unjoined admin override; legacy Operator-created rows require an active Workspace Manager)',
      },
      {
        id: 'any-active-workspace-member',
        title:
          'Option B: Any active Workspace Member may hard-remove any live session in the workspace',
      },
    ],
    recommended: {
      option: 'creator-or-workspace-manager',
      by: { alias: 'mac-lead', role: 'lead' },
    },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-accepted',
      decidedOn: '2026-12-06',
      chosen: 'creator-or-workspace-manager',
      decision:
        'Settled per Owner Review 2302cece (initiative/D126): RemoveSession is permitted only to the session’s own durable creator (implicit user ownership) OR an active joined Workspace Manager (no unjoined admin override; legacy Operator-created rows require an active Workspace Manager).',
      source: {
        href: '../../decisions-2026-12-06-non-m3-owner-review.html#q5',
        excerpt: 'Option A (initiative/D126, Owner Review 2302cece)',
      },
    },
  }),
] as const;
