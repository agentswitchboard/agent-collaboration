import { defineDesign, defineNeed, defineRule, defineCheck } from './design-sdk.generated.ts';

export default defineDesign({
  // DEL-20 accepted 2026-12-06 by the M0/M1 Lead (claude-local baaccc59): pre-logging code proven directly
  // (owner ruling 2026-12-06 13:25 EST). Verifier codex-local 01a24c4b; Reviewer codex-local 01a24c73 ready.
  acceptances: [
    {
      deliverableId: 'DEL-20',
      build: '959fac3cd3fdefa19b5017887bc2b5e238193a24',
      evidence: 'index.html#DEL-20',
    },
    // DEL-19 recorded 2026-12-06 from the Web UI Lead (antigravity-local f680c58d) acceptance. Build is switchboard
    // #62 head (merged 5a42f27a). Implementer claude-local 32641deb (Opus); Verifier codex-local 01a24c0b and
    // Reviewer codex-local 01a24ca7 (gpt-6.2-sol). Lineage checks pass.
    {
      deliverableId: 'DEL-19',
      build: '38ea3e3aefd66765de3644caf8249fb528f2ffe2',
      evidence: 'index.html#DEL-19',
    },
    // M2c-1 (DEL-22), M2c-2 (DEL-23), and M2c-3 (DEL-24) recorded 2026-12-07 by Web UI Lead (antigravity-local f680c58d).
    // All three passed cross-lineage Verifier + independent Reviewer + 5/5 CI and merged on switchboard main.
    {
      deliverableId: 'DEL-22',
      build: 'fa19e62db13862c9483f0ba1a8f79b03b7e04b15',
      evidence: 'index.html#DEL-22',
    },
    {
      deliverableId: 'DEL-23',
      build: '5ae0e3d2743077de18b2ab85bea0c9590281477f',
      evidence: 'index.html#DEL-23',
    },
    {
      deliverableId: 'DEL-24',
      build: '5e517fa3495b6541b276e7c6e2517101d86d0aed',
      evidence: 'index.html#DEL-24',
    },
  ],
  pages: [
    { "id": "overview", "title": "People reach central without the relay", "href": "overview.html", "icon": "file" },
    { "id": "home", "title": "People reach central without the relay", "href": "index.html", "icon": "file" },
    { "id": "initiative", "title": "Central and the Mac: the initiative", "href": "../../index.html", "icon": "folder" },
    { "id": "decision-specta-browser-types", "title": "For you: Specta types for browser person calls", "href": "decision-specta-browser-types.html", "icon": "code" },
  ],
  mapGroups: [],
  records: [
    defineNeed({
    "id": "N2",
    "title": "The owner answers approval requests, signed in, from a client on any Mac",
    "statement": "The owner lists the approval requests waiting for him and answers them, signed in as himself, from the CLI on any Mac first. Nothing is deployed until approvals work with central."
  }),
    defineRule({
    "id": "R5",
    "title": "A signed-in person connects directly to central's person WebSocket after auth (no auth-service routing or central-to-auth pushes)",
    "statement": "After authenticating with the auth service (which mints a short person-link token), a signed-in person connects directly to central's person WebSocket with no client routing through the auth service and no central-to-auth-service calls (per owner ruling D1 of 28 November 2026); central owns every operation and connection lifetime, including organization machine inventory (ListOrganizationMachines) and workspace-allowance management (SetMachineWorkspaceAllowance) per settled initiative/D101. The earlier merged Sign-in upgrade forwarder (DEL-06, 79d4b4a79) is retained as historical/interim behavior pending direct-route cutover.",
    "governedBy": [
      "D1",
      "sign-in/D15",
      "central-foundation/D7",
      "initiative/D101"
    ],
    "serves": [
      "N2"
    ]
  }),
    defineCheck({
    "id": "V4",
    "title": "Direct person WebSocket admission, hand-written browser shapes, and zero central-to-auth push verified on both hosts",
    "statement": "A signed-in browser (right Origin, hand-written TS shapes) and the CLI connect directly to central's person WebSocket using an auth-service-minted short person-link token with zero client routing through the auth service and zero central-to-auth-service push calls, while invalid/replayed/wrong-org/non-upgrade requests are refused.",
    "journey": "The owner authenticates, obtains a short person-link token, connects directly to central's person WebSocket from browser and CLI, and lists workspaces while auth-initiated enrollment checks replace central-to-auth pushes",
    "unverified": "All three cases observed by 2026-12-06 (see DEL-19 and DEL-20 verification). Remaining limits: a cnf claim is refused only structurally, with no dedicated host test; replay and non-member refusals are shown on the Web route only, not the CLI route. Case 3 (DEL-20) was observed on 2026-12-06 at 959fac3cd: no Central-to-sign-in push on either host's revocation path, and a revoked machine's next auth-initiated token decision refuses with enrollmentNotActive (Tokio and workerd, locally and in main CI run 47682116121). Not observed: an installed-release egress capture or a deployed sign-in service. Central's private SIGN_IN_KEYS JWKS read is an authorized key pull (staging/D8, D15; D2), not a push.",
    "cases": [
      {
        "given": "a signed-in browser (matching Origin, hand-written TS wire shapes) on /ws/web or the CLI on /ws/cli, each presenting a valid single-use auth-minted person-link token for its own route (profile person-ws-web with the configured centralWebLinkAudience, or person-ws-cli with the configured centralCliLinkAudience; exp <= 60s; no cnf) directly to central's person WebSocket (D2; fleet-signin/src/person_proof/link_token.rs:39-40)",
        "expect": "central admits the direct person WebSocket without routing client frames through the auth service and serves workspace/person calls cleanly"
      },
      {
        "given": "a wrong or missing Origin, missing/expired/replayed token, wrong audience/cnf, non-member, or non-upgrade request",
        "expect": "explicit 401/403/405 refusal and no admitted person connection"
      },
      {
        "given": "machine revocation on central under DEL-20",
        "expect": "central makes zero outbound central-to-auth-service push calls and auth service reads current enrollment state on auth-initiated calls"
      }
    ],
    "checks": [
      "R5"
    ]
  }),
    defineCheck({
    "id": "V8",
    "title": "A person answers on their own websocket, on staging",
    "statement": "On staging, a person answers a waiting request on their own websocket to central and the holder gets exactly one ending.",
    "checks": [
      "approvals/R10",
      "approvals/R6"
    ],
    "journey": "A signed-in person holding approval:decide lists, reads and decides one request over the direct person WebSocket to central (post-auth per D1).",
    "unverified": "As of 2026-12-07 (see DEL-09): case 1 was observed on the a03 staging pair, where a decision from the /approvals page over /ws/web reached the Mac (DEL-19 V4). Cases 2-4 (same-operation replay, no approval:decide, the raising session deciding) pass only in the Tokio and workerd conformance suites, not on staging.",
    "cases": [
      {
        "given": "a waiting request and a signed-in person holding approval:decide, with no second factor presented, who lists, reads and decides it on the websocket",
        "expect": "central saves one ending and the Router holding the request receives that ending once"
      },
      {
        "given": "the same decide sent again with the same operation id",
        "expect": "the first result is returned and no second ending is delivered"
      },
      {
        "given": "a signed-in person without approval:decide who lists or decides",
        "expect": "the call is refused as missing permission and nothing changes"
      },
      {
        "given": "the session that raised the request trying to decide it",
        "expect": "refused (R6)"
      }
    ]
  }),
    defineCheck({
    "id": "V9",
    "title": "ListOrganizationMachines and SetMachineWorkspaceAllowance verified over direct person WebSocket on Tokio and Workerd",
    "statement": "A signed-in person over the direct person WebSocket lists enrolled/revoked machines with pagination, stateFilter, enrollmentId, 3-arm presence, and batch-loaded inline allowedWorkspaces matching @agent-collaboration/switchboard-ui/machines, and grants or withdraws per-workspace machine allowances atomically with permission, second-factor, idempotency, live admission, and audit guarantees on both Tokio and Workerd.",
    "checks": [
      "R5"
    ],
    "journey": "A signed-in person lists machines via ListOrganizationMachines (CLI and direct person WebSocket) and updates workspace allowances via SetMachineWorkspaceAllowance on Tokio and Workerd.",
    "unverified": "Live Switchboard web UI /machines & topology graph consumption awaits UI Lead DEL-UI-5 after DEL-21 merges; live connected/offline presence calculation awaits M2 run-status wiring (DEL-21 emits the agreed 3-arm union with kind: 'unknown', per 01a22e83).",
    "cases": [
      {
        "given": "an organization with active and revoked enrolled machines across multiple pages and active workspace allowances",
        "expect": "ListOrganizationMachines paginates cleanly with after/limit (1..=100), filters active/revoked/all, resolves enrollmentId and positive enrollmentGeneration, emits the 3-arm presence union (kind: 'unknown' until run-status wiring) and inline allowedWorkspaces with workspaceName in one batch query, and refuses callers lacking organization:view"
      },
      {
        "given": "a signed-in person with workspaceAdmin:allowMachine / workspaceAdmin:withdrawMachine and a fresh second factor calling SetMachineWorkspaceAllowance",
        "expect": "grant (Absent -> Active), idempotent operationId replay (preserving immutable workspaceId/state/updatedAtMillis while workspaceName is live display metadata, and recording no-op receipts distinctly so public audit feeds show only real transitions), conflicting operationId refusal (Conflict), withdrawal (Active -> Withdrawn), and re-activation (Withdrawn -> Active) commit atomically with AuditRecord::MachineAllowanceChanged and immediately govern live workspace admission; both SetMachineWorkspaceAllowance (AllowanceLimitReached) and DeviceLogin approval (NotPermitted) enforce the 512 active-allowance ceiling per machine so every valid machine fits well below the 1 MiB ListOrganizationMachines frame budget"
      },
      {
        "given": "a caller missing AllowMachine/WithdrawMachine, lacking a fresh second factor, targeting a missing/revoked machine or missing/inactive workspace, or exceeding the 512 active-allowance ceiling",
        "expect": "typed refusal (NotPermitted, SecondFactorRequired, MachineNotFound, MachineRevoked, WorkspaceNotFound, WorkspaceNotActive, AllowanceLimitReached) with zero store mutation"
      }
    ]
  }),
  ],
});
