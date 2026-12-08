import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-14',
  title: 'Workspace and machine provenance on approval_requests, governance-table separation, and RecordOwnerDecision one-tap approval',
  destination: {
    page: 'index.html',
    fragment: 'DEL-14',
  },
  scope: {
    rules: [
      'R45',
      'R46',
      'R47',
    ],
    issues: [
      { id: 'approval-requests-workspace-and-machine-provenance', title: 'Carry workspace_id NOT NULL, origin_kind (machine_session | workspace_bot; renamed from switchboard_bot per initiative/D112), and machine_id provenance on approval_requests (D36)' },
      { id: 'separate-runtime-and-governance-approval-tables', title: 'Keep runtime approval_requests strictly separate from state-machine-core governance tables approved by Caller::Person (D37)' },
      { id: 'record-owner-decision-one-tap-approval', title: 'Add RecordOwnerDecision one-tap approval committing decisionOwner work-log entries atomically upon Caller::Person approval (D38)' },
    ],
    verificationChecks: [
      'V12',
    ],
  },
  implementation: {
    closedIssues: [
      'approval-requests-workspace-and-machine-provenance',
      'separate-runtime-and-governance-approval-tables',
      'record-owner-decision-one-tap-approval',
    ],
    candidate: '959fac3cd3fdefa19b5017887bc2b5e238193a24',
    evidence: [
      '../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a23ffb-24a0-7862-83c8-ded0036f94d4',
      '../../work-logs/2026-12-06-initiative-worklog.html#ver-row-m2-r1a',
    ],
  },
  verification: {
    build: '959fac3cd3fdefa19b5017887bc2b5e238193a24',
    outcomes: {
      V12: {
        kind: 'passed',
        observation: 'Verified on PR #526 (959fac3cd, after PR #516 e250c54fc and PR #521 6cf0487b7): workspace/machine provenance on approval_requests, runtime/governance table separation, and RecordOwnerDecision one-tap approval pass.',
        evidence: '../../work-logs/2026-12-06-initiative-worklog.html#ver-row-m2-r1a',
      },
    },
  },
});
