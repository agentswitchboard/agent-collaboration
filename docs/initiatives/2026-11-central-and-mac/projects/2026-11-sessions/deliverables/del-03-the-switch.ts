import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-03",
  "title": "The switch to live-session admission",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-03"
  },
  "scope": {
    "rules": [
      "R5",
      "R6",
      "R12",
      "R16"
    ],
    "issues": [
      { "id": "admission-of-session-requests-by-secret", "title": "Admit session requests using a secret" },
      { "id": "one-live-session-check-for-send-wake-and-schedule", "title": "Check for a live session before send, wake, and schedule" },
      { "id": "remove-record-on-first-use-and-on-being-named", "title": "Remove the record on first use and when named" },
      { "id": "remove-the-old-actor-table-and-start-fresh", "title": "Migrate ~60 callers (fleet-workspace-access, fleet-mail, central_request_targets) off access_actor_identities and DROP TABLE access_actor_identities (D83/D96)" }
    ],
    "verificationChecks": [
      "V5"
    ]
  },
  "implementation": {
    "closedIssues": [
      "admission-of-session-requests-by-secret",
      "one-live-session-check-for-send-wake-and-schedule",
      "remove-record-on-first-use-and-on-being-named",
      "remove-the-old-actor-table-and-start-fresh"
    ],
    "candidate": "293bba907f87b67fe494959c1455acd8fb04ddb3",
    "evidence": [
      "../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a23f2d-61a4-7b60-9d1d-083a18e95a45",
      "../2026-11-staging/v0.1.180-cutover-readiness.md"
    ]
  },
  "verification": {
    "build": "293bba907f87b67fe494959c1455acd8fb04ddb3",
    "outcomes": {
      "V5": {
        "kind": "passed",
        "observation": "Verified on PR #523 (293bba907, after PR #513 d245648f2 mig 0025 DROP TABLE access_actor_identities): live-session secret admission, send/wake/schedule checks, and cross-Mac message journey pass.",
        "evidence": "../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a23f2d-61a4-7b60-9d1d-083a18e95a45"
      }
    }
  },
  "kind": "core"
});
