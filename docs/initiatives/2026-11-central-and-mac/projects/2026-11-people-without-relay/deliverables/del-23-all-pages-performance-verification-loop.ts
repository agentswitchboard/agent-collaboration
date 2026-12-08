import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-23',
  title: 'M2c-2: All-pages performance verification loop in verify-auth',
  destination: {
    page: 'index.html',
    fragment: 'DEL-23',
  },
  scope: {
    rules: ['R5'],
    issues: [
      {
        id: 'deployed-page-perf-cli',
        title: 'Add pnpm verify:sign-in:perf CLI measuring signed-out deployed routes with deterministic median/p95 summaries and 0o600 zero-secret JSON reports',
      },
      {
        id: 'dual-host-all-pages-perf-e2e',
        title: 'Add Playwright Chromium page-performance.host.e2e.test.ts covering all 6 routes (/sign-in, /me, /organization-admin, /people, /approvals, /device) on Node and workerd with structural invariants',
      },
      {
        id: 'verify-auth-perf-skill-upkeep',
        title: 'Document page-performance CLI and dual-host E2E invariants in .agents/skills/verify-auth/references/page-performance.md and SKILL.md',
      },
    ],
    verificationChecks: ['V4'],
  },
  // 2026-12-07, Web UI Lead (antigravity-local f680c58d): merged in switchboard PR #69 as 5ae0e3d2743077de18b2ab85bea0c9590281477f
  // (5/5 CI green). Sidekick provenance: Implementer antigravity-local 7e3d873c-7cd3-4c66-bcd7-1e7081a5994a (gemini-4-neon high, Gemini);
  // Verifier codex-local 01a250ef-99ef-7ba2-8f15-524d01de5001 (gpt-6.1-terra high, OpenAI != Gemini, VERIFIED at 247cd2d);
  // Reviewer codex-local 01a250dc-3067-7c72-9d51-5a59f73766e2 (gpt-6.2-sol high, OpenAI != Gemini, APPROVED P0:0 P1:0 P2:0 at 247cd2d).
  implementation: {
    closedIssues: [
      'deployed-page-perf-cli',
      'dual-host-all-pages-perf-e2e',
      'verify-auth-perf-skill-upkeep',
    ],
    candidate: '5ae0e3d2743077de18b2ab85bea0c9590281477f',
    evidence: ['index.html#DEL-23'],
  },
  verification: {
    build: '5ae0e3d2743077de18b2ab85bea0c9590281477f',
    outcomes: {
      V4: {
        kind: 'passed',
        observation: "PR #69 (5ae0e3d2743077de18b2ab85bea0c9590281477f) verified by cross-lineage OpenAI Terra Verifier (01a250ef, VERIFIED, 37/37 unit tests + inline chunk-interleaving probe) and reviewed by OpenAI Sol Reviewer (01a250dc, APPROVED P0:0 P1:0 P2:0) with 5/5 GitHub Actions CI green. Dual-host page-performance.host.e2e.test.ts passed 2/2 on Node and Cloudflare workerd measuring all 6 routes with zero console/page/asset errors and asserting wsTokenMintCount === 1 and wsConnectCount === 1 on /organization-admin.",
        evidence: 'index.html#DEL-23',
      },
    },
  },
});
