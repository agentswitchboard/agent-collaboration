import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-01',
  title: 'Isolated notices and cadence (O2 bad-notice isolation)',
  destination: {
    page: 'index.html',
    fragment: 'DEL-01',
  },
  scope: {
    needs: ['N1'],
    rules: ['R1'],
    designItems: ['M1'],
    issues: [
      { id: 'notice-cadence-tools-and-delivery', title: 'Wire SetNoticeCadence and Mac board notice handover end to end' },
      { id: 'o2-bad-notice-isolation', title: 'Implement and prove O2 bad-notice isolation so one failing notice never blocks others' },
    ],
    verificationChecks: ['V1'],
  },
  implementation: {
    closedIssues: [
      'notice-cadence-tools-and-delivery',
      'o2-bad-notice-isolation',
    ],
    candidate: '0a049403db052f11f3521be49724d1610d9fe4eb',
    evidence: [
      '../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a24052-2dca-7400-880e-73a27642b11d',
    ],
  },
  verification: {
    build: '0a049403db052f11f3521be49724d1610d9fe4eb',
    outcomes: {
      V1: {
        kind: 'passed',
        observation: 'Verified on PR #518 (0a049403d, Sol 01a23fe6 CLEAR, 11/11 CI): isolated board-notice handover deadlines, damaged notice-window retirement history, and O2 bad-notice isolation pass.',
        evidence: '../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a24052-2dca-7400-880e-73a27642b11d',
      },
    },
  },
});
