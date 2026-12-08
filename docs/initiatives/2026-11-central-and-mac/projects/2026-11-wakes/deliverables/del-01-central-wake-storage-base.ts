import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-01',
  title: 'Central wake storage and F+G base on main',
  destination: {
    page: 'index.html',
    fragment: 'DEL-01',
  },
  scope: {
    needs: ['N1'],
    rules: ['R1'],
    designItems: ['M1'],
    issues: [
      { id: 'automation-wakes-storage-and-handlers', title: 'Persist automation_wakes rows and handle SetWake and CancelWake on main' },
      { id: 'central-timer-firing-base', title: 'Fire due wakes into Central mail storage on Tokio and Cloudflare' },
    ],
    verificationChecks: ['V1'],
  },
  implementation: {
    closedIssues: [
      'automation-wakes-storage-and-handlers',
      'central-timer-firing-base',
    ],
    candidate: 'cd0659f220316dc1373e07f8cbeb9d8cf53343c5',
    evidence: [
      '../../work-logs/2026-11-30-prod-cutover-and-m2-kickoff.html#receipt-wakes-del-01',
    ],
  },
  verification: {
    build: 'cd0659f220316dc1373e07f8cbeb9d8cf53343c5',
    outcomes: {
      V1: {
        kind: 'passed',
        observation:
          'Independent Verifier 45b78b82 verified Tokio + Workerd V1 3/3 passing on candidate cd0659f220316dc1373e07f8cbeb9d8cf53343c5; Lead acceptance recorded in work-trail row 01a22eab-5b58-7e92-aeed-9b103f72e817.',
        evidence: '../../work-logs/2026-11-30-prod-cutover-and-m2-kickoff.html#receipt-wakes-del-01',
      },
    },
  },
});
