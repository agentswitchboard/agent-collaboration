import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-20',
  title: 'Retire central-to-auth-service push (auth service reads enrollment state on auth calls per D1)',
  destination: {
    page: 'index.html',
    fragment: 'DEL-20',
  },
  scope: {
    rules: ['R5'],
    issues: [
      { id: 'push-machine-removal-fact-to-sign-in-with-retry', title: 'Per owner ruling D1 (no central-to-auth-service calls), retire any central-to-sign-in machine-removal push and ensure auth service queries central when needed' },
    ],
    verificationChecks: ['V4'],
  },
  implementation: {
    // 2026-12-06, M0/M1 Lead baaccc59: Verifier codex-local 01a24c4b observed V4 case 3 at
    // 959fac3cd. No Central-to-sign-in push exists on either host's revocation path; a revoked
    // machine's next auth-initiated token decision returns enrollmentNotActive (Tokio and workerd,
    // 2/2 each). Central's SIGN_IN_KEYS JWKS read is authorized (staging/D8, D15; D2).
    // Verifier receipt (outside this repo): codex-router.feat-m0-m1-reliability-closure/
    // tmp/verify-del01-959fac3cd/tmp/reports/2026-12-06-m1-batch2-report.md
    closedIssues: ['push-machine-removal-fact-to-sign-in-with-retry'],
    candidate: '959fac3cd3fdefa19b5017887bc2b5e238193a24',
    evidence: ['index.html#DEL-20'],
  },
  verification: {
    build: '959fac3cd3fdefa19b5017887bc2b5e238193a24',
    outcomes: {
      V4: {
        kind: 'passed',
        observation: "DEL-20 owns case 3. No push from Central to sign-in exists on either host's revocation path: Tokio invalidates its local link registry and workerd closes local sockets. A revoked machine's next auth-initiated token decision returns enrollmentNotActive, even after reopen, with no state change. Observed on Tokio and workerd locally (2/2 each) and by name in main CI run 47682116121 at product-identical 103dd250. Verifier codex-local 01a24c4b; Reviewer codex-local 01a24c73 ready. Central's private SIGN_IN_KEYS JWKS read is an authorized pull (staging/D8, D15; D2). Cases 1 and 2 are recorded on DEL-19. Not observed: an installed release's network traffic, or a deployed sign-in service.",
        evidence: 'index.html#DEL-20',
      },
    },
  },
});
