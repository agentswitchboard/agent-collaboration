import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-04',
  title: 'thread_create, thread_join, area_list, Option 2A Workspace+Thread inbox tools on /mcp/workspace, and 20 Nov work-log alignment',
  destination: {
    page: 'index.html',
    fragment: 'DEL-04',
  },
  scope: {
    needs: ['N1'],
    rules: ['R4'],
    designItems: ['M4'],
    issues: [
      { id: 'thread-create-join-and-area-list', title: 'Build thread_create, thread_join, and area_list on /mcp/workspace and CLI' },
      { id: 'inbox-contract-and-tools', title: 'Build inbox_fetch and inbox_acknowledge on Workspace and Thread scopes mounted on /mcp/workspace (Option 2A, D2)' },
      { id: 'work-log-schema-alignment', title: 'Align work-log write and read tools with the 20 November schema' },
    ],
    verificationChecks: ['V4'],
  },
  implementation: {
    // 2026-12-07, M0/M1 Lead baaccc59: create_thread, list_areas, add_work_trail_entry and the inbox tools
    // were introduced in #480 (28d8344ea), per git log -S on origin/main. The reconciliation audit's e502d5e51
    // (#483) added the workspace, area and project create CLI, not these tools.
    closedIssues: ['thread-create-join-and-area-list', 'inbox-contract-and-tools', 'work-log-schema-alignment'],
    candidate: '28d8344ea77d61638a60dd89974d55b47d39f7ec',
    evidence: ['index.html#DEL-04'],
  },
  verification: {
    build: '959fac3cd3fdefa19b5017887bc2b5e238193a24',
    outcomes: {
      V4: {
        kind: 'blocked',
        reason: "Case 2 (Workspace and Thread inbox paging and acknowledgement over served /mcp/workspace into real Tokio Central) was observed passing by Verifier codex-local 01a24c4b at 959fac3cd. Open: case 1, the newly joined participant posting at once in the same journey with the compiled CLI against real Central; case 3, a tagged work-log entry read back identically by MCP and the compiled CLI. Compiled-CLI tests run only against FakeCentralToolPort today.",
      },
    },
  },
});
