import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-07",
  "title": "One interface between the controller and a harness; the controller stops using the ACP client directly",
  "destination": {
    "page": "../2026-11-mac-side/del-07-provider-interface.html",
    "fragment": "DEL-07"
  },
  "scope": {
    "rules": [
      "R14",
      "R15",
      "R19",
      "R21",
      "R24",
      "R28",
      "R31",
      "R32",
      "R35",
      "R36",
      "R42"
    ],
    "issues": [
      { "id": "piece-1-the-work-calls-cross-the-contract-with-acp-behind-them", "title": "Route work calls through the ACP contract" },
      { "id": "a-steer-with-no-running-turn-is-refused", "title": "A steer with no running turn is refused" },
      { "id": "piece-2-the-rest-of-the-contract-with-acp-behind-it-and-harness-gone", "title": "Move the remaining ACP contract out of the harness" },
      { "id": "piece-2c-the-routers-own-bookkeeping-in-shared-code-as-declared-state-machines", "title": "Declare Router bookkeeping as shared state machines" }
    ],
    "verificationChecks": [
      "V1",
      "V2",
      "V3",
      "V4",
      "V9"
    ]
  },
  "implementation": {
    "closedIssues": [
      "piece-1-the-work-calls-cross-the-contract-with-acp-behind-them",
      "a-steer-with-no-running-turn-is-refused",
      "piece-2-the-rest-of-the-contract-with-acp-behind-it-and-harness-gone"
    ],
    "candidate": "0029bdf5b6d152e495905376056bffca510e6292",
    "evidence": [
      "plans/2026-11-25-steer-needs-a-running-turn.md",
      "plans/2026-11-25-part-two-the-rest-of-the-contract.md",
      "../../evidence/2026-11-25-reading-and-checks/review-harness-part-two-code-lifecycle-2bd647f9.md",
      "../../evidence/2026-11-25-reading-and-checks/review-d48-code.md",
      "../../evidence/2026-11-25-reading-and-checks/review-d48-code-recheck.md"
    ]
  },
  "kind": "core"
});
