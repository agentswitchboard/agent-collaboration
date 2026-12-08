import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-03',
  title: 'thread_post, request_status (#16), and R9 pending overlay',
  destination: {
    page: 'index.html',
    fragment: 'DEL-03',
  },
  scope: {
    needs: ['N1'],
    rules: ['R3'],
    designItems: ['M3'],
    issues: [
      { id: 'thread-post-over-outbox', title: 'Wire thread_post through CentralToolPort and the Mac outbox' },
      { id: 'request-status-tool-16', title: 'Expose request_status (#16) for caller-owned outgoing board and mail writes' },
      { id: 'r9-pending-overlay', title: 'Add R9 pending overlay to thread and post listings' },
    ],
    verificationChecks: ['V3'],
  },
  implementation: {
    // 2026-12-07, M0/M1 Lead baaccc59: all three built in #480 (28d8344ea). thread_post and request_status
    // link tools, outgoing-write port (outgoing_write_tools.rs) and own-posts overlay
    // (link_tool_own_posts.rs) were added there (git log --diff-filter=A on origin/main).
    closedIssues: ['thread-post-over-outbox', 'request-status-tool-16', 'r9-pending-overlay'],
    candidate: '28d8344ea77d61638a60dd89974d55b47d39f7ec',
    evidence: ['index.html#DEL-03'],
  },
  verification: {
    build: '959fac3cd3fdefa19b5017887bc2b5e238193a24',
    outcomes: {
      V3: {
        kind: 'blocked',
        reason: "Needs a joined test (Implementer work): an outbox write while the link is down, then reconnect, settlement, the pending overlay clearing, and expiry or refusal, driven MCP to custody to real Central. Today's MCP tests use FakeCentralToolPort. Verifier codex-local 01a24c4b, 2026-12-06, at 959fac3cd.",
      },
    },
  },
});
