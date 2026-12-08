import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-02',
  title: 'Nine read, list, search, resolve, leave, work-trail, and workspace tools',
  destination: {
    page: 'index.html',
    fragment: 'DEL-02',
  },
  scope: {
    needs: ['N1'],
    rules: ['R2'],
    designItems: ['M2'],
    issues: [
      { id: 'group-1-project-and-post-show', title: 'Build project_show and post_show on MCP and CLI' },
      { id: 'group-2-lists-search-and-work-trail', title: 'Build thread_list, post_list, post_search, and work_trail_show' },
      { id: 'group-3-resolve-and-leave', title: 'Build thread_resolve and thread_leave with clock-minted UUIDv7 request IDs' },
      { id: 'group-4-workspace-list-and-cli-removed-flags', title: 'Build workspace_list and unified CLI removed-flag refusals' },
    ],
    verificationChecks: ['V2'],
  },
  implementation: {
    closedIssues: [
      'group-1-project-and-post-show',
      'group-2-lists-search-and-work-trail',
      'group-3-resolve-and-leave',
      'group-4-workspace-list-and-cli-removed-flags',
    ],
    // d5a0e4e44 was a branch commit of #480; main carries it as the squash merge 28d8344ea.
    candidate: '28d8344ea77d61638a60dd89974d55b47d39f7ec',
  },
});
