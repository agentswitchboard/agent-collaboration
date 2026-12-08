import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-24',
  title: 'M2c-3: Route-level bundle splitting, HTML viewerPersonId bootstrap, and WS token pre-boot',
  destination: {
    page: 'index.html',
    fragment: 'DEL-24',
  },
  scope: {
    rules: ['R5'],
    issues: [
      {
        id: 'route-level-esm-bundle-splitting',
        title: 'Split monolithic sign-in-pages-island into 6 Rolldown ESM route entries + content-addressed in-memory chunks under strict nonce CSP',
      },
      {
        id: 'html-viewer-person-id-bootstrap',
        title: 'Bootstrap authenticated viewerPersonId into /organization-admin HTML state, eliminating redundant GET /api/auth/get-session (1 -> 0)',
      },
      {
        id: 'ws-token-preboot-and-preconnect',
        title: 'Emit Central <link rel=preconnect> and nonced inline POST /ws/web-token pre-boot on WS-backed pages, consumed once on initial person-link dial',
      },
      {
        id: 'before-after-perf-proof',
        title: 'Prove JS payload reduction (-14% to -41.5%) and WS mint start offset reduction (-78.5% to -86.3%) on Node and workerd with zero CSP/console/asset errors',
      },
    ],
    verificationChecks: ['V4'],
  },
  // 2026-12-07, Web UI Lead (antigravity-local f680c58d): merged in switchboard PR #72 as 5e517fa3495b6541b276e7c6e2517101d86d0aed
  // (5/5 CI green). Sidekick provenance: Implementer codex-local 01a25103-f0e2-7e61-9634-6538c3394f9a (gpt-6.2-sol high, OpenAI);
  // Verifier antigravity-local 23f521d6-855c-4558-9e81-31c2e1a87150 (gemini-4-neon high, Gemini != OpenAI, VERIFIED);
  // Reviewer antigravity-local 7debc4cd-750c-4e9b-bbdf-0ff94ad9d8f8 (gemini-4-neon high, Gemini != OpenAI, APPROVED P0:0 P1:0 P2:0).
  implementation: {
    closedIssues: [
      'route-level-esm-bundle-splitting',
      'html-viewer-person-id-bootstrap',
      'ws-token-preboot-and-preconnect',
      'before-after-perf-proof',
    ],
    candidate: '5e517fa3495b6541b276e7c6e2517101d86d0aed',
    evidence: ['index.html#DEL-24'],
  },
  verification: {
    build: '5e517fa3495b6541b276e7c6e2517101d86d0aed',
    outcomes: {
      V4: {
        kind: 'passed',
        observation: "PR #72 (5e517fa3495b6541b276e7c6e2517101d86d0aed) verified by cross-lineage Gemini Neon Verifier (23f521d6, VERIFIED: 12/12 pnpm check, 126/126 targeted unit tests, 8/8 dual-host E2E) and reviewed by separate Gemini Neon Reviewer (7debc4cd, APPROVED P0:0 P1:0 P2:0) with 5/5 GitHub Actions CI green. On Cloudflare workerd: /sign-in JS 965 KB -> 564 KB (-41.5%), /device 965 KB -> 666 KB (-31.0%), /approvals 965 KB -> 790 KB (-18.1%) with wsMintStartOffsetMs 111.81 ms -> 18.48 ms (-83.5%), /organization-admin 965 KB -> 811 KB (-15.9%) with getSessionCount 1 -> 0 and wsMintStartOffsetMs 115.84 ms -> 24.89 ms (-78.5%); strict script-src 'nonce-<hex>' CSP preserved with 0 console/page/asset errors.",
        evidence: 'index.html#DEL-24',
      },
    },
  },
});
