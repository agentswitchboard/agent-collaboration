import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-09",
  "title": "A person answers on their own websocket",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-09"
  },
  "scope": {
    "rules": [
      "approvals/R10"
    ],
    "issues": [
      { "id": "person-approval-calls-on-the-websocket", "title": "Handle person approval calls on the WebSocket" },
      { "id": "signed-approval-route-and-its-generated-types-deleted", "title": "Delete the signed approval route and generated types" },
      { "id": "proven-on-staging", "title": "Verify the journey on staging" }
    ],
    "verificationChecks": [
      "V8"
    ]
  },
  "implementation": {
    "closedIssues": [
      "person-approval-calls-on-the-websocket",
      "signed-approval-route-and-its-generated-types-deleted"
    ],
    "candidate": "3c8dd21f1620c25b78f4c8f4de67593f070e6c83"
  },
  // 2026-12-07, M0/M1 Lead baaccc59: proven-on-staging stays open with V8.
  "verification": {
    "build": "959fac3cd3fdefa19b5017887bc2b5e238193a24",
    "outcomes": {
      "V8": {
        "kind": "blocked",
        "reason": "Case 1 on staging: on a03 a signed-in person decided a waiting request from the /approvals page in real Chromium over Central's direct /ws/web, and the Mac received the ending (recorded on DEL-19 V4, at switchboard 359fc360, tree-identical to 38ea3e3). Open on staging: case 2 (replay with the same operation id returns the first result and no second ending), case 3 (no approval:decide is refused, nothing changes) and case 4 (the raising session's own decide is refused, R6). These pass only in the Tokio and workerd conformance suites on local hosts and in CI."
      }
    }
  },
  "kind": "core"
});
