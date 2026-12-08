#!/usr/bin/env node
// Generates docs/initiatives/2026-11-central-and-mac/index.html from
// initiative.generated.json (typed design records) using clickable Mermaid
// flowcharts + <ex-overview-details> right-hand sidebar panels (matching
// overview-pages.md and the owner's visual overview mock) while Demistify
// Lead updates <ex-initiative-overview> upstream.

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const INIT_DIR = path.resolve(__dirname, '..');
const data = JSON.parse(fs.readFileSync(path.join(INIT_DIR, 'initiative.generated.json'), 'utf8'));

const ARCHIVE_PROJECTS = new Set([
  'central-path',
  'mac-side',
  'sign-in',
  'first-message',
  'link-and-mac-core',
]);

const MILESTONES = [
  {
    id: 'M0',
    node: 'ms_M0',
    shape: 'round',
    short: 'M0 · Foundation & Map',
    title: 'M0 · Foundation & Reviewed Map',
    summary: 'Reviewed typed baseline on main: Central engine & login (16/16), Mac session store (2/2), Central board (cross-host receipt open).',
    deliverables: [
      'central-foundation/DEL-01', 'central-foundation/DEL-02', 'central-foundation/DEL-03',
      'central-foundation/DEL-06', 'central-foundation/DEL-07', 'central-foundation/DEL-08',
      'central-foundation/DEL-09', 'central-foundation/DEL-10', 'central-foundation/DEL-11',
      'central-foundation/DEL-12', 'central-foundation/DEL-13', 'central-foundation/DEL-14',
      'central-foundation/DEL-15', 'central-foundation/DEL-16', 'central-foundation/DEL-17',
      'central-foundation/DEL-18', 'mac-foundation/DEL-01', 'mac-foundation/DEL-08',
      'central-board/DEL-01',
    ],
  },
  {
    id: 'M1',
    node: 'ms_M1',
    shape: 'round',
    short: 'M1 · Enrolled Macs (Prod Live)',
    title: 'M1 · Enrolled Macs & Auth Web UI (Prod Live)',
    summary: 'Production Switchboard live on askluna-production across Sunbook & Sunclaw (messaging, board tools, 3 MCPs, direct Person WS, auth.getagentswitchboard.com Version 97fe1930, 5/5 live smoke PASS).',
    crossRepo: [
      'switchboard-ui/DEL-UI-1..2 (merged & live on auth.getagentswitchboard.com)',
    ],
    deliverables: [
      'link-calls/DEL-04', 'board-tools/DEL-01', 'board-tools/DEL-02', 'board-tools/DEL-03',
      'board-tools/DEL-04', 'board-tools/DEL-05', 'mac-cutover/DEL-14',
      'staging/DEL-01', 'staging/DEL-02', 'staging/DEL-03', 'staging/DEL-04',
      'staging/DEL-05', 'staging/DEL-06', 'staging/DEL-07', 'staging/DEL-08', 'staging/DEL-09',
      'people-without-relay/DEL-09', 'people-without-relay/DEL-16', 'people-without-relay/DEL-17',
      'people-without-relay/DEL-18', 'people-without-relay/DEL-19', 'people-without-relay/DEL-20',
      'messages/DEL-02', 'messages/DEL-03', 'messages/DEL-04', 'messages/DEL-05', 'messages/DEL-06',
    ],
  },
  {
    id: 'M2',
    node: 'ms_M2',
    shape: 'round',
    short: 'M2 · Autonomous Agents (v0.1.181 · Approvals Closing)',
    title: 'M2 · Autonomous Agents, Approvals & Machines (v0.1.181)',
    summary: 'Goal #1 + Goal #2 + interactive session admit (#523, v0.1.181, migs 0001–0027), Release 1a (#526, merged 959fac3cd), and Switchboard #59 (merged f44e320c1 after joint a03 E2E) are on main; DEL-15 Parent Approvals (#525), Track A messages/DEL-09 (D124/D125), link-calls/DEL-14, and approvals/DEL-08 close next.',
    crossRepo: [
      'switchboard-ui/DEL-UI-3..4 (LIVE in prod 97fe1930; CI 5/5 speedups merged at 798485618 cutting CI ~60m -> 10m55s at 100% fuzz parity, D115; PR #59 merged at f44e320c1 after joint a03 live browser E2E)',
      'switchboard-ui/DEL-UI-5 (later in Switchboard; backend DEL-21 merged on main)',
    ],
    deliverables: [
      'sessions/DEL-01', 'sessions/DEL-16', 'sessions/DEL-03',
      'wakes/DEL-01', 'wakes/DEL-02',
      'schedules-and-runs/DEL-01', 'schedules-and-runs/DEL-02',
      'notices/DEL-01', 'link-calls/DEL-13', 'link-calls/DEL-14',
      'approvals/DEL-01', 'approvals/DEL-02', 'approvals/DEL-03', 'approvals/DEL-04',
      'approvals/DEL-06', 'approvals/DEL-08', 'approvals/DEL-12', 'approvals/DEL-14', 'approvals/DEL-15',
      'people-without-relay/DEL-21',
      'workspace-collaboration/DEL-01', 'workspace-collaboration/DEL-02',
      'messages/DEL-09',
    ],
  },
  {
    id: 'M2b',
    node: 'ms_M2b',
    shape: 'round',
    short: 'M2b · Multi-Person Workspaces',
    title: 'M2b · Multi-Person Workspaces (Parallel after M2 · D116, D119–D123, D126)',
    summary: 'Central workspace_members + D92 person ∩ workspace enforcement + migration 0028 shared durable approval envelope + D118 MVP2 + paired Web UI (workspace-collaboration/D8–D10 settled per D126; migration 0028 held until #525 merges and reviewed DEL-04 handoff clears).',
    crossRepo: [
      'switchboard-ui/workspace-members & D118 /approvals/<id> card (feat/m2b-web-ui active after #59; D118 card stays design-only / unshipped until all D122 gates clear, including Router #525)',
    ],
    deliverables: ['workspace-collaboration/DEL-04'],
  },
  {
    id: 'M3',
    node: 'ms_M3',
    shape: 'round',
    short: 'M3 · Read, Storage & Search (Spec WIP)',
    title: 'M3 · Sessions Read, Storage, Search & Two-Mac TUI MVP (D127)',
    summary: 'Full M3/M4 spec active with Fable (D127): single-writer SQLite log, batched streaming saves, search (DEL-13), typed read slice, and 2-Mac tokio-quiche TUI watch/scroll/switch/search across Claude ACP, Cursor, Antigravity (live serving gated on D104; proposed pre-M2b organization-owner boundary pending decision, with D116/D92 membership enforced as soon as M2b activates; approved stubs sessions/DEL-22..23 + daemon-gateway-tui/DEL-08 + derived proposal approvals/DEL-16).',
    deliverables: [
      'session-stream/DEL-11', 'session-stream/DEL-12', 'session-stream/DEL-13', 'session-stream/DEL-14',
      'mac-cutover/DEL-11', 'mac-cutover/DEL-15',
      'daemon-gateway-tui/DEL-01', 'daemon-gateway-tui/DEL-03', 'daemon-gateway-tui/DEL-07',
      'daemon-gateway-tui/DEL-02', 'daemon-gateway-tui/DEL-04',
    ],
    requiredPendingStubs: [
      { id: 'sessions/DEL-22', title: 'Person ListSessions over Central Person WS', authority: 'approved stub (D127); pre-M2b org-owner proposal (D116/D92 on M2b activation); pending typed authoring' },
      { id: 'sessions/DEL-23', title: 'Central short-lived signed person session-access ticket', authority: 'approved stub (D127); pre-M2b org-owner proposal (D116/D92 on M2b activation); pending typed authoring' },
      { id: 'daemon-gateway-tui/DEL-08', title: 'Central daemon introduction binding gateway to the right Mac', authority: 'approved stub (D127); pending typed authoring' },
      { id: 'approvals/DEL-16', title: 'Per-session person approval listing (sessionId on RequestSummary + filter)', authority: 'derived stub proposal (standing no-orphan rule); pending owner membership diff & typed authoring' },
    ],
  },
  {
    id: 'M4',
    node: 'ms_M4',
    shape: 'round',
    short: 'M4 · TUI Driving & Approvals (Spec WIP)',
    title: 'M4 · TUI Full Driving & TUI Approvals (D127)',
    summary: 'Full driving from the OpenCode TUI: prompt, steer/queue, edit/cancel queued, interrupt, durable receipts, and TUI approvals/questions over Central Person WS (approved stub daemon-gateway-tui/DEL-11).',
    deliverables: [],
    requiredLaterObligations: ['session-stream/DEL-15', 'session-stream/DEL-16', 'daemon-gateway-tui/DEL-05'],
    requiredPendingStubs: [
      { id: 'daemon-gateway-tui/DEL-11', title: 'TUI approvals & questions over Central Person WS', authority: 'approved stub (D127); pending typed authoring' },
    ],
  },
  {
    id: 'M5a',
    node: 'ms_M5a',
    shape: 'round',
    short: 'M5a · Harness Core',
    title: 'M5a · Harness Trait & Controller Core (Shared Gate · D109)',
    summary: 'Acceptance of harness-contract/DEL-07 (piece 2c, A4/A5, harness-contract/D86 layout gate) unlocks parallel M5b & M5c; also extracts controller (DEL-06), store interface (DEL-10), Antigravity Neon (DEL-12), joined Mac sessions (sessions/DEL-14).',
    deliverables: [
      'harness-contract/DEL-07', 'harness-contract/DEL-06',
      'harness-contract/DEL-10', 'harness-contract/DEL-12', 'sessions/DEL-14',
    ],
  },
  {
    id: 'M5b',
    node: 'ms_M5b',
    shape: 'round',
    short: 'M5b · Claude SDK',
    title: 'M5b · Claude Native SDK Harness (Parallel after M5a · D107, D109)',
    summary: 'Replaces Claude ACP adapter with native Claude SDK harness filling the identical M3/M4 item & retiring Claude ACP (D107, D109).',
    deliverables: ['harness-contract/DEL-11'],
  },
  {
    id: 'M5c',
    node: 'ms_M5c',
    shape: 'round',
    short: 'M5c · Codex App-Server',
    title: 'M5c · Codex App-Server Harness (Parallel after M5a · D108, D109)',
    summary: 'Moves Codex app-server behind the provider trait filling the identical M3/M4 item + Luna examples + D57 registration (D108, D109).',
    deliverables: ['harness-contract/DEL-02', 'sessions/DEL-19'],
  },
  {
    id: 'M5d',
    node: 'ms_M5d',
    shape: 'round',
    short: 'M5d · Hardening & Fly Linux',
    title: 'M5d · Transport Hardening & Fly Linux VM (Parallel after M4 · D127)',
    summary: 'Lossy/roaming network hardening (daemon-gateway-tui/DEL-06) plus non-Keychain Linux/Fly key custody & enrollment (approved stub sessions/DEL-24).',
    deliverables: [],
    requiredLaterObligations: ['daemon-gateway-tui/DEL-06'],
    requiredPendingStubs: [
      { id: 'sessions/DEL-24', title: 'Linux/Fly non-Keychain key custody & machine enrollment', authority: 'approved stub (D127); pending typed authoring' },
    ],
  },
  {
    id: 'M5e',
    node: 'ms_M5e',
    shape: 'round',
    short: 'M5e · Many-to-Many & Retention',
    title: 'M5e · Many-to-Many Topology & Letting Go of Old Sessions (D127)',
    summary: 'Multi-machine/multi-client topology under M2b workspace membership (approved stub daemon-gateway-tui/DEL-09) plus automatic old-log retention (session-stream/DEL-17).',
    deliverables: [],
    requiredLaterObligations: ['session-stream/DEL-17'],
    requiredPendingStubs: [
      { id: 'daemon-gateway-tui/DEL-09', title: 'Many-to-Many multi-daemon mux & multi-client fanout under M2b membership', authority: 'approved stub (D127); pending typed authoring' },
    ],
  },
  {
    id: 'M6',
    node: 'ms_M6',
    shape: 'hex',
    short: 'M6 · Full Integration & Packaging',
    title: 'M6 · Full Integration, Legacy Retirement & Mac Packaging',
    summary: 'Integrates all 4 harnesses + TUI + multi-person workspaces, deletes old doors & Tailscale exposure, and proves clean launchd fresh install.',
    deliverables: [
      'mac-cutover/DEL-01', 'mac-cutover/DEL-12', 'mac-cutover/DEL-03',
      'mac-cutover/DEL-04', 'mac-cutover/DEL-05',
    ],
  },
  {
    id: 'M7',
    node: 'ms_M7',
    shape: 'round',
    short: 'M7 · iPhone Client (Stub)',
    title: 'M7 · iPhone Client over Thin Links (D127)',
    summary: 'Thin-link qualification (approved stub daemon-gateway-tui/DEL-10) and dedicated native iPhone client project (iphone-client/DEL-01) for watch, search, drive, and approvals on mobile links.',
    deliverables: [],
    requiredPendingStubs: [
      { id: 'daemon-gateway-tui/DEL-10', title: 'Thin-link qualification & adaptive roaming heuristics profile', authority: 'approved stub (D127); pending typed authoring' },
      { id: 'iphone-client/DEL-01', title: 'Native iPhone client (watch, search, drive, approvals)', authority: 'approved stub (D127); pending typed authoring' },
    ],
  },
];

const PROJECT_META = {
  'central-foundation':      { label: 'Central Engine & Login',     group: 'lv0', shortMilestones: ['M0'] },
  'mac-foundation':          { label: 'Mac Session Store',          group: 'lv0', shortMilestones: ['M0'] },
  'central-board':           { label: 'Central Board & Mail',       group: 'lv0', shortMilestones: ['M0'] },
  'link-calls':              { label: 'Link Calls',                 group: 'lv1', shortMilestones: ['M1', 'M2'] },
  'staging':                 { label: 'Staging & Checks',           group: 'lv1', shortMilestones: ['M1'] },
  'people-without-relay':    { label: 'Direct Person Access',       group: 'lv1', shortMilestones: ['M1', 'M2'] },
  'messages':                { label: 'Cross-Mac Messages',         group: 'lv1', shortMilestones: ['M1', 'M5c'] },
  'board-tools':             { label: 'Board & Work-Log Tools',     group: 'lv1', shortMilestones: ['M1'] },
  'sessions':                { label: 'Sessions Registry (Track A)',       group: 'lv2', shortMilestones: ['M2', 'M5a', 'M5c'], trackNote: 'Track A Router pipeline authority (D109): M2 core merged & staging-proven (#485, #510, #513, #520 0600 credentials.sqlite, #521 mig 0027 portable sessions, #522 Hop 1 MCP + create_admitted + cross-Mac CreateSession); follow-up Mac ReattachSession + Option B (D114) and M5a/M5c joined controller remain.' },
  'wakes':                   { label: 'Cross-Mac Wakes',                   group: 'lv2', shortMilestones: ['M2'] },
  'schedules-and-runs':      { label: 'Schedules & Runs',                  group: 'lv2', shortMilestones: ['M2'] },
  'notices':                 { label: 'Isolated Notices',                  group: 'lv2', shortMilestones: ['M2'] },
  'approvals':               { label: 'Approvals & Questions',             group: 'lv2', shortMilestones: ['M2'] },
  'workspace-collaboration': { label: 'Workspace Collaboration',           group: 'lv2', shortMilestones: ['M2', 'M2b'] },
  'session-stream':          { label: 'Session Stream',                    group: 'trackA', shortMilestones: ['M3', 'M4', 'M5e'] },
  'harness-contract':        { label: 'Unified Harness Contract',          group: 'trackA', shortMilestones: ['M5a', 'M5b', 'M5c'] },
  'daemon-gateway-tui':      { label: 'Daemon -> Gateway -> TUI',          group: 'trackB', shortMilestones: ['M3', 'M4', 'M5d', 'M5e', 'M7'] },
  'iphone-client':           { label: 'iPhone Client (Stub)',              group: 'trackB', shortMilestones: ['M7'] },
  'mac-cutover':             { label: 'Mac Cutover & Read Slice (Track A)',group: 'lv6', shortMilestones: ['M1', 'M3', 'M6'], trackNote: 'Owns Track A Stage 1 read-slice types & schema export (DEL-11 in M3), Stage 2 M2-admission-gated /mcp/session serving (DEL-15 in M3), 3 MCP endpoints (DEL-14 in M1), and M6 legacy door retirement & launchd packaging.' },
};

// Verified merged PR receipts on main (6766fecb1, v0.1.180) where typed Demistify acceptance is still catching up
const MERGED_PR_NOTES = {
  'board-tools/DEL-05': 'PR #506 merged on main (30caa34c8); remaining board write tools over /mcp/workspace',
  'link-calls/DEL-13': 'PR #487 merged on main & staging-proven live on a02 + a03 via Goal #2 Cross-Mac CreateSession (#522)',
  'people-without-relay/DEL-21': 'PR #490 merged on main (9e4e9e3f, v0.1.179) & staging-proven on a02 + a03',
  'sessions/DEL-01': 'Merged (#485, #521 mig 0027 portable sessions Option A) & staging-proven on a02 + a03',
  'sessions/DEL-16': 'Merged (#510, #513, #520 0600 credentials.sqlite + Antigravity + fast text + D76) & staging-proven on a02 + a03',
  'sessions/DEL-03': 'Merged (#522 Hop 1 per-session MCP proof, create_admitted(), Cross-Mac CreateSession) & staging-proven on a02 + a03',
  'wakes/DEL-01': 'Merged & verifier-passed (cd0659f22); live staging-proven on a02 + a03',
  'wakes/DEL-02': 'Merged (#504, #507, #509, #512, #517 migs 0018/0020 + D99 keep-warm) & staging-proven on a02 + a03 (7/7 wakes Accepted)',
  'schedules-and-runs/DEL-01': 'Merged (#515 mig 0023) on main (Tokio + Workerd)',
  'schedules-and-runs/DEL-02': 'Merged (#515) Mac /mcp/coordination & CLI schedule/run tools on main',
  'notices/DEL-01': 'Merged (#518, 0a049403d) O2 bad-notice isolation & damaged notice-window history on main',
  'approvals/DEL-03': 'Merged & live-proven via Workspace Bot on a02 + a03',
  'approvals/DEL-04': 'Merged on main (machine-link approval dispatch)',
  'approvals/DEL-06': 'Merged on main (destinations & parent answers)',
  'approvals/DEL-14': 'Merged (#516, e250c54fc, mig 0026) canonical provenance & RecordOwnerDecision',
  'approvals/DEL-12': 'Merged (#519, 9f175b6f6) Mac Approval Core; live Claude default-mode tool approval scheduled in Step 7 after prod Sunbook enrolls',
  'workspace-collaboration/DEL-01': 'Merged (#508, #511 mig 0022) bilateral collaborations + 3-checkpoint enforcement',
  'workspace-collaboration/DEL-02': 'Merged (#514 mig 0024 -> #521 mig 0027 Workspace Bot D112) & 7/7 staging-proven on a02 + a03',
};

function esc(s) {
  return String(s ?? '')
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;');
}

// Unified Mermaid color slots shared across ALL milestone and project diagrams
// (index.html #milestones-pic, #projects-pic, and milestones.html #milestone-map):
//   slot6 (Green)  = Done / Closed / Merged on main
//   slot1 (Blue)   = In progress
//   slot5 (Rose)   = Blocked / Dependency-held
//   slot4 (Violet) = Open / Not started
function normalizeStatus(deliv) {
  const s = deliv?.state || 'planned';
  if (s === 'accepted') return { word: 'Done', tone: 'done', slot: 'slot6', reason: '' };
  if (MERGED_PR_NOTES[deliv?.id]) {
    return { word: 'Merged on main', tone: 'done', slot: 'slot6', reason: '' };
  }
  if (s === 'implementation-in-progress' || s === 'awaiting-verification' || s === 'ready-for-acceptance') {
    const label = s === 'awaiting-verification' ? 'awaiting verification' : s === 'ready-for-acceptance' ? 'ready for acceptance' : '';
    return { word: 'In progress', tone: 'note', slot: 'slot1', reason: label };
  }
  if (s === 'dependency-blocked' || s === 'design-blocked') {
    const firstReason = deliv?.progress?.reason || deliv?.reasons?.[0] || '';
    return { word: 'Blocked', tone: 'risk', slot: 'slot5', reason: firstReason };
  }
  return { word: 'Not started', tone: 'planned', slot: 'slot4', reason: '' };
}

function rollupStatus(deliverables) {
  if (!deliverables.length) return { word: 'Not started', tone: 'planned', slot: 'slot4' };
  const statuses = deliverables.map(normalizeStatus);
  if (statuses.every(x => x.word === 'Done')) return { word: 'Done', tone: 'done', slot: 'slot6' };
  if (statuses.every(x => x.word === 'Done' || x.word === 'Merged on main')) {
    return { word: 'Merged on main', tone: 'done', slot: 'slot6' };
  }
  if (statuses.some(x => x.word === 'In progress' || x.word === 'Done' || x.word === 'Merged on main')) {
    return { word: 'In progress', tone: 'note', slot: 'slot1' };
  }
  if (statuses.some(x => x.word === 'Blocked')) return { word: 'Blocked', tone: 'risk', slot: 'slot5' };
  return { word: 'Not started', tone: 'planned', slot: 'slot4' };
}

// Single completion calculation shared by BOTH the Milestones Mermaid graph and
// the milestone sidebar panels. Evaluates every required ID (registered core
// deliverables, required later obligations, and required pending stub homes)
// against its live record and state so:
// - Missing, pending-authoring, or unpromoted (`kind !== 'core'`) obligations
//   keep the milestone open (preventing premature Done status)
// - Authoring, promoting, and accepting every required obligation moves BOTH
//   surfaces to Done
function computeMilestoneCompletion(m, deliverablesById) {
  const pendingStubMeta = new Map((m.requiredPendingStubs || []).map(s => [s.id, s]));
  const requiredIds = [
    ...m.deliverables,
    ...(m.requiredLaterObligations || []),
    ...(m.requiredPendingStubs || []).map(s => s.id),
  ];
  const coreRecords = [];
  const pendingObligations = [];
  let doneCount = 0;

  for (const id of requiredIds) {
    const rec = deliverablesById[id];
    const stub = pendingStubMeta.get(id);
    if (!rec) {
      pendingObligations.push({
        id,
        title: stub ? stub.title : id,
        missing: true,
        detail: stub ? stub.authority : 'required record missing from input',
      });
      continue;
    }
    if (rec.kind !== 'core') {
      pendingObligations.push({
        id,
        title: rec.title || (stub ? stub.title : id),
        missing: false,
        detail: stub ? stub.authority : 'pending owner design review before promotion to core',
      });
      continue;
    }
    coreRecords.push(rec);
    if (rec.state === 'accepted') doneCount += 1;
  }

  const totalRequired = requiredIds.length;
  const coreStatuses = coreRecords.map(normalizeStatus);
  let status;
  if (totalRequired > 0 && doneCount === totalRequired && pendingObligations.length === 0) {
    status = { word: 'Done', tone: 'done', slot: 'slot6' };
  } else if (coreStatuses.some(x => x.word === 'In progress') || doneCount > 0) {
    status = { word: 'In progress', tone: 'note', slot: 'slot1' };
  } else if (coreStatuses.some(x => x.word === 'Blocked')) {
    status = { word: 'Blocked', tone: 'risk', slot: 'slot5' };
  } else {
    status = { word: 'Not started', tone: 'planned', slot: 'slot4' };
  }

  return { requiredIds, coreRecords, pendingObligations, doneCount, totalRequired, status };
}

function formatDeliverableRow(d) {
  const ns = normalizeStatus(d);
  const prNoteText = MERGED_PR_NOTES[d.id];
  const prNote = prNoteText ? ` · <strong>${esc(prNoteText)}</strong>` : '';
  // Suppress generic "Start the scoped issues" when a merged PR receipt already explains what remains
  const showReason = ns.reason && !(prNoteText && ns.reason.toLowerCase().includes('start the scoped issues'));
  const suffix = showReason ? ` — <small>${esc(ns.reason)}</small>` : '';
  return `<li><ex-badge tone="${ns.tone}">${ns.word}</ex-badge> <code>${esc(d.id.split('/')[1])}</code> ${esc(d.title)}${prNote}${suffix}</li>`;
}

// Gather all active core deliverables (legacy session-stream/DEL-01,02 retired to 'later' under session-stream/D21)
const allCoreDeliverables = Object.values(data.deliverables).filter(
  d => d.kind === 'core'
);
const totalAccepted = allCoreDeliverables.filter(d => d.state === 'accepted').length;
const totalBuiltOrAccepted = allCoreDeliverables.filter(
  d => d.state === 'accepted' || Boolean(MERGED_PR_NOTES[d.id])
).length;
const totalCore = allCoreDeliverables.length;

const projectDeliverables = {};
for (const d of allCoreDeliverables) {
  const proj = d.id.split('/')[0];
  (projectDeliverables[proj] ??= []).push(d);
}

// Compute live project-to-project dependency edges from blockedBy (active projects only)
const edgeSet = new Set();
for (const d of allCoreDeliverables) {
  const dst = d.id.split('/')[0];
  if (!PROJECT_META[dst]) continue;
  for (const dep of d.blockedBy || []) {
    const src = dep.split('/')[0];
    if (src !== dst && PROJECT_META[src]) {
      edgeSet.add(`${src}-->${dst}`);
    }
  }
}

// Reachability-preserving iterative reduction so the Projects diagram stays clean
// even when reciprocal project-level dependencies exist (e.g. mac-cutover <-> session-stream).
// Removing an edge only when target remains reachable via the CURRENT kept edge set
// guarantees 100% identical reachability to the original project graph.
const sortedEdges = [...edgeSet].sort();
const keptAdj = {};
for (const e of sortedEdges) {
  const [a, b] = e.split('-->');
  (keptAdj[a] ??= new Set()).add(b);
}
function isReachable(graph, start, target) {
  const visited = new Set();
  const stack = [...(graph[start] || [])];
  while (stack.length) {
    const cur = stack.pop();
    if (cur === target) return true;
    if (visited.has(cur)) continue;
    visited.add(cur);
    for (const nxt of graph[cur] || []) stack.push(nxt);
  }
  return false;
}
for (const e of sortedEdges) {
  const [a, b] = e.split('-->');
  keptAdj[a].delete(b);
  if (!isReachable(keptAdj, a, b)) {
    keptAdj[a].add(b);
  }
}
const reducedEdges = [];
for (const [a, targets] of Object.entries(keptAdj)) {
  for (const b of targets) reducedEdges.push(`${a}-->${b}`);
}
reducedEdges.sort();

// Verify exact reachability preservation (0 lost pairs)
const origAdj = {};
for (const e of sortedEdges) {
  const [a, b] = e.split('-->');
  (origAdj[a] ??= new Set()).add(b);
}
const allProjects = Object.keys(PROJECT_META);
for (const a of allProjects) {
  for (const b of allProjects) {
    if (a === b) continue;
    if (isReachable(origAdj, a, b) !== isReachable(keptAdj, a, b)) {
      throw new Error(`Project graph reduction broke reachability for ${a} -> ${b}`);
    }
  }
}

function nodeIdForProject(p) {
  return 'proj_' + p.replaceAll('-', '_');
}

// Build Milestones Mermaid using one shared completion calculation
const milestoneCompletions = new Map(
  MILESTONES.map(m => [m.id, computeMilestoneCompletion(m, data.deliverables)])
);
const milestoneClassBuckets = { slot6: [], slot1: [], slot5: [], slot4: [] };
const milestoneLines = ['flowchart LR'];
for (const m of MILESTONES) {
  const { status: st } = milestoneCompletions.get(m.id);
  milestoneClassBuckets[st.slot].push(m.node);
  const shape = m.shape === 'hex' ? `{{${JSON.stringify(m.short)}}}` : `([${JSON.stringify(m.short)}])`;
  milestoneLines.push(`  ${m.node}${shape}`);
}
milestoneLines.push(
  '  ms_M0 --> ms_M1 --> ms_M2',
  '  ms_M2 --> ms_M2b',
  '  ms_M0 --> ms_M3',
  '  ms_M2 --> ms_M3',
  '  ms_M3 --> ms_M4 --> ms_M5a',
  '  ms_M4 --> ms_M5d',
  '  ms_M2 --> ms_M5a',
  '  ms_M5a --> ms_M5b',
  '  ms_M5a --> ms_M5c',
  '  ms_M5d --> ms_M5e',
  '  ms_M2b --> ms_M5e',
  '  ms_M5b --> ms_M6',
  '  ms_M5c --> ms_M6',
  '  ms_M5e --> ms_M6',
  '  ms_M6 --> ms_M7'
);
for (const [slot, nodes] of Object.entries(milestoneClassBuckets)) {
  if (nodes.length) milestoneLines.push(`  class ${nodes.join(',')} ${slot}`);
}

// Build Projects Mermaid grouped cleanly by Milestone & Track A / Track B
const GROUPS = [
  { id: 'lv0', title: 'M0 · Foundation on Main' },
  { id: 'lv1', title: 'M1 · Enrolled Macs & Direct Access' },
  { id: 'lv2', title: 'M2 & M2b · Autonomous Agents & Workspaces' },
  { id: 'trackA', title: 'Track A · Harness & Sessions (M3–M5)' },
  { id: 'trackB', title: 'Track B · Daemon -> Gateway -> TUI (M3)' },
  { id: 'lv6', title: 'M6 · Cutover & Packaging' },
];

const projClassBuckets = { slot6: [], slot1: [], slot5: [], slot4: [] };
const projLines = ['flowchart TB'];
for (const g of GROUPS) {
  projLines.push(`  subgraph ${g.id}["${g.title}"]`);
  projLines.push('    direction LR');
  for (const [pKey, meta] of Object.entries(PROJECT_META)) {
    if (meta.group !== g.id) continue;
    const ds = projectDeliverables[pKey] || [];
    const st = rollupStatus(ds);
    const nid = nodeIdForProject(pKey);
    projClassBuckets[st.slot].push(nid);
    projLines.push(`    ${nid}["${meta.label}"]`);
  }
  projLines.push('  end');
}
for (const e of reducedEdges) {
  const [a, b] = e.split('-->');
  projLines.push(`  ${nodeIdForProject(a)} --> ${nodeIdForProject(b)}`);
}
for (const [slot, nodes] of Object.entries(projClassBuckets)) {
  if (nodes.length) projLines.push(`  class ${nodes.join(',')} ${slot}`);
}

// Build <ex-overview-details> panels for Milestones and Projects
const sidebarPanels = [];

for (const m of MILESTONES) {
  const { coreRecords, pendingObligations, doneCount, totalRequired, status: st } = milestoneCompletions.get(m.id);
  const byProj = {};
  for (const d of coreRecords) {
    const p = d.id.split('/')[0];
    (byProj[p] ??= []).push(d);
  }
  const sections = Object.entries(byProj).map(([p, list]) => {
    const pTitle = PROJECT_META[p]?.label || p;
    const pDone = list.filter(d => d.state === 'accepted').length;
    const pHref = data.projects[p]?.firstPage || `projects/2026-11-${p}/overview.html`;
    const rows = list.map(formatDeliverableRow).join('\n          ');
    return `        <p><strong><a href="${esc(pHref)}">${esc(pTitle)}</a></strong> (${pDone}/${list.length})</p>
        <ul>
          ${rows}
        </ul>`;
  }).join('\n');

  const laterSection = pendingObligations.length
    ? `\n        <p><strong>Required ${esc(m.id)} obligations (pending typed authoring or promotion to core)</strong></p>\n        <ul>\n          ${pendingObligations.map(o => `<li><ex-badge tone="planned">Not started</ex-badge> <code>${esc(o.id)}</code> ${esc(o.title)} — <small>${esc(o.detail)}</small></li>`).join('\n          ')}\n        </ul>`
    : '';

  const crossRepoSection = (m.crossRepo || []).length
    ? `\n        <p><strong>Cross-repo Switchboard Web UI</strong></p>\n        <ul>\n          ${m.crossRepo.map(item => `<li>${esc(item)}</li>`).join('\n          ')}\n        </ul>`
    : '';

  const summaryText = pendingObligations.length
    ? `${m.summary} ${m.id} stays open until all required obligations (including pending stub homes) are authored, promoted to core, and accepted.`
    : m.summary;
  const progressLabel = ((m.requiredLaterObligations || []).length || (m.requiredPendingStubs || []).length)
    ? 'Required deliverables accepted'
    : 'Core deliverables accepted';

  sidebarPanels.push(`      <ex-overview-details id="${m.node}" label="${esc(m.title)}">
        <p><ex-badge tone="${st.tone}">${st.word}</ex-badge> ${esc(summaryText)}</p>
        <ex-progress compact label="${progressLabel}" value="${doneCount}" max="${totalRequired}"></ex-progress>
${sections}${laterSection}${crossRepoSection}
        <p><a href="milestones.html#${m.id}"><strong>Open ${m.id} milestone details →</strong></a></p>
      </ex-overview-details>`);
}

for (const [pKey, meta] of Object.entries(PROJECT_META)) {
  const ds = projectDeliverables[pKey] || [];
  const st = rollupStatus(ds);
  const doneCount = ds.filter(d => d.state === 'accepted').length;
  const pInfo = data.projects[pKey] || {};
  const pHref = pInfo.firstPage || `projects/2026-11-${pKey}/overview.html`;
  const msLinks = meta.shortMilestones.map(m => `<a href="milestones.html#${m}">${m}</a>`).join(' · ');
  const trackPara = meta.trackNote ? `\n        <p><strong>Cross-track role:</strong> ${esc(meta.trackNote)}</p>` : '';
  const rowsHtml = ds.length
    ? `        <ul>\n          ${ds.map(formatDeliverableRow).join('\n          ')}\n        </ul>`
    : '        <p><em>Stub project — typed deliverables pending Project Lead authoring.</em></p>';

  sidebarPanels.push(`      <ex-overview-details id="${nodeIdForProject(pKey)}" label="${esc(meta.label)}">
        <p><ex-badge tone="${st.tone}">${st.word}</ex-badge> ${esc(pInfo.achieves || '')}</p>${trackPara}
        <ex-progress compact label="Core deliverables accepted" value="${doneCount}" max="${ds.length}"></ex-progress>
        <p><strong>Milestones:</strong> ${msLinks}</p>
${rowsHtml}
        <p><a href="${esc(pHref)}"><strong>Open Project Overview →</strong></a></p>
      </ex-overview-details>`);
}

// Build compact Project Status table rows
const tableRows = Object.entries(PROJECT_META).map(([pKey, meta]) => {
  const ds = projectDeliverables[pKey] || [];
  const st = rollupStatus(ds);
  const doneCount = ds.filter(d => d.state === 'accepted').length;
  const builtCount = ds.filter(d => d.state === 'accepted' || Boolean(MERGED_PR_NOTES[d.id])).length;
  const pInfo = data.projects[pKey] || {};
  const pHref = pInfo.firstPage || `projects/2026-11-${pKey}/overview.html`;
  const msLinks = meta.shortMilestones.map(m => `<a href="milestones.html#${m}">${m}</a>`).join(' · ');
  const progressLabel = builtCount > doneCount ? 'merged/accepted' : 'accepted';
  return `          <tr>
            <td><ex-badge tone="${st.tone}">${st.word}</ex-badge></td>
            <td><a href="${esc(pHref)}"><strong>${esc(meta.label)}</strong></a></td>
            <td>${msLinks}</td>
            <td><ex-progress label="${progressLabel}" value="${builtCount}" max="${ds.length}"></ex-progress></td>
            <td>${esc(pInfo.achieves || '')}</td>
          </tr>`;
}).join('\n');

// Gather pending owner-open choices (excluding withdrawn on-hold session-stream/D2,D3,D4)
const HELD_SKIP = new Set(['session-stream/D2', 'session-stream/D3', 'session-stream/D4']);
const allRecords = Array.isArray(data.records) ? data.records : Object.values(data.records || {});
const openOwnerChoices = allRecords.filter(
  r => r?.authority?.state === 'owner-open' && !HELD_SKIP.has(r.id)
);
const agentUnreviewed = allRecords.filter(r => r?.authority?.state === 'agent-decided');

const pendingRows = openOwnerChoices.length
  ? openOwnerChoices.map(r => {
      const destPage = r.destination?.page;
      const destFrag = r.id === 'harness-contract/D60' ? 'the-choice' : r.destination?.fragment;
      const href = destPage ? (destFrag ? `${destPage}#${destFrag}` : destPage) : 'decisions.html';
      const proj = r.id.split('/')[0];
      return `          <tr>
            <td><ex-badge tone="question">Owner choice</ex-badge></td>
            <td><code>${esc(proj)}</code></td>
            <td><a href="${esc(href)}"><code>${esc(r.id)}</code> ${esc(r.title || r.question || '')}</a></td>
          </tr>`;
    }).join('\n')
  : `          <tr><td colspan="3">No open typed choices in <code>initiative.generated.json</code> (active narrative choices live on <a href="projects/2026-11-session-stream/m3-stage-1-design.html">M3 Stage 1 Design</a> and <a href="decisions.html">All Decisions</a>).</td></tr>`;

const html = `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width,initial-scale=1">
  <title>Central and the Mac — Initiative Overview</title>
  <meta name="demistify-records" content="./records.generated.js">
  <link rel="stylesheet" href="https://demistify.getagentstudio.dev/v1/theme.css">
  <script type="module" src="https://demistify.getagentstudio.dev/v1/runtime.js"></script>
  <link rel="stylesheet" href="./overview-layout.css">
</head>
<body>
  <ex-nav for="content" src="./navigation.generated.json"></ex-nav>
  <ex-document id="content">
    <h1>Central and the Mac</h1>
    <p>Switchboard Central, enrolled Macs, TUI streaming, and unified harnesses. Click any milestone or project box below to open its deliverables and links in the sidebar. <strong>Last refreshed: 2026-12-06 13:50 EST</strong> (prod Central &amp; Switchboard live on <code>v0.1.181</code>; M2 Release 1a <code>#526</code>, Switchboard <code>#59</code>, and Track C <code>#529</code>/<code>sunstack#265</code> merged; <code>D119</code>–<code>D127</code> settled).</p>
    <p><a href="milestones.html"><strong>Milestones (M0–M7)</strong></a> · <a href="decisions-2026-12-06-non-m3-owner-review.html"><strong>6 Dec Non-M3 Settled (D124–D126)</strong></a> · <a href="decisions-2026-12-06-owner-review.html">6 Dec Morning Settled (D119–D123)</a> · <a href="decisions.html">All Decisions</a> · <a href="work-logs.html">Work Logs</a></p>

    <ex-grid cols="2" data-width="canvas">
      <div>
        <ex-progress compact label="Core deliverables merged on main or accepted" value="${totalBuiltOrAccepted}" max="${totalCore}"></ex-progress>
        <ex-progress compact label="Typed Demistify acceptance recorded" value="${totalAccepted}" max="${totalCore}"></ex-progress>
      </div>
      <div><p><strong>Diagram &amp; badge color key (same across Milestones &amp; Projects):</strong> <ex-badge tone="done">Green · Done / Merged</ex-badge> <ex-badge tone="note">Blue · In progress</ex-badge> <ex-badge tone="risk">Rose · Blocked / Held</ex-badge> <ex-badge tone="planned">Violet · Open / Not started</ex-badge></p></div>
    </ex-grid>

    <h2 id="milestones">Milestones</h2>
    <ex-mermaid id="milestones-pic" data-width="canvas" label="Cross-project milestones M0 through M7 (D106, D109, D127). Click any milestone to inspect its deliverables in the sidebar."><script type="text/plain">
${milestoneLines.join('\n')}
</script></ex-mermaid>

    <h2 id="projects">Projects by milestone &amp; architecture track</h2>
    <p>Active projects grouped by milestone and the <code>D109</code> two-track split (<strong>Track A · Harness &amp; Sessions</strong> → <strong>Track B · Daemon → Gateway → TUI</strong>). Arrows show live transitive-reduced deliverable dependencies from <code>initiative.generated.json</code>. Click any box to open its details in the sidebar.</p>
    <ex-mermaid id="projects-pic" data-width="canvas" label="All ${Object.keys(PROJECT_META).length} active projects grouped by milestone and architecture track. Click any project box to open its deliverables and Project Overview link in the sidebar."><script type="text/plain">
${projLines.join('\n')}
</script></ex-mermaid>

    <h2 id="project-status">Project status</h2>
    <div class="ex-table-scroll" data-width="canvas">
      <table id="projects-table">
        <thead>
          <tr>
            <th scope="col">Status</th>
            <th scope="col">Project</th>
            <th scope="col">Milestones</th>
            <th scope="col">Built / Accepted</th>
            <th scope="col">What It Achieves</th>
          </tr>
        </thead>
        <tbody>
${tableRows}
        </tbody>
      </table>
    </div>
    <details id="historical-records">
      <summary>Historical records (5 read-only archive folders, 0 deliverables)</summary>
      <ul>
        <li><a href="projects/2026-11-central-path/index.html">Central Path records</a> (3 cited decisions)</li>
        <li><a href="projects/2026-11-mac-side/index.html">Mac Side records</a> (19 cited decisions)</li>
        <li><a href="projects/2026-11-sign-in/index.html">Sign-in records</a> (12 cited decisions)</li>
        <li><a href="projects/2026-11-first-message/index.html">First Message records</a> (original two-Mac design &amp; 3 decisions)</li>
        <li><a href="projects/2026-11-link-and-mac-core/index.html">Link &amp; Mac Core records</a> (message routing &amp; 6 decisions)</li>
      </ul>
    </details>

    <h2 id="pending-decisions">Pending decisions</h2>
    <p>Generated from <code>initiative.generated.json</code> (${openOwnerChoices.length} open typed owner choices · ${agentUnreviewed.length} agent decisions on <a href="decisions.html">All Decisions</a>).</p>
    <div class="ex-table-scroll" data-width="canvas">
      <table>
        <thead>
          <tr>
            <th scope="col">Kind</th>
            <th scope="col">Project</th>
            <th scope="col">Decision</th>
          </tr>
        </thead>
        <tbody>
${pendingRows}
        </tbody>
      </table>
    </div>

    <h2 id="work-logs">Work logs</h2>
    <ul>
      <li><a href="work-logs/2026-12-06-initiative-worklog.html"><strong>2026-12-06 · Initiative Work Log</strong></a> (<a href="work-logs/2026-12-06-initiative-worklog-full-account.html">Full account</a>)</li>
      <li><a href="work-logs/2026-12-04-initiative-worklog.html"><strong>2026-12-04 · Initiative Work Log</strong></a> (<a href="work-logs/2026-12-04-initiative-worklog-full-account.html">Full account</a>)</li>
      <li><a href="work-logs/2026-12-02-initiative-worklog.html">2026-12-02 · Initiative Work Log</a> (<a href="work-logs/2026-12-02-m2-worklog.html">M2 Work Log</a>)</li>
      <li><a href="work-logs/2026-12-01-initiative-worklog-and-decisions.html">2026-12-01 · Initiative Work Log &amp; Decisions</a> (<a href="work-logs/2026-12-01-initiative-worklog-and-decisions-full-account.html">Full account</a>)</li>
      <li><a href="work-logs/2026-11-30-prod-cutover-and-m2-kickoff.html">2026-11-30 · Production Cutover &amp; M2 Kickoff</a></li>
      <li><a href="work-logs.html">All work logs →</a></li>
    </ul>

    <div hidden id="sidebar-cards">
${sidebarPanels.join('\n\n')}
    </div>
  </ex-document>
</body>
</html>
`;

fs.writeFileSync(path.join(INIT_DIR, 'index.html'), html, 'utf8');
console.log(`Wrote index.html: ${totalAccepted}/${totalCore} core deliverables accepted, ${MILESTONES.length} milestones, ${Object.keys(PROJECT_META).length} active projects, ${reducedEdges.length} project edges, ${openOwnerChoices.length} open choices.`);
