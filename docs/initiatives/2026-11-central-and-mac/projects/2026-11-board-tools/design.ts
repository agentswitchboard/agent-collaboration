import { defineDesign, defineNeed, defineRule, defineRealization, defineCheck } from './design-sdk.generated.ts';

export default defineDesign({
  acceptances: [
    {
      deliverableId: 'DEL-01',
      build: '58c1f45fee32411a87afb204c1edc10ac9154001',
      evidence: '../../work-logs/worklog-2026-11-28.html#DEL-01-evidence',
    },
  ],
  pages: [
    { id: 'overview', title: 'Board and work-log tools', href: 'overview.html', icon: 'file' },
    { id: 'home', title: 'Board and work-log tools (19 Nov 9a)', href: 'index.html', icon: 'file' },
    { id: 'initiative', title: 'Central and the Mac: the initiative', href: '../../index.html', icon: 'folder' },
  ],
  mapGroups: [],
  records: [
    defineNeed({
      id: 'N1',
      title: 'Agents use Central boards and work logs through MCP and CLI',
      statement: 'Agents inspect, search, update, and coordinate on Central boards and work trails through MCP and CLI without local board state.',
    }),
    defineRule({
      id: 'R1',
      title: 'thread_show routes MCP and CLI reads through CentralToolPort',
      statement: 'The thread_show tool routes MCP and CLI reads through CentralToolPort with typed refusals, readiness precedence, and removed-input rejection.',
      governedBy: ['initiative/D87'],
      serves: ['N1'],
    }),
    defineRealization({
      id: 'M1',
      title: 'CentralToolPort seam and thread_show handlers',
      statement: 'Shared CentralToolPort, LinkToolOutput, and thread command dispatch serve thread_show across MCP and CLI.',
      realizes: ['R1'],
    }),
    defineCheck({
      id: 'V1',
      title: 'Served MCP, compiled CLI, and Hegel proofs for thread_show',
      statement: 'Served MCP, compiled CLI, and Hegel tests verify thread_show routing, typed refusals, readiness order, and removed-input rejection.',
      journey: 'index.html#DEL-01',
      unverified: 'Joined live Host, real link, and Native Central thread journey and adapter InOutbox projection remain outside the unit and served-seam proof.',
      cases: [
        {
          given: 'an admitted thread_show call on served MCP and compiled CLI',
          expect: 'both routes submit one identical Workspace Show request with workspace ID and render the same thread text',
        },
        {
          given: 'a Router reporting RouterNotReady before an unknown caller calls thread_show',
          expect: 'the service returns RouterNotReady with zero caller lookups and zero port submissions',
        },
        {
          given: 'removed legacy inputs such as includeRedacted, projectId, project, or protocolVersion',
          expect: 'MCP returns typed RemovedInput and CLI refuses the flags before sending any request',
        },
      ],
      checks: ['R1'],
    }),
    defineRule({
      id: 'R2',
      title: 'Nine read, list, search, resolve, leave, work-trail, and workspace tools reuse CentralToolPort',
      statement: 'The nine read, list, search, resolve, leave, work-trail, and workspace tools reuse CentralToolPort with typed removed-input refusals on MCP and CLI.',
      governedBy: ['initiative/D79', 'initiative/D87'],
      serves: ['N1'],
    }),
    defineRealization({
      id: 'M2',
      title: 'Shared link tool request mappings, item renderers, and CLI group dispatch',
      statement: 'Shared link tool request mappings, item renderers, and CLI group dispatch implement the nine board and workspace tools.',
      realizes: ['R2'],
    }),
    defineCheck({
      id: 'V2',
      title: 'Independent verification of the nine board and workspace tools',
      statement: 'Independent verification proves all nine tools across served MCP, compiled CLI, Hegel properties, and wrong-build controls.',
      journey: 'index.html#DEL-02',
      unverified: 'Parked branch feat/mac-board-tools at d5a0e4e44 has not yet passed independent Verifier and Reviewer gates or live link journeys.',
      cases: [
        {
          given: 'project_show, post_show, thread_list, post_list, post_search, work_trail_show, and workspace_list calls',
          expect: 'each submits the exact Central WorkspaceOperation and formats items and pagination cursors consistently across MCP and CLI',
        },
        {
          given: 'thread_resolve and thread_leave calls with caller-supplied or minted request IDs',
          expect: 'caller IDs pass through unchanged and omitted IDs mint UUIDv7 values from the injected clock',
        },
        {
          given: 'removed flags on any of the nine carried commands on MCP or CLI',
          expect: 'both surfaces emit identical RemovedInput output and send nothing to Central',
        },
      ],
      checks: ['R2'],
    }),
    defineRule({
      id: 'R3',
      title: 'thread_post, request_status, and R9 pending overlay expose in-flight board writes',
      statement: 'The thread_post and request_status tools and the R9 pending overlay report in-flight and settled board writes accurately through CentralToolPort.',
      governedBy: ['initiative/D87'],
      serves: ['N1'],
    }),
    defineRealization({
      id: 'M3',
      title: 'Outbox write tracking and R9 pending post overlay',
      statement: 'Outbox write tracking and pending overlay rendering expose thread_post, request_status, and pending post state on MCP and CLI.',
      realizes: ['R3'],
    }),
    defineCheck({
      id: 'V3',
      title: 'Submission, pending overlay, and settlement proofs for thread_post and request_status',
      statement: 'Joined tests prove thread_post, request_status, and R9 pending overlay through submission, pending visibility, and settlement.',
      journey: 'index.html#DEL-03',
      unverified: 'Not yet built; requires DEL-02 verification and outbox-to-tool read wiring.',
      cases: [
        {
          given: 'a thread_post write accepted into the Mac outbox while the Central link is temporarily unavailable',
          expect: 'request_status reports the pending outbox write and thread post listings display the R9 pending overlay',
        },
        {
          given: 'the link reconnects and Central confirms the thread_post write',
          expect: 'request_status settles to the confirmed Central answer and the pending overlay clears without duplicate posts',
        },
        {
          given: 'a thread_post write that expires or is refused by Central',
          expect: 'request_status reports the typed refusal or expiry reason with no silent drop',
        },
      ],
      checks: ['R3'],
    }),
    defineRule({
      id: 'R4',
      title: 'thread_create, thread_join, area_list, Workspace+Thread inbox tools on /mcp/workspace, and work-log alignment',
      statement: 'DEL-04 exposes thread_create, thread_join, area_list, inbox_fetch and inbox_acknowledge on Workspace and Thread scopes mounted on /mcp/workspace, and 20 November work-log alignment.',
      governedBy: ['D1', 'D2', 'initiative/D87'],
      serves: ['N1'],
    }),
    defineRealization({
      id: 'M4',
      title: 'Board creation, membership, area, Workspace+Thread inbox, and work-log handlers on /mcp/workspace',
      statement: 'Board tool handlers on /mcp/workspace implement thread creation, joining, area listing, Option 2A Workspace and Thread inbox tools, and aligned work-log contracts.',
      realizes: ['R4'],
    }),
    defineCheck({
      id: 'V4',
      title: 'End-to-end proofs for create, join, area, Workspace+Thread inbox, and work-log tools',
      statement: 'End-to-end MCP, CLI, and Central tests prove thread creation, joining, area listing, Workspace and Thread inbox paging, and aligned work-log writes.',
      journey: 'index.html#DEL-04',
      unverified: 'Not yet built; waits on DEL-03.',
      cases: [
        {
          given: 'an agent listing areas, creating a thread in an area, and joining that thread through /mcp/workspace and CLI',
          expect: 'Central creates the thread, enrolls the participant, and allows immediate thread_post calls',
        },
        {
          given: 'inbox_fetch and inbox_acknowledge calls on Workspace and Thread scopes over /mcp/workspace (Option 2A)',
          expect: 'unread notices page cleanly and acknowledgements advance the cursor without losing newer items',
        },
        {
          given: 'work-log writes and reads aligned with the 20 November schema decision',
          expect: 'entries persist with validated tags and read back identically on MCP and CLI',
        },
      ],
      checks: ['R4'],
    }),
    defineRule({
      id: 'R5',
      title: 'Remaining Central board write operations wire through /mcp/workspace and switchboard-workspace-ports',
      statement: 'Remaining Central board write tools (area_*, project_*, deliverable_*, issue_*, role_*, dependency_*, backlog_*, reference_*) mount on /mcp/workspace through switchboard-workspace-ports.',
      governedBy: ['D2', 'mac-cutover/D35'],
      serves: ['N1'],
    }),
    defineRealization({
      id: 'M5',
      title: 'Remaining Central board write MCP and CLI handlers over switchboard-workspace-ports',
      statement: 'Workspace port adapters, /mcp/workspace handlers, and unified CLI subcommands expose all remaining Central board write operations.',
      realizes: ['R5'],
    }),
    defineCheck({
      id: 'V5',
      title: 'End-to-end proofs for remaining Central board write operations on /mcp/workspace',
      statement: 'Served /mcp/workspace, compiled CLI, and Central tests prove all remaining board write families through switchboard-workspace-ports.',
      journey: 'index.html#DEL-05',
      unverified: 'Not yet built; M2 follow-on deliverable behind DEL-04.',
      cases: [
        {
          given: 'area_*, project_*, deliverable_*, and issue_* write calls over /mcp/workspace and CLI',
          expect: 'each submits its typed WorkspaceOperation through switchboard-workspace-ports and persists atomically in Central',
        },
        {
          given: 'role_*, dependency_*, backlog_*, and reference_* write calls over /mcp/workspace and CLI',
          expect: 'each enforces Central validation rules and returns identical structured results and typed refusals across MCP and CLI',
        },
        {
          given: 'dependency checks on the remaining board write handlers and /mcp/session or /mcp/coordination endpoints',
          expect: 'board write tools mount exclusively on /mcp/workspace through switchboard-workspace-ports without depending on collaboration-protocol',
        },
      ],
      checks: ['R5'],
    }),
  ],
});
