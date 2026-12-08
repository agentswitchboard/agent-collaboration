import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-02',
  title: 'Workspace Bot (actor_workspace_bots) subtype (Pi/OSS harness, strictly 1 home workspace_id, internal bot sessions, bilateral W <-> W2 boundary; renamed from #514 actor_switchboard_bots in mig 0027 per initiative/D112) (M2/M3)',
  destination: {
    page: 'index.html',
    fragment: 'DEL-02',
  },
  scope: {
    needs: ['N2'],
    rules: ['R3'],
    designItems: ['M2'],
    issues: [
      { id: 'actor-switchboard-bots-table-and-single-home-workspace', title: 'Provide Workspace Bot subtype (actor_workspace_bots, origin_kind = workspace_bot; merged in #514 as actor_switchboard_bots and renamed in migration 0027 per initiative/D112) under unified actor_identities with bot_id and workspace_id NOT NULL (strictly 1 home workspace; reserving Switchboard Bot for future org-level unscoped mode)' },
      { id: 'internal-bot-sessions-and-shared-boundary-enforcement', title: 'Keep Workspace Bot sessions internal to the bot and enforce the same workspace boundary and bilateral W <-> W2 rules as actor_machine_sessions' },
    ],
    verificationChecks: ['V2'],
  },
  implementation: {
    closedIssues: [
      'actor-switchboard-bots-table-and-single-home-workspace',
      'internal-bot-sessions-and-shared-boundary-enforcement',
    ],
    candidate: '6cf0487b7001e7206b8f778d531901f40e918e6b',
    evidence: [
      '../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a23ef2-bf66-7f90-9e47-e65523f29882',
      '../2026-11-staging/v0.1.180-cutover-readiness.md',
    ],
  },
  verification: {
    build: '6cf0487b7001e7206b8f778d531901f40e918e6b',
    outcomes: {
      V2: {
        kind: 'passed',
        observation: 'Verified on PR #521 (6cf0487b7, migration 0027, after PR #514 315876688): actor_workspace_bots single-home subtype and shared bilateral W <-> W2 boundary enforcement pass on both hosts.',
        evidence: '../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a23ef2-bf66-7f90-9e47-e65523f29882',
      },
    },
  },
});
