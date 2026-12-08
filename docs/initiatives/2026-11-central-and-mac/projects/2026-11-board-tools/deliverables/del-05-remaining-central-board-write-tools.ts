import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-05',
  title: 'Remaining Central board write tools (area_*, project_*, deliverable_*, issue_*, role_*, dependency_*, backlog_*, reference_*) over /mcp/workspace and switchboard-workspace-ports (M2)',
  destination: {
    page: 'index.html',
    fragment: 'DEL-05',
  },
  scope: {
    needs: ['N1'],
    rules: ['R5'],
    designItems: ['M5'],
    issues: [
      { id: 'area-project-deliverable-issue-write-tools', title: 'Wire area_*, project_*, deliverable_*, and issue_* writes over /mcp/workspace and switchboard-workspace-ports' },
      { id: 'role-dependency-backlog-reference-write-tools', title: 'Wire role_*, dependency_*, backlog_*, and reference_* writes over /mcp/workspace and switchboard-workspace-ports' },
      { id: 'cli-and-mcp-parity-for-remaining-board-writes', title: 'Verify /mcp/workspace and unified CLI parity and typed refusals for all remaining Central board write tools' },
    ],
    verificationChecks: ['V5'],
  },
  implementation: {
    // 2026-12-07, M0/M1 Lead baaccc59: slice 1 #494 (710d0a60d) and slice 2 #506 (30caa34c8) added the write
    // tools (git log --diff-filter=A on origin/main). The parity issue stays open: it is the V5.1/V5.2 gap.
    closedIssues: ['area-project-deliverable-issue-write-tools', 'role-dependency-backlog-reference-write-tools'],
    candidate: '30caa34c8797e6681ce79a93ce0028cc8e47e92e',
    evidence: ['index.html#DEL-05'],
  },
  verification: {
    build: '959fac3cd3fdefa19b5017887bc2b5e238193a24',
    outcomes: {
      V5: {
        kind: 'blocked',
        reason: "Case 3 was observed passing by Verifier codex-local 01a24c4b at 959fac3cd: the board writes are refused on /mcp/session and /mcp/coordination, the workspace port's dependency tree excludes collaboration-protocol, and the module-cycle ratchet passed. Open: cases 1 and 2. Joined tests drive real Central through the CLI's Rust library, while the compiled CLI runs only against FakeCentralToolPort. No compiled-CLI-to-real-Central comparison of results and typed refusals exists yet.",
      },
    },
  },
});
