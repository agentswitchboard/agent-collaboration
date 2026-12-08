import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-04',
  title: 'Human workspace membership (workspace_members) and person ∩ workspace enforcement (M2b)',
  destination: {
    page: 'program-design.html',
    fragment: 'architecture',
  },
  scope: {
    needs: ['N3'],
    rules: ['R4', 'R5', 'R6', 'R7', 'R8', 'R9'],
    designItems: ['M3', 'M4', 'M5', 'M6', 'M7'],
    issues: [
      {
        id: 'mig-0028-workspace-members-schema-incarnation-and-codecs',
        title: 'Add Central migration 0028 (workspace_members with WorkspaceRole->WorkspacePermission resolver per D123 and membership_generation, workspace_member_events, shared durable Central action approval envelope for workspace_join per D119, reattach incarnation column) and strict Rust codecs (R4, M3)',
      },
      {
        id: 'signin-three-role-grants-rollout-and-owner-witness-migration',
        title: 'Add FleetPermission::JoinAnyWorkspace, fail-closed mixed-version Sign-in activation order, and migrate Owner-only witnesses off DecideApproval (R5, R6, M4)',
      },
      {
        id: 'workspace-membership-rpc-payloads-creator-enrollment-and-left-replay',
        title: 'Implement closed WorkspaceMembershipRpc payloads/cursors (Person WS + CLI + Specta), fresh-create enrollment with committed_write_reply, archived/target/last-manager guards, and caller-bound Left lost-reply replay (R6, R7, R8, M5)',
      },
      {
        id: 'active-membership-and-incarnation-enforcement-across-all-person-paths',
        title: 'Enforce active workspace_members & membership_generation across List/LookupOrganizationWorkspace, ListOrganizationMachines allowance projection, WorkspaceCollaborationRpc, WorkspaceBotRpc, SetMachineWorkspaceAllowance, AuthorizeSessionReattachment/ReattachSession, and CreateSession grant registration (R5, R8, M6)',
      },
      {
        id: 'fleet-approvals-provenance-dual-replay-owner-decision-and-dual-host-proofs',
        title: 'Enforce machine_session provenance, retire unused unproven_call (D120), route workspace_join on the shared durable action envelope (D119), enforce WorkspacePermission checks (D123), 100-row pre-pagination, dual replay & RecordOwnerDecision NotFound equivalence + dual-host V3–V6 proofs on Tokio and Workerd (R5, R9, M7, V3–V6)',
      },
    ],
    verificationChecks: ['V3', 'V4', 'V5', 'V6'],
  },
  implementation: {
    closedIssues: [
      'mig-0028-workspace-members-schema-incarnation-and-codecs',
      'signin-three-role-grants-rollout-and-owner-witness-migration',
      'workspace-membership-rpc-payloads-creator-enrollment-and-left-replay',
      'active-membership-and-incarnation-enforcement-across-all-person-paths',
      'fleet-approvals-provenance-dual-replay-owner-decision-and-dual-host-proofs',
    ],
    candidate: '2c897f45d095338b0692df32279a8ffef01ed6d0',
    // PR #530 merged 2026-12-07T11:28:42Z (merge commit 2c897f45d095338b0692df32279a8ffef01ed6d0, head 133259393f5dbdc5f888378993209f2a416fb0f4, v0.1.183, 10/10 CI Gate GREEN).
    // Sidekick provenance: Lead antigravity-local/b3e98084 (Gemini), Implementer claude-local/7be60c3b (Claude Opus), Verifier codex-local/01a24ea3 (OpenAI gpt-6.2-sol high), Fresh Reviewer codex-local/01a24ec9 (OpenAI gpt-6.2-sol high).
    evidence: [
      '../../evidence/2026-12-07-del04/del04-lead-acceptance.md',
      '../../evidence/2026-12-07-del04/del04-verifier-report.md',
      '../../evidence/2026-12-07-del04/del04-reviewer-report.md',
      '../../evidence/2026-12-07-del04/del04-sensitivity-and-review-checks.md',
    ],
  },
  verification: {
    build: '2c897f45d095338b0692df32279a8ffef01ed6d0',
    outcomes: {
      V3: {
        kind: 'passed',
        observation: 'Verified at head 133259393 (merged 2c897f45d, PR #530, 10/10 CI Gate): Independent Sol Verifier 01a24ea3 VERIFIED, Fresh Sol Reviewer 01a24ec9 APPROVED (0 open findings), 13/13 approval guard mutations proven, plus joint live Switchboard <-> Central 44/44 B2e Chromium pass (22 Node + 22 Cloudflare workerd).',
        evidence: '../../evidence/2026-12-07-del04/del04-verifier-report.md',
      },
      V4: {
        kind: 'passed',
        observation: 'Verified at head 133259393 (merged 2c897f45d, PR #530): 100-row pre-pagination, machine_session provenance, D120 unproven_call retirement, D119 shared durable workspace_join envelope, D123 WorkspacePermission resolver, and dual replay / RecordOwnerDecision NotFound equivalence pass on Tokio and Workerd.',
        evidence: '../../evidence/2026-12-07-del04/del04-verifier-report.md',
      },
      V5: {
        kind: 'passed',
        observation: 'Verified at head 133259393 (merged 2c897f45d, PR #530): Person WS, compiled CLI (closed MembersPage JSON & workspace-scoped --after cursor), and Specta parity pass on Tokio and Workerd.',
        evidence: '../../evidence/2026-12-07-del04/del04-verifier-report.md',
      },
      V6: {
        kind: 'passed',
        observation: 'Verified at head 133259393 (merged 2c897f45d, PR #530): synthetic 0001..=0027 -> 0028 upgrade, corruption/exhaustion decoder rejection across governance/approvals/sessions, and Workerd 10/10 parity pass.',
        evidence: '../../evidence/2026-12-07-del04/del04-verifier-report.md',
      },
    },
  },
});
