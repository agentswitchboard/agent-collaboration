import { defineChoice, defineRuling } from './design-sdk.generated.ts';

export default [
  defineChoice({
    id: 'D1',
    title: 'Ledger #4: added board tools, inbox contract alignment, and 20 November work-log timing',
    sources: [
      {
        href: 'index.html#D1-source',
        excerpt: 'three added tools, the inbox contract, the work-log timing',
      },
    ],
    question: 'How should DEL-04 handle the three tools missing from the 17 November list (thread_create, thread_join, area_list), the Central inbox contract mismatch, and the 20 November work-log schema changes?',
    options: [
      {
        id: 'add-three-align-inbox-and-worklog',
        title: 'Add thread_create, thread_join, and area_list, align Central inbox contract, and include the 20 November work-log schema changes in DEL-04',
      },
      {
        id: 'add-three-defer-worklog-schema',
        title: 'Add thread_create, thread_join, area_list, and inbox alignment in DEL-04; defer the 20 November work-log schema changes to a later slice',
      },
      {
        id: 'keep-f4-fifteen-only',
        title: 'Build only the 17 November tools that fit existing Central operations and defer new operations until after Milestone 2',
      },
    ],
    recommended: {
      option: 'add-three-align-inbox-and-worklog',
      by: {
        alias: 'initiative-lead',
        role: 'lead',
      },
    },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-words',
      decidedOn: '2026-11-28',
      chosen: 'add-three-align-inbox-and-worklog',
      decision: 'Add thread_create, thread_join, and area_list, align Central inbox contract, and include the 20 November work-log schema changes in DEL-04',
      source: {
        href: 'index.html#D1-answer',
        excerpt: 'we cannto release if if thers no fucitonal board?',
        verbatim: true
      }
    },
  }),
  defineRuling({
    id: 'D2',
    title: 'Option 2A inbox scopes on /mcp/workspace for DEL-04 and M2 DEL-05 for remaining Central board write ops',
    sources: [
      {
        href: '../../work-logs/worklog-2026-11-28.html#board-tools-D2',
        excerpt: 'Option 2A',
      },
    ],
    statement: 'DEL-04 ships inbox_fetch and inbox_acknowledge on Central\'s tested Workspace + Thread scopes mounted on /mcp/workspace (Option 2A, 28 Nov 2026). M2 DEL-05 wires the remaining Central board write operations (area_*, project_*, deliverable_*, issue_*, role_*, dependency_*, backlog_*, reference_*) over /mcp/workspace and switchboard-workspace-ports.',
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-accepted',
      decidedOn: '2026-11-28',
      source: {
        href: '../../work-logs/worklog-2026-11-28.html#board-tools-D2',
        excerpt: 'Option 2A',
      },
    },
  }),
] as const;
