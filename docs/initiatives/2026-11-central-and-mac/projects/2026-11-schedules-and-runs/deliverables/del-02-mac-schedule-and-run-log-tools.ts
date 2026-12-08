import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-02',
  title: 'Mac /mcp/coordination schedule and run-log tools over switchboard-coordination-ports (U16, CO3)',
  destination: {
    page: 'index.html',
    fragment: 'DEL-02',
  },
  scope: {
    needs: ['N1'],
    rules: ['R2'],
    designItems: ['M2'],
    issues: [
      { id: 'central-run-log-persistence-and-reads', title: 'Persist U16 schedule run logs in Central and expose read queries' },
      { id: 'fleet-schedules-port-isolation', title: 'Move crates/fleet-schedules off direct agent-automation dependency onto switchboard-coordination-ports (completing R1 port isolation & V2 case 2 per D100)' },
      { id: 'mac-schedule-and-run-log-mcp-cli', title: 'Mount Mac schedule and run-log tools strictly on /mcp/coordination using switchboard-coordination-ports only (isolating agent-automation) and enforce CO3' },
      { id: 'staging-recurring-schedule-journey', title: 'Prove recurring schedule firing and run-log inspection on staging' },
    ],
    verificationChecks: ['V2'],
  },
  implementation: {
    closedIssues: [
      'central-run-log-persistence-and-reads',
      'fleet-schedules-port-isolation',
      'mac-schedule-and-run-log-mcp-cli',
    ],
    candidate: '3c0c2a810b8aa0a5664ddafb8e29448e9ce3526e',
    evidence: [
      '../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a23ec4-0626-76e3-a86d-d1d1fc77186e',
    ],
  },
  verification: {
    build: '3c0c2a810b8aa0a5664ddafb8e29448e9ce3526e',
    outcomes: {
      V2: {
        kind: 'passed',
        observation: 'Verified on PR #515 (3c0c2a810, migration 0023): U16 run-log persistence, fleet-schedules port isolation behind switchboard-coordination-ports, and /mcp/coordination + CLI schedule tools pass on Tokio and Cloudflare. Honest limit: issue 4 (live a02/a03 staging recurring-schedule journey) has not been executed on staging yet.',
        evidence: '../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a23ec4-0626-76e3-a86d-d1d1fc77186e',
      },
    },
  },
});
