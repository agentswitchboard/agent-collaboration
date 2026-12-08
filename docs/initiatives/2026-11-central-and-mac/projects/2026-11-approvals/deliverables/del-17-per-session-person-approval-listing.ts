import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-17',
  title: 'Per-session Person approval listing (sessionId on RequestSummary and optional session_id filter on ListPersonApprovals)',
  destination: {
    page: 'index.html',
    fragment: 'DEL-17',
  },
  scope: {
    needs: ['N4'],
    rules: ['R45'],
    issues: [
      {
        id: 'per-session-person-approval-listing',
        title: 'Expose sessionId on RequestSummary and add optional session_id filter on ListPersonApprovals for M3 per-session approval views',
      },
    ],
    verificationChecks: ['V12'],
  },
});
