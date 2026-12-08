import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-01',
  title: 'All 43 workspace operations and 6 mail operations on both hosts',
  destination: {
    page: 'index.html',
    fragment: 'DEL-01',
  },
  scope: {
    needs: ['N1'],
    rules: ['R1'],
    designItems: ['M1'],
    issues: [
      { id: 'workspace-operations-implemented', title: 'Implement all 43 WorkspaceOperation handlers in Central core' },
      { id: 'central-mail-operations-implemented', title: 'Implement all 6 CentralMailOperation handlers in Central core' },
      { id: 'tokio-and-cloudflare-suites-passing', title: 'Run 508 Tokio and 505 Cloudflare tests on main' },
      { id: 'workerd-ceiling-refusal-counterparts', title: 'Add workerd counterparts to the two Tokio pre-commit ceiling refusals: ThreadPost drain deadline (corruption.rs:397) and SetNoticeCadence retime (corruption.rs:479)' },
    ],
    verificationChecks: ['V1'],
  },
  implementation: {
    closedIssues: [
      'workspace-operations-implemented',
      'central-mail-operations-implemented',
      'tokio-and-cloudflare-suites-passing',
      'workerd-ceiling-refusal-counterparts',
    ],
    // PR #538 merged 2026-12-07T17:14:37Z (merge commit b83f27c0d9477f3ae236aeef05d65f27c6351c8a, head 82e1063fa, v0.1.191, 10/10 CI Gate GREEN — closes M0 19/19).
    // Sidekick provenance: Lead antigravity-local/b3e98084 (Gemini), Implementer claude-local/105a4789 (Claude Opus), Verifier codex-local/01a250e3 (OpenAI gpt-6.2-sol high), Fresh Reviewer codex-local/01a2511e (OpenAI gpt-6.2-sol high).
    candidate: 'b83f27c0d9477f3ae236aeef05d65f27c6351c8a',
    evidence: [
      '../../evidence/2026-12-07-del01/del01-lead-acceptance.md',
      '../../evidence/2026-12-07-del01/del01-verifier-report.md',
      '../../evidence/2026-12-07-del01/del01-reviewer-report.md',
      '../../evidence/2026-12-07-del01/del01-implementer-handback.md',
    ],
  },
  verification: {
    build: 'b83f27c0d9477f3ae236aeef05d65f27c6351c8a',
    outcomes: {
      V1: {
        kind: 'passed',
        observation: 'Closed workerd-ceiling-refusal-counterparts in PR #538 (merged b83f27c0d9477f3ae236aeef05d65f27c6351c8a, v0.1.191, 10/10 CI Gate GREEN including Central Worker workerd 1/2 & 2/2): Independent Sol Verifier 01a250e3 VERIFIED at c762f9add (both workerd ceiling-refusal tests matching Tokio oracles + module-cycle ratchet + fmt/clippy/review-checks), Fresh Sol Reviewer 01a2511e APPROVED for source and local verification soundness pending hosted CI, and hosted CI passed 10/10.',
        evidence: '../../evidence/2026-12-07-del01/del01-verifier-report.md',
      },
    },
  },
});
