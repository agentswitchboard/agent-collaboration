import { defineDesign, defineNeed, defineRule, defineRealization, defineCheck } from './design-sdk.generated.ts';

export default defineDesign({
  pages: [
    { id: 'overview', title: 'Isolated notices and cadence', href: 'overview.html', icon: 'file' },
    { id: 'home', title: 'Isolated notices and cadence (19 Nov 8d)', href: 'index.html', icon: 'file' },
    { id: 'initiative', title: 'Central and the Mac: the initiative', href: '../../index.html', icon: 'folder' },
  ],
  mapGroups: [],
  acceptances: [
    {
      deliverableId: 'DEL-01',
      build: '0a049403db052f11f3521be49724d1610d9fe4eb',
      evidence: '../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a24052-2dca-7400-880e-73a27642b11d',
    },
  ],
  records: [
    defineNeed({
      id: 'N1',
      title: 'Board and system notices follow cadence and isolate failures cleanly',
      statement: 'Agents configure notice cadence and receive board notices without any single bad notice stalling delivery to other sessions.',
    }),
    defineRule({
      id: 'R1',
      title: 'Notice cadence and O2 bad-notice isolation protect delivery across sessions',
      statement: 'Central and Mac notice delivery honors caller cadence settings and isolates any malformed or failing notice under O2 without blocking healthy notices.',
      governedBy: ['initiative/D87'],
      serves: ['N1'],
    }),
    defineRealization({
      id: 'M1',
      title: 'Notice cadence handlers and O2 isolated notice dispatch',
      statement: 'SetNoticeCadence handlers, isolated notice dispatch loops, and Mac board notice handover implement cadence and O2 isolation.',
      realizes: ['R1'],
    }),
    defineCheck({
      id: 'V1',
      title: 'Cadence delivery and O2 bad-notice isolation proofs across Macs',
      statement: 'Integration and staging tests verify caller notice cadence, Mac board notice handover, and O2 isolation of failing notices.',
      journey: 'index.html#DEL-01',
      unverified: 'Blocked on wakes/DEL-02.',
      cases: [
        {
          given: 'a session configuring its notice cadence via SetNoticeCadence',
          expect: 'Central emits board notices only at the configured cadence and persists the setting across restarts',
        },
        {
          given: 'one malformed or failing notice queued ahead of healthy notices for other sessions',
          expect: 'O2 isolation records the failure for the bad notice while healthy notices continue delivering without stall',
        },
        {
          given: 'stored board notices arriving on a Mac whose session is ready',
          expect: 'the Mac hands the board notice to the session without silently dropping it',
        },
      ],
      checks: ['R1'],
    }),
  ],
});
