import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-01',
  title: 'Bilateral workspace collaboration (workspace_collaborations), O(1) workspace_shared_threads index, and three-checkpoint CentralObject enforcement (M2)',
  destination: {
    page: 'index.html',
    fragment: 'DEL-01',
  },
  scope: {
    needs: ['N1'],
    rules: ['R1', 'R2'],
    designItems: ['M1'],
    issues: [
      { id: 'workspace-collaborations-state-machine-table', title: 'Build bilateral workspace_collaborations state-machine-core table (Proposed -> Active -> Revoked) approved by Caller::Person in both workspaces' },
      { id: 'workspace-shared-threads-o1-index', title: 'Add O(1) workspace_shared_threads discovery index in CentralObject keeping internal projects and work logs private unless invited' },
      { id: 'three-checkpoint-live-enforcement', title: 'Enforce live allowance and live bilateral collaboration at direct_send_requests enqueue, workspace_drain notice fanout, and mail_delivery_authority delivery' },
    ],
    verificationChecks: ['V1'],
  },
  implementation: {
    closedIssues: [
      'workspace-collaborations-state-machine-table',
      'workspace-shared-threads-o1-index',
      'three-checkpoint-live-enforcement',
    ],
    candidate: '1b42e9f64fcf14aff38bada144e5e30b46168b58',
    evidence: [
      '../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a23d1b-7882-7873-9fc2-bec2b0ea7cc1',
    ],
  },
  verification: {
    build: '1b42e9f64fcf14aff38bada144e5e30b46168b58',
    outcomes: {
      V1: {
        kind: 'passed',
        observation: 'Verified on PR #511 (1b42e9f64, migration 0022): bilateral workspace_collaborations state machine, O(1) workspace_shared_threads index, and three-checkpoint CentralObject enforcement pass on both hosts.',
        evidence: '../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a23d1b-7882-7873-9fc2-bec2b0ea7cc1',
      },
    },
  },
});
