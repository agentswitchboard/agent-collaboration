import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-19',
  title: "Browser person pages connect directly to central over the person WebSocket (no auth-service client routing)",
  destination: {
    page: 'index.html',
    fragment: 'DEL-19',
  },
  scope: {
    rules: ['R5'],
    issues: [
      { id: 'browser-person-pages-over-websocket', title: "Move browser person pages directly onto central's person WebSocket after auth (no client routing through auth service, per D1)" },
      { id: 'browser-websocket-types-and-drift-proof-per-d1', title: "Use hand-written browser WebSocket TypeScript shapes checked against real central (owner decision D1, 28 Nov)" },
    ],
    verificationChecks: ['V4'],
  },
  implementation: {
    // Recorded 2026-12-06 by the M0/M1 Lead (claude-local baaccc59) from the Web UI Lead's acceptance
    // (antigravity-local f680c58d; switchboard-public tmp/2026-12-06-del19-acceptance.md). Pre-logging base
    // f44e320c1 (owner ruling 2026-12-06 13:25 EST) plus switchboard #62 (Implementer claude-local 32641deb,
    // Opus), merged 5a42f27a.
    closedIssues: ['browser-person-pages-over-websocket', 'browser-websocket-types-and-drift-proof-per-d1'],
    candidate: '38ea3e3aefd66765de3644caf8249fb528f2ffe2',
    evidence: ['index.html#DEL-19'],
  },
  verification: {
    build: '38ea3e3aefd66765de3644caf8249fb528f2ffe2',
    outcomes: {
      V4: {
        kind: 'passed',
        observation: "Case 1 (Switchboard f44e320c1 plus #62 at 38ea3e3, Verifier codex-local 01a24c0b, Reviewer codex-local 01a24ca7): the browser pages (/organization-admin, /approvals, /device) mint a single-use person-ws-web token (60 s, configured centralWebLinkAudience, no cnf) and connect straight to Central's /ws/web; the auth service does not route client frames. Unit 133/133 and 253/253, host e2e N10 2/2 and person-link 8/8, Switchboard CI green. A live run on the a03 staging pair at tree-identical 359fc360 decided an approval in real Chromium over Central's /ws/web, and the Mac received the ending. Case 2 (Central main CI 47682116121, product-identical to 959fac3cd, Verifier codex-local 01a24c4b): on both Tokio and workerd, wrong or missing Origin returns 403; missing, expired, replayed or wrong-audience tokens return 401; a non-member returns 401; a non-upgrade request returns 405. Case 3 (DEL-20): no push from Central to sign-in on revocation; a revoked machine's next token decision returns enrollmentNotActive. Limits: a cnf claim is refused only structurally (PersonLinkClaims uses deny_unknown_fields and has no cnf field, fleet-signin/src/person_proof/link_token.rs:56-88), with no dedicated host test. Replay and non-member refusals are shown on the Web route only, not the CLI route. Switchboard's 8 real-Central host e2e cases were skipped locally.",
        evidence: 'index.html#DEL-19',
      },
    },
  },
});
