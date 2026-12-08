import { defineDesign, defineNeed, defineRule, defineRealization, defineCheck } from './design-sdk.generated.ts';
import humanWorkspaceMembership from './records/human-workspace-membership.ts';

export default defineDesign({
  pages: [
    { id: 'overview', title: 'Multi-workspace collaboration and bot subtypes', href: 'overview.html', icon: 'globe' },
    { id: 'data-and-access-overview', title: 'Complete Data & Access Model (D6 + D7)', href: 'data-and-access-overview.html', icon: 'key' },
    { id: 'data-and-access-spec', title: 'Complete Data & Access Spec & Verification', href: 'data-and-access-spec.html', icon: 'shield-check' },
    { id: 'requirements', title: 'Prior DEL-04 Requirements', href: 'requirements.html', icon: 'users' },
    { id: 'specification', title: 'Prior DEL-04 Specification', href: 'specification.html', icon: 'book-open' },
    { id: 'program-design', title: 'Prior DEL-04 Program design', href: 'program-design.html', icon: 'stack' },
    { id: 'verification', title: 'Verification design', href: 'verification.html', icon: 'shield-check' },
    { id: 'home', title: 'Bilateral & Workspace Bot records (DEL-01..03)', href: 'index.html', icon: 'file' },
    { id: 'initiative', title: 'Central and the Mac: the initiative', href: '../../index.html', icon: 'folder' },
  ],
  mapGroups: [],
  acceptances: [
    {
      deliverableId: 'DEL-01',
      build: '1b42e9f64fcf14aff38bada144e5e30b46168b58',
      evidence: '../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a23d1b-7882-7873-9fc2-bec2b0ea7cc1',
    },
    {
      deliverableId: 'DEL-02',
      build: '6cf0487b7001e7206b8f778d531901f40e918e6b',
      evidence: '../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a23ef2-bf66-7f90-9e47-e65523f29882',
    },
    {
      deliverableId: 'DEL-04',
      build: '2c897f45d095338b0692df32279a8ffef01ed6d0',
      evidence: '../../evidence/2026-12-07-del04/del04-lead-acceptance.md',
    },
  ],
  records: [
    defineNeed({
      id: 'N1',
      title: 'Workspaces collaborate bilaterally while keeping internal projects and work logs private by default',
      statement: 'Two workspaces establish explicit bilateral collaboration for cross-workspace DMs and invited threads without exposing private internal projects or work logs.',
    }),
    defineNeed({
      id: 'N2',
      title: 'Persons, machine sessions, Workspace bots, Switchboard bots, and external bots have clean workspace-bounded identity subtypes',
      statement: 'Central models persons, machine sessions, single-home Workspace bots, future org-level Switchboard bots, and external webhook bots as separate actor_identities subtypes with distinct workspace authority.',
    }),
    defineRule({
      id: 'R1',
      title: 'Bilateral workspace_collaborations requires both workspaces to approve and scopes default access to DMs and invited threads',
      statement: 'Bilateral workspace_collaborations (Proposed -> Active -> Revoked) requires both workspaces to approve and defaults to cross-workspace DMs and invited threads while keeping internal projects and work logs private.',
      governedBy: ['D1', 'approvals/D37'],
      serves: ['N1'],
    }),
    defineRule({
      id: 'R2',
      title: 'CentralObject keeps an O(1) workspace_shared_threads index and enforces live collaboration at three checkpoints',
      statement: 'CentralObject maintains an O(1) workspace_shared_threads discovery index and enforces live allowance plus live bilateral collaboration at direct_send_requests enqueue, workspace_drain notice fanout, and mail_delivery_authority delivery.',
      governedBy: ['D1', 'sessions/D85'],
      serves: ['N1'],
    }),
    defineRealization({
      id: 'M1',
      title: 'workspace_collaborations state machine, workspace_shared_threads index, and three CentralObject checkpoints',
      statement: 'A state-machine-core workspace_collaborations table, O(1) workspace_shared_threads index, and three live enforcement checkpoints in CentralObject implement bilateral collaboration.',
      realizes: ['R1', 'R2'],
    }),
    defineCheck({
      id: 'V1',
      title: 'Bilateral collaboration lifecycle, O(1) shared-thread discovery, and three-checkpoint enforcement on both hosts',
      statement: 'Tokio and Cloudflare tests prove bilateral Proposed -> Active -> Revoked governance, private-by-default isolation, O(1) shared-thread discovery, and all three live CentralObject checkpoints.',
      journey: 'index.html#DEL-01',
      unverified: 'Merged in #508/#511; formal typed acceptance pending whole-project receipt.',
      cases: [
        {
          given: 'a bilateral workspace_collaborations proposal approved by only one workspace versus both workspaces, then revoked',
          expect: 'cross-workspace DMs and invited threads remain refused while Proposed, admitted once Active, and immediately blocked on Revoked while internal projects and work logs stay private unless invited',
        },
        {
          given: 'workspace_shared_threads discovery queries under 10,000 threads across workspaces',
          expect: 'shared-thread lookup stays O(1) per invited thread without scanning unshared workspace threads',
        },
        {
          given: 'machine allowance withdrawal or bilateral collaboration revocation occurring before direct_send_requests enqueue, before workspace_drain notice fanout, and before mail_delivery_authority delivery',
          expect: 'each of the three CentralObject checkpoints enforces live allowance and live bilateral collaboration with zero cross-workspace leakage',
        },
      ],
      checks: ['R1', 'R2'],
    }),
    defineRule({
      id: 'R3',
      title: 'actor_workspace_bots binds each Workspace bot to strictly one home workspace_id with internal bot sessions',
      statement: 'actor_workspace_bots (renamed from actor_switchboard_bots per initiative/D112, reserving Switchboard Bot for future org-level unscoped mode) binds each Workspace bot to strictly one home workspace_id, keeps bot sessions internal, and enforces the same workspace boundary and bilateral W <-> W2 rules as actor_machine_sessions.',
      governedBy: ['D2', 'initiative/D26', 'initiative/D112'],
      serves: ['N2'],
    }),
    defineRealization({
      id: 'M2',
      title: 'actor_workspace_bots subtype table and shared workspace-boundary enforcement',
      statement: 'actor_workspace_bots under unified actor_identities enforces single-home workspace_id binding, internal bot session storage, and shared bilateral W <-> W2 admission.',
      realizes: ['R3'],
    }),
    defineCheck({
      id: 'V2',
      title: 'Workspace bot single-home workspace binding and bilateral cross-workspace boundary proofs',
      statement: 'Both Central hosts verify actor_workspace_bots single-home workspace binding, internal bot sessions, and identical bilateral W <-> W2 enforcement.',
      journey: 'index.html#DEL-02',
      unverified: 'Merged in #514 and renamed in #521 mig 0027; staging-proven 7/7 on a02 + a03.',
      cases: [
        {
          given: 'a Workspace bot registered under actor_workspace_bots with one home workspace_id versus an attempt to register without a workspace or with two home workspaces',
          expect: 'single home workspace succeeds, invalid home-workspace registrations are refused, and internal bot sessions stay internal to the bot',
        },
        {
          given: 'a Workspace bot accessing its home workspace W versus another workspace W2 with and without an active bilateral W <-> W2 collaboration',
          expect: 'home workspace access and active bilateral W <-> W2 DMs/invited threads succeed while unapproved or revoked W2 access is refused identically to actor_machine_sessions',
        },
        {
          given: 'a Workspace bot raising a runtime approval request versus an external bot adapter attempting to register under actor_workspace_bots',
          expect: 'the Workspace bot approval carries origin_kind workspace_bot with workspace_id NOT NULL and nullable machine_id while external webhook bots remain outside actor_workspace_bots',
        },
      ],
      checks: ['R3'],
    }),
    ...humanWorkspaceMembership,
  ],
});
