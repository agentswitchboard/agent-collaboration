import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-16',
  title: 'D119 Part 1 — session_admission and approval-gated YOLO (session_full_access) on durable_action_approvals',
  destination: {
    page: 'index.html',
    fragment: 'DEL-16',
  },
  scope: {
    needs: ['N4'],
    rules: ['R45', 'R46', 'R47'],
    issues: [
      {
        id: 'd119-durable-action-kinds-and-dual-gate',
        title: 'Add session_admission and session_full_access on durable_action_approvals (zero table rebuild), join_request_store kind isolation, Sign-in revision pins, and Mac owner intersecting active D92 workspace member + fresh 2FA gate (P1 / p1-a / D128)',
      },
      {
        id: 'd119-retire-unapproved-host-sock-admit',
        title: 'Retire unapproved host.sock auto-admit: bare codex-router session admit raises pending approval with zero credentials/token; approved --approval-id registers via SessionAdmissionApproval with created_by_person_id = Mac owner and 0600 Hop 1 token',
      },
      {
        id: 'd119-approval-gated-full-access-and-contracts',
        title: 'Gate non-OwnerSocket bypassPermissions create/elevation on single-use ConsumeSessionFullAccess, forward same-Mac MCP fullAccessApprovalId, refuse cross-Mac fullAccessApprovalId, and regenerate Specta TS workspace-governance contracts',
      },
    ],
    verificationChecks: ['V12'],
  },
  implementation: {
    closedIssues: [
      'd119-durable-action-kinds-and-dual-gate',
      'd119-retire-unapproved-host-sock-admit',
      'd119-approval-gated-full-access-and-contracts',
    ],
    candidate: '065c99acd988f260bcc240d1028f09ed64faff2f',
  },
});
