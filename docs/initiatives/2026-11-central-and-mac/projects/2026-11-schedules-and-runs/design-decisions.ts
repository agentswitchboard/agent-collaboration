import { defineRuling } from './design-sdk.generated.ts';

export default [
  defineRuling({
    id: 'D1',
    title: 'DEL-01 and DEL-02 mount strictly on /mcp/coordination and depend only on switchboard-coordination-ports',
    sources: [
      {
        href: '../../work-logs/worklog-2026-11-28.html#schedules-and-runs-D1',
        excerpt: 'switchboard-coordination-ports',
      },
    ],
    statement: 'Schedules and runs (DEL-01 and DEL-02) mount strictly on /mcp/coordination and depend only on switchboard-coordination-ports, keeping agent-automation isolated behind a thin port rather than the collaboration-protocol umbrella.',
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-accepted',
      decidedOn: '2026-11-28',
      source: {
        href: '../../work-logs/worklog-2026-11-28.html#schedules-and-runs-D1',
        excerpt: 'switchboard-coordination-ports',
      },
    },
  }),
] as const;
