import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-01',
  title: 'Central schedule and run storage engine on main (/mcp/coordination, switchboard-coordination-ports)',
  destination: {
    page: 'index.html',
    fragment: 'DEL-01',
  },
  scope: {
    needs: ['N1'],
    rules: ['R1'],
    designItems: ['M1'],
    issues: [
      { id: 'central-automation-storage-and-handlers', title: 'Store automation schedules and serve SetAutomation and DisableAutomation on main' },
      { id: 'central-schedule-timer-engine', title: 'Advance recurring automation timers atomically on Tokio and Cloudflare' },
    ],
    verificationChecks: ['V1'],
  },
  implementation: {
    closedIssues: [
      'central-automation-storage-and-handlers',
      'central-schedule-timer-engine',
    ],
    candidate: '45f43fc070bf36c9b2c1f01b97666809a036763c',
    evidence: [
      '../../work-logs/2026-11-30-prod-cutover-and-m2-kickoff.html#status-schedules-del-01',
      '../../work-logs/2026-12-01-initiative-worklog-and-decisions.html#v-schedules-approvals',
    ],
  },
  verification: {
    build: '45f43fc070bf36c9b2c1f01b97666809a036763c',
    outcomes: {
      V1: {
        kind: 'passed',
        observation: 'Verified on PR #489 (45f43fc07, after PR #485 cd0659f22) per D100 Option A: Central schedule storage, SetAutomation/DisableAutomation handlers, and timer firing parity pass on Tokio and Cloudflare.',
        evidence: '../../work-logs/2026-12-01-initiative-worklog-and-decisions.html#v-schedules-approvals',
      },
    },
  },
});
