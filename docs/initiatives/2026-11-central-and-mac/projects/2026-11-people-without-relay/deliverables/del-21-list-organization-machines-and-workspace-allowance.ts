import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-21',
  title: 'ListOrganizationMachines and SetMachineWorkspaceAllowance person-link RPCs and CLI',
  destination: {
    page: 'index.html',
    fragment: 'DEL-21',
  },
  scope: {
    rules: ['R5'],
    issues: [
      {
        id: 'list-organization-machines-rpc',
        title: 'Add ListOrganizationMachines person-link RPC matching @agent-collaboration/switchboard-ui/machines (pagination, stateFilter, enrollmentId, 3-arm presence, inline allowedWorkspaces)',
      },
      {
        id: 'set-machine-workspace-allowance-rpc',
        title: 'Add SetMachineWorkspaceAllowance person-link RPC with AllowMachine/WithdrawMachine permission gates, idempotent operationId replay, and audit record',
      },
      {
        id: 'cli-machine-inventory-and-allowance',
        title: 'Add codex-router central machines and central machine allow-workspace / revoke-workspace CLI commands over the direct person WebSocket',
      },
      {
        id: 'both-hosts-conformance',
        title: 'Verify ListOrganizationMachines and SetMachineWorkspaceAllowance on both Tokio and Workerd conformance suites',
      },
    ],
    verificationChecks: ['V4', 'V9'],
  },
  // 2026-12-07, M0/M1 Lead baaccc59: merged in #490 as 9e4e9e3fe (v0.1.179, on origin/main). Its diff adds the RPCs
  // (central-link-protocol person_link_rpc/machine_management.rs), the client and CLI (central_command/machines.rs),
  // and conformance fixtures (signin_fixtures/person_link/machine_management*.rs, machine_allowance_*.rs), run by
  // machine_management_case! in both hosts' person_link_edges.rs. Initiative Lead receipt:
  // ../../work-logs/2026-12-01-initiative-worklog-and-decisions.html#v-pr490.
  implementation: {
    closedIssues: [
      'list-organization-machines-rpc',
      'set-machine-workspace-allowance-rpc',
      'cli-machine-inventory-and-allowance',
      'both-hosts-conformance',
    ],
    candidate: '9e4e9e3fea8ffd3931182a568c54b5d84eaa75fd',
    evidence: ['../../work-logs/2026-12-01-initiative-worklog-and-decisions.html#v-pr490'],
  },
  verification: {
    build: '9e4e9e3fea8ffd3931182a568c54b5d84eaa75fd',
    outcomes: {
      V9: {
        kind: 'passed',
        observation: "Fourteen machine_management_case! conformance cases run on both Tokio and workerd hosts over the person link. They cover: pages, filters and inline allowances; refusal without view; allow, withdraw and re-allow once each; refusals for missing permission, missing second factor, revoked or unknown machine, and unknown or inactive workspace; replay after another change and after a rename; the allowance limit; refusal without withdraw permission; and a reply fault before commit. A conflicting operationId and the DeviceLogin ceiling are proven at the policy layer (fleet-machine-login workspace_allowance_test.rs:404 and device_login_limit_test.rs), and Central maps the conflict to Refusal::Conflict (collaboration-central-core machine_management.rs:181); neither has its own host case. They passed in PR #490's CI (run 46624021821 at head c3f42566f, 11/11) and in main CI run 47682116121 at 103dd250, product-identical to 959fac3cd. The Initiative Lead inspected the 4 production files and V9, and Sol review round 4 found 0C/0H/0M/0L. No independent Verifier run was commissioned (pre-logging merged work, owner waiver). Not observed: the live Switchboard /machines UI, and real connected/offline presence (kind 'unknown' until run-status wiring).",
        evidence: '../../work-logs/2026-12-01-initiative-worklog-and-decisions.html#v-pr490',
      },
      V4: {
        kind: 'blocked',
        reason: "DEL-21's part of V4 is its CLI machine commands reaching Central over the direct /ws/cli with a sign-in-minted person-ws-cli token. Its CLI tests run against a fixture Central (real_central_fixture_test.rs, machines_test.rs), and no run against a deployed sign-in and Central is recorded. The Initiative Lead's receipt holds typed acceptance on upstream DEL-17, which stays open (remove-machine-and-engine-repair-over-person-link).",
      },
    },
  },
});
