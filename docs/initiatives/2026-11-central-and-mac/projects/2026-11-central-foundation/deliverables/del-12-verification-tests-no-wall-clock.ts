import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-12",
  "title": "The verification tests no longer depend on a clock",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-12"
  },
  "scope": {
    "rules": [
      "R11"
    ],
    "issues": [
      { "id": "proof-receipt-children-awaited", "title": "Await proof-receipt child tasks" },
      { "id": "driver-process-table-read-awaited", "title": "Await driver process-table reads" },
      { "id": "lifecycle-and-signal-tests-await-their-events", "title": "Await lifecycle and signal test events" }
    ],
    "verificationChecks": [
      "V11"
    ]
  },
  "implementation": {
    "closedIssues": [
      "proof-receipt-children-awaited",
      "driver-process-table-read-awaited",
      "lifecycle-and-signal-tests-await-their-events"
    ],
    "candidate": "c7d5e0f633ee0bc30b459e771f62cef2a758d596"
  },
  "kind": "core",
  "verification": {
    "build": "c7d5e0f633ee0bc30b459e771f62cef2a758d596",
    "outcomes": {
      "V11": {
        "kind": "passed",
        "observation": "The builder's own runs, read by the Lead; no Verifier observed this change. Eight copies together: main 433 of 440 with seven cancelled, the change 440 of 440; the proof-receipt cases 16 of 48 on main and 48 of 48 on the change; a controlled replay 0 of 24 on main and 24 of 24 on the change. Four wrong-behaviour controls each failed their intended assertion, and two preparation-hang controls reported the process-table command as hung. The package's 1,455 tests and the 37 Workerd tests pass on the final head.",
        "evidence": "index.html#DEL-12"
      }
    }
  }
});
