import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-15',
  title: 'Mac parent-session approval tools and ApprovalNotice demux',
  destination: {
    page: 'program-design.html',
    fragment: 'DEL-15',
  },
  scope: {
    needs: ['N4'],
    rules: ['R48', 'R49', 'R50', 'R51', 'R52', 'R53'],
    issues: [
      {
        id: 'approval-coordination-port-and-coordinator',
        title: 'Add switchboard-coordination-ports::approval_tools and ApprovalCoordinator over LocalSessionProofProvider + CentralWorkPort',
      },
      {
        id: 'mcp-coordination-and-cli-approval-commands',
        title: 'Serve approval_list/read/decide/pass_on on /mcp/coordination and un-retire agent-collaboration approval CLI group',
      },
      {
        id: 'mac-call-approval-notice-demux-and-host-delivery',
        title: 'Announce MacCallKind::ApprovalNotice, add isolated approval_notices demux lane, target fence, and Host idle/busy-queue delivery',
      },
    ],
    verificationChecks: ['V13', 'V14', 'V15'],
  },
  implementation: {
    closedIssues: [
      'approval-coordination-port-and-coordinator',
      'mcp-coordination-and-cli-approval-commands',
      'mac-call-approval-notice-demux-and-host-delivery',
    ],
    candidate: 'fe73505628cf6fa0fd0bac088437e58c549d19f7',
    evidence: [
      '../../work-logs/2026-12-06-initiative-worklog.html#ver-row-m2-del15',
    ],
  },
  verification: {
    build: 'fe73505628cf6fa0fd0bac088437e58c549d19f7',
    outcomes: {
      V13: {
        kind: 'passed',
        observation: 'Verified on PR #525 (fe7350562, v0.1.182): Sol Verifier R9 and Fresh Sol Reviewer 01a2497e R5 APPROVED; ApprovalCoordinator over LocalSessionProofProvider + CentralWorkPort passes.',
        evidence: '../../work-logs/2026-12-06-initiative-worklog.html#ver-row-m2-del15',
      },
      V14: {
        kind: 'passed',
        observation: 'Verified on PR #525 (fe7350562, v0.1.182): /mcp/coordination approval tools and agent-collaboration approval CLI commands pass.',
        evidence: '../../work-logs/2026-12-06-initiative-worklog.html#ver-row-m2-del15',
      },
      V15: {
        kind: 'passed',
        observation: 'Verified on PR #525 (fe7350562, v0.1.182): MacCallKind::ApprovalNotice isolated demux lane, target fence, and Host idle/busy-queue delivery pass.',
        evidence: '../../work-logs/2026-12-06-initiative-worklog.html#ver-row-m2-del15',
      },
    },
  },
});
