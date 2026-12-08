import { defineDesign, defineNeed, defineRule, defineRealization, defineCheck } from './design-sdk.generated.ts';

export default defineDesign({
  pages: [
    { id: 'overview', title: 'Schedules and runs', href: 'overview.html', icon: 'file' },
    { id: 'home', title: 'Schedules and runs (19 Nov 8b)', href: 'index.html', icon: 'file' },
    { id: 'initiative', title: 'Central and the Mac: the initiative', href: '../../index.html', icon: 'folder' },
  ],
  mapGroups: [],
  acceptances: [
    {
      deliverableId: 'DEL-01',
      build: '45f43fc070bf36c9b2c1f01b97666809a036763c',
      evidence: '../../work-logs/2026-12-01-initiative-worklog-and-decisions.html#v-schedules-approvals',
    },
    {
      deliverableId: 'DEL-02',
      build: '3c0c2a810b8aa0a5664ddafb8e29448e9ce3526e',
      evidence: '../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a23ec4-0626-76e3-a86d-d1d1fc77186e',
    },
  ],
  records: [
    defineNeed({
      id: 'N1',
      title: 'Agents manage recurring schedules and inspect run logs through Central',
      statement: 'Agents create, update, disable, and inspect recurring schedules and their run logs across Macs through Central.',
    }),
    defineRule({
      id: 'R1',
      title: 'Central stores automation schedules behind a thin port and runs timer plans atomically',
      statement: 'Central persists recurring automation schedules behind switchboard-coordination-ports, handles SetAutomation and DisableAutomation, and advances timer plans atomically with agent-automation isolated.',
      governedBy: ['D1', 'initiative/D87'],
      serves: ['N1'],
    }),
    defineRealization({
      id: 'M1',
      title: 'Central schedule storage and automation timer engine behind switchboard-coordination-ports',
      statement: 'Central automation storage tables, SetAutomation and DisableAutomation handlers, and timer plans isolated behind switchboard-coordination-ports provide schedule storage.',
      realizes: ['R1'],
    }),
    defineCheck({
      id: 'V1',
      title: 'Central schedule storage and firing parity on Tokio and Cloudflare',
      statement: 'Tokio and Cloudflare tests verify recurring schedule creation, disabling, and timer firing inside Central storage.',
      journey: 'index.html#DEL-01',
      unverified: 'Run-log persistence and /mcp/coordination port wiring belong to DEL-02 (per owner D100).',
      cases: [
        {
          given: 'a SetAutomation request with a valid cadence submitted to Central',
          expect: 'Central stores the automation row and schedules its next due firing from the injected clock',
        },
        {
          given: 'a DisableAutomation request submitted for an active schedule',
          expect: 'Central disables the schedule and prevents further firings after the change commits',
        },
        {
          given: 'the injected clock advancing across multiple cadence intervals',
          expect: 'Central fires each due occurrence once without duplicate runs on restart',
        },
      ],
      checks: ['R1'],
    }),
    defineRule({
      id: 'R2',
      title: 'Mac schedule and run-log tools mount strictly on /mcp/coordination via switchboard-coordination-ports',
      statement: 'Mac schedule and run-log tools mount strictly on /mcp/coordination using switchboard-coordination-ports only, exposing U16 history and CO3 invariants with agent-automation isolated.',
      governedBy: ['D1', 'mac-cutover/D35', 'initiative/D86', 'initiative/D87'],
      serves: ['N1'],
    }),
    defineRealization({
      id: 'M2',
      title: 'Mac /mcp/coordination schedule and run-log handlers over switchboard-coordination-ports',
      statement: 'Mac /mcp/coordination and unified CLI schedule handlers depending only on switchboard-coordination-ports, Central run-log queries, and wake delivery serve U16 and CO3.',
      realizes: ['R2'],
    }),
    defineCheck({
      id: 'V2',
      title: 'End-to-end /mcp/coordination schedule creation, firing, U16 run logs, and CO3 proofs',
      statement: 'Integration, architecture, and staging tests verify /mcp/coordination mounting, switchboard-coordination-ports isolation, U16 run-log inspection, and CO3 invariants.',
      journey: 'index.html#DEL-02',
      unverified: 'Blocked on DEL-01 and wakes/DEL-02.',
      cases: [
        {
          given: 'an agent creating a recurring schedule through /mcp/coordination and inspecting it through the unified CLI',
          expect: 'both surfaces show the same schedule state, cadence, and next run time while /mcp/session and /mcp/workspace do not expose schedule tools',
        },
        {
          given: 'dependency checks on the schedule tool handlers and agent-automation boundary',
          expect: 'DEL-01 and DEL-02 depend only on switchboard-coordination-ports, keeping agent-automation isolated behind its thin port',
        },
        {
          given: 'a recurring schedule firing across Central and delivering to a target Mac session',
          expect: 'Central records the U16 run-log entry with outcome and timestamps readable by callers',
        },
        {
          given: 'a disabled or expired schedule evaluated under CO3 boundary conditions',
          expect: 'no late firing executes and the run log records the terminal status cleanly',
        },
      ],
      checks: ['R2'],
    }),
  ],
});
