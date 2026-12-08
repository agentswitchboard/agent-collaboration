import { defineDesign, defineNeed, defineRule, defineRealization, defineCheck } from './design-sdk.generated.ts';

export default defineDesign({
  pages: [
    { id: 'overview', title: "Central's board, work logs and mail", href: 'overview.html', icon: 'file' },
    { id: 'home', title: "Central's board, work logs and mail", href: 'index.html', icon: 'file' },
    { id: 'initiative', title: 'Central and the Mac: the initiative', href: '../../index.html', icon: 'folder' },
  ],
  mapGroups: [],
  acceptances: [
    {
      deliverableId: 'DEL-01',
      build: 'b83f27c0d9477f3ae236aeef05d65f27c6351c8a',
      evidence: '../../evidence/2026-12-07-del01/del01-lead-acceptance.md',
    },
  ],
  records: [
    defineNeed({
      id: 'N1',
      title: 'Central owns workspace board, work-log, and mail operations on both hosts',
      statement: 'Central stores and serves every workspace board, work-log, and mail operation cleanly across both Tokio and Cloudflare hosts.',
    }),
    defineRule({
      id: 'R1',
      title: 'All 43 workspace and 6 mail operations run with host parity',
      statement: 'Central handles all 43 workspace operations and 6 mail operations atomically with identical domain rules on Tokio and Cloudflare.',
      governedBy: ['initiative/D87'],
      serves: ['N1'],
    }),
    defineRealization({
      id: 'M1',
      title: 'Workspace rule dispatch and Central mail handlers',
      statement: 'Workspace rule dispatch, workspace rules, mail request handlers, and timer plans implement all 43 workspace and 6 mail operations.',
      realizes: ['R1'],
    }),
    defineCheck({
      id: 'V1',
      title: 'Tokio and Cloudflare suites prove workspace and mail operation parity',
      statement: 'Both Tokio and Cloudflare test suites exercise all 43 workspace and 6 mail operations with matched parity across hosts.',
      journey: 'index.html#DEL-01',
      unverified: 'Observed at 959fac3cd on 2026-12-06 (see DEL-01 verification). The full Cloudflare suite passed independently in main CI run 47682116121 at product-identical 103dd250. Blocking case 2: workerd counterparts to the two Tokio pre-commit ceiling refusals of R1 operations (ThreadPost drain deadline, corruption.rs:397; SetNoticeCadence retime, corruption.rs:479). Still open: reconciling the 264 Tokio-only and 198 Cloudflare-only test names left unexplained by the named inventory, a workerd counterpart to the Tokio notice-drain test above the alarm ceiling, and exhaustive equality of refusal semantics across hosts.',
      cases: [
        {
          given: 'all 43 WorkspaceOperation variants dispatched against the Tokio Central store',
          expect: 'every handler applies atomic state transitions and passes the 508-test Tokio suite',
        },
        {
          given: 'the Cloudflare Durable Object worker running the workspace and mail handlers',
          expect: 'every covered operation passes the 505-test Cloudflare suite with matching error semantics',
        },
        {
          given: 'a side-by-side comparison of Tokio and Cloudflare test names for workspace and mail rules',
          expect: 'any host-specific test gap is named explicitly before formal acceptance',
        },
      ],
      checks: ['R1'],
    }),
  ],
});
