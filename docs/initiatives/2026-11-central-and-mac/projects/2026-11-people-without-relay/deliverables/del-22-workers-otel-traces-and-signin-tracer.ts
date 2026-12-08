import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-22',
  title: 'M2c-1: Cloudflare Workers OTel observability.traces and scrubbed SignInTracer spans',
  destination: {
    page: 'index.html',
    fragment: 'DEL-22',
  },
  scope: {
    rules: ['R5'],
    issues: [
      {
        id: 'workers-otel-observability-config',
        title: 'Enable native Cloudflare Workers observability.traces in wrangler config and worker-tracer.ts fail-open adapter',
      },
      {
        id: 'scrubbed-signin-tracer-port',
        title: 'Add SignInTracer port with strict zero-secret attribute scrubbing across 6 hot-path spans',
      },
      {
        id: 'tracer-unit-and-dual-host-proof',
        title: 'Verify scrubbed tracing spans and fail-open behavior on both Node and Cloudflare workerd',
      },
    ],
    verificationChecks: ['V4'],
  },
  // 2026-12-07, Web UI Lead (antigravity-local f680c58d): merged in switchboard PR #67 as fa19e62db13862c9483f0ba1a8f79b03b7e04b15
  // (5/5 CI green). Sidekick provenance: Implementer codex-local 01a250a5 (gpt-6.2-sol high, OpenAI); Verifier antigravity-local
  // cad58689 (gemini-4-neon high, Gemini != OpenAI, VERIFIED); Reviewer antigravity-local 7330c2b4 (gemini-4-neon high, Gemini != OpenAI,
  // APPROVED P0:0 P1:0).
  implementation: {
    closedIssues: [
      'workers-otel-observability-config',
      'scrubbed-signin-tracer-port',
      'tracer-unit-and-dual-host-proof',
    ],
    candidate: 'fa19e62db13862c9483f0ba1a8f79b03b7e04b15',
    evidence: ['index.html#DEL-22'],
  },
  verification: {
    build: 'fa19e62db13862c9483f0ba1a8f79b03b7e04b15',
    outcomes: {
      V4: {
        kind: 'passed',
        observation: "PR #67 (fa19e62db13862c9483f0ba1a8f79b03b7e04b15) verified by cross-lineage Gemini Neon Verifier (cad58689, VERIFIED) and reviewed by separate Gemini Neon Reviewer (7330c2b4, APPROVED P0:0 P1:0) with 5/5 GitHub Actions CI green. Native cloudflare:workers tracing.enterSpan wraps worker setup and 5 hot-path spans with strict attribute scrubbing and fail-open fallback; direct person-link and dual-host Node/workerd proofs remain green. Live Cloudflare staging trace export awaits staging deploy.",
        evidence: 'index.html#DEL-22',
      },
    },
  },
});
