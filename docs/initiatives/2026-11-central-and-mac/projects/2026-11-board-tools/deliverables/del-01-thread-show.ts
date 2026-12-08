import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-01',
  title: 'thread_show MCP and CLI over CentralToolPort',
  destination: {
    page: 'index.html',
    fragment: 'DEL-01',
  },
  scope: {
    needs: ['N1'],
    rules: ['R1'],
    designItems: ['M1'],
    issues: [
      { id: 'central-tool-port-seam', title: 'Add shared CentralToolPort and LinkToolOutput contract' },
      { id: 'thread-show-mcp-and-cli', title: 'Wire thread_show on MCP and CLI with readiness precedence and removed-input refusals' },
      { id: 'merge-pr-477-v0-1-169', title: 'Merge PR #477 at v0.1.169 after independent verification' },
    ],
    verificationChecks: ['V1'],
  },
  implementation: {
    closedIssues: [
      'central-tool-port-seam',
      'thread-show-mcp-and-cli',
      'merge-pr-477-v0-1-169',
    ],
    candidate: '58c1f45fee32411a87afb204c1edc10ac9154001',
  },
  verification: {
    build: '58c1f45fee32411a87afb204c1edc10ac9154001',
    outcomes: {
      V1: {
        kind: 'passed',
        observation: 'Scoped carry-forward from Sol verification at f7b3a5ecc to merged PR #477 (58c1f45fe, v0.1.169) covers the unchanged served MCP/CLI handler path: the four direct request and result handler files are byte-identical across f7b3a5ecc and 58c1f45fe (the full tree diff also includes PR #476 wrong-machine link behavior and message-system status mapping, so joined-link behavior stays outside this claim). At f7b3a5ecc: served MCP, compiled CLI, Hegel property, readiness precedence, removed-input refusal, CLI help, ordinary architecture checks, and the unblessed ratchet passed; the literal blanket switchboard-* check found two pre-existing edges; the six-package run reported 668 passes and two Host prerequisite failures; seven negative controls failed at their intended assertions. Recorded limits: R9 pending fields deferred to DEL-03 and joined live Host-to-Central journey deferred to staging.',
        evidence: '../../work-logs/worklog-2026-11-28.html#DEL-01-evidence',
      },
    },
  },
});
