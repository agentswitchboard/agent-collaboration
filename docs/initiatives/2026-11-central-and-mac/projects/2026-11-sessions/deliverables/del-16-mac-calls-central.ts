import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-16",
  "title": "A · One register call, both sides: central registers a session, and the Mac registers and ends it on its existing link",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-16"
  },
  "scope": {
    "rules": [
      "R2",
      "R3",
      "R15",
      "R46",
      "R47",
      "R48",
      "R49",
      "R50"
    ],
    "issues": [
      { "id": "central-register-call-in-one-transaction-keyed-by-address", "title": "Implement Central single-call register, end (no-op on unseen address per D103 Option B), and ended-since transaction keyed by session address (no operation id or attempt, D57, F9 single-tx Unconfirmed -> Confirmed)" },
      { "id": "no-legacy-create-or-bind-path-on-the-link", "title": "Retire legacy Create/Bind link calls and tests (including session_calls.rs Create/Bind) under D57" },
      { "id": "register-and-end-sent-on-the-existing-link", "title": "Send Mac register, end, and ended-since over the existing link (link-calls/DEL-04)" },
      { "id": "migration-0016-unified-actor-identities-and-machine-sessions", "title": "Add forward migrations (0017 before wakes 0018 per wakes/D1, plus 0025 and 0027 per initiative/D111) keying actor_machine_sessions by stable central_session_id (UUIDv7) with mutable current host attachment columns (current_machine_id, current_enrollment_id, current_agent_session_id, attachment_generation) and Owner-authorized AuthorizeSessionReattachmentRpc + ReattachSessionRpc (rotating secret_hash and fencing prior hosts without killing portable identity), all core launch columns strictly NOT NULL (D103 Option B), one-way secret_hash + SecretBindingState::Unconfirmed|Confirmed enum (D95), keeping access_actor_identities until DEL-03 (D96), creating workspace_collaborations early (D97), and zero tombstone table (D98 Option A, D103 Option B)" },
      { "id": "local-secret-sealer-trait-and-crash-recovery", "title": "Implement R50 + initiative/D110 dedicated chmod 0600 credentials.sqlite (owning machine_identity + universal session_credentials for Claude, Cursor, Antigravity ACP, and Codex; zero secrets in provider-operations.sqlite or machine_local.sqlite) backed by async DataKeyCustody injection (Keychain/VM KMS), crate-private sealed_envelope, v1 byte-identical EnrollmentRowSealer, typed SessionSecretSealer (MustExist/fail-closed), and D95 CrashRecovery rotation of Unconfirmed secrets" },
      { "id": "explicit-workspace-id-default-helper-and-withdrawal-refusals", "title": "Require explicit workspace_id on register with typed actionable refusals, honor D79 (no default_workspace_id in Central or Welcome per D98 Option A), and enforce live Workspace W allowance checks + AllowanceEvent::WorkspaceWithdrawn (D85, D98)" },
      { "id": "delegate-workspace-inheritance-and-bilateral-override", "title": "Enforce delegate workspace inheritance and bilateral W <-> W2 override checks on actor_delegates (D86)" }
    ],
    "verificationChecks": [
      "V1",
      "V3",
      "V14",
      "V16"
    ]
  },
  "implementation": {
    "closedIssues": [
      "central-register-call-in-one-transaction-keyed-by-address",
      "no-legacy-create-or-bind-path-on-the-link",
      "register-and-end-sent-on-the-existing-link",
      "migration-0016-unified-actor-identities-and-machine-sessions",
      "local-secret-sealer-trait-and-crash-recovery",
      "explicit-workspace-id-default-helper-and-withdrawal-refusals",
      "delegate-workspace-inheritance-and-bilateral-override"
    ],
    "candidate": "293bba907f87b67fe494959c1455acd8fb04ddb3",
    "evidence": [
      "../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a23ce3-47a2-7492-a520-19e52b6e7d1a",
      "../2026-11-staging/v0.1.180-cutover-readiness.md"
    ]
  },
  "verification": {
    "build": "293bba907f87b67fe494959c1455acd8fb04ddb3",
    "outcomes": {
      "V1": {
        "kind": "passed",
        "observation": "Verified on PR #523 (293bba907, v0.1.181) across Tokio and Cloudflare hosts: single-call D57 register/end/ended-since, CrashRecovery rotation, and workspace allowance/delegate checks pass. Note: Mac ReattachSession claim caller remains a tracked follow-up.",
        "evidence": "../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a23ce3-47a2-7492-a520-19e52b6e7d1a"
      },
      "V3": {
        "kind": "passed",
        "observation": "Verified on PR #523 (293bba907) over the live machine link with no legacy Create/Bind retries.",
        "evidence": "../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a23ce3-47a2-7492-a520-19e52b6e7d1a"
      },
      "V14": {
        "kind": "passed",
        "observation": "Verified on PR #523 (293bba907) and v0.1.180 cutover readiness: dedicated chmod 0600 credentials.sqlite, fail-closed start without Central, and Hop 1 per-session MCP bearer pickup.",
        "evidence": "../2026-11-staging/v0.1.180-cutover-readiness.md"
      },
      "V16": {
        "kind": "passed",
        "observation": "Verified on PR #523 (293bba907): explicit workspace_id refusal, live Workspace W allowance enforcement, and delegate workspace inheritance.",
        "evidence": "../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a23ce3-47a2-7492-a520-19e52b6e7d1a"
      }
    }
  },
  "kind": "core"
});
