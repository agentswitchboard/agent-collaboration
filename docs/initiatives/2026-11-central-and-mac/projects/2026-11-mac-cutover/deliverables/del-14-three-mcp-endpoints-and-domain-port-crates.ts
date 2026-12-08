import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-14',
  title: 'Three MCP endpoints (/mcp/session, /mcp/coordination, /mcp/workspace) and thin domain port crates (pulled into M1)',
  destination: {
    page: 'index.html',
    fragment: 'DEL-14',
  },
  scope: {
    rules: [
      'R9',
      'R48',
    ],
    issues: [
      { id: 'extract-central-tool-port-and-leaf-enums', title: 'Extract central-tool-port with shared refusal and status leaf enums so the crate graph stays acyclic' },
      { id: 'split-coordination-and-workspace-port-crates', title: 'Split switchboard-coordination-ports and switchboard-workspace-ports out of collaboration-protocol and detach switchboard-message-system and REAL_TEST_DEV' },
      { id: 'serve-three-isolated-mcp-endpoints-manifest-v4', title: 'Serve isolated stateless /mcp/session, /mcp/coordination, and /mcp/workspace (ServiceManifest v4, legacy /mcp 404) with workspaceId required on /mcp/workspace request_status' },
      { id: 'update-unified-cli-and-eight-seams', title: 'Route unified agent-collaboration CLI groups to owning endpoints and update all 8 host, client, provider, and inventory seams' },
    ],
    verificationChecks: [
      'V14',
    ],
  },
  implementation: {
    // 2026-12-07, M0/M1 Lead baaccc59: built in #480 (28d8344ea; mcp_endpoint.rs added there per git log on
    // origin/main). Issue 4 stays open until seams vii and viii are witnessed.
    closedIssues: [
      'extract-central-tool-port-and-leaf-enums',
      'split-coordination-and-workspace-port-crates',
      'serve-three-isolated-mcp-endpoints-manifest-v4',
    ],
    candidate: '28d8344ea77d61638a60dd89974d55b47d39f7ec',
    evidence: ['index.html#DEL-14'],
  },
  verification: {
    build: '959fac3cd3fdefa19b5017887bc2b5e238193a24',
    outcomes: {
      V14: {
        kind: 'blocked',
        reason: "Observed by Verifier codex-local 01a24c4b at 959fac3cd. V14.1: served endpoints, wrong-endpoint refusals, stateless init, and legacy /mcp returning 404 on a real listener. V14.2: the compiled CLI on each family, with workspaceId required. V14.3: no collaboration-protocol edge in the resolved crate graphs; REAL_TEST_DEV is a dev-edge allowlist. Open: V14.4 seams vii (a provider-originated session_inspect with its wrong-endpoint controls) and viii (combined workspace plus session inventory through the three endpoints), per verification.html:173.",
      },
    },
  },
});
