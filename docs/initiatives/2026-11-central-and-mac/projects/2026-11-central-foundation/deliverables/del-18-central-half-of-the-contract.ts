import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-18",
  "title": "Central's half of the message contract",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-18"
  },
  "scope": {
    "rules": [
      "messages/R1",
      "R17",
      "messages/R4"
    ],
    "issues": [
      { "id": "wire-types-deliver-and-receipts", "title": "Wire types deliver and receipts" },
      { "id": "six-state-machine-sole-writer", "title": "Six state machine sole writer" },
      { "id": "time-left-on-every-offer", "title": "Time left on every offer" },
      { "id": "request-log-statements-checked", "title": "Request log statements checked" }
    ],
    "verificationChecks": [
      "V16"
    ]
  },
  "implementation": {
    "closedIssues": [
      "wire-types-deliver-and-receipts",
      "six-state-machine-sole-writer",
      "time-left-on-every-offer",
      "request-log-statements-checked"
    ],
    "candidate": "c36c774de4a97ea9c09dc866b6b0aaef29210aa0"
  },
  "kind": "core",
  "verification": {
    "build": "c36c774de4a97ea9c09dc866b6b0aaef29210aa0",
    "outcomes": {
      "V16": {
        "kind": "passed",
        "observation": "Two Verifiers' own runs. At a0473442a, before main was taken in, the first observed the unit over several rounds ending holds. At 9f2522266 and 306d9f8c1 the second observed the integrated unit on Tokio and Workerd storage: the generated lifecycle against its separately written description (400 pure cases, 50 real-storage cases per host), six removals each failing exactly its named permanent test on both hosts, a store made by main upgraded and a fresh store ending with the same schema, the checked-statement metadata byte-identical, whole packages with no name filter 702 to 727 native and 354 to 368 Workerd against main, and the decoder tests for invalid stored rows restored and each failing when its rejection is removed. The accepted commit c36c774de adds only a merge of main's workspace list on top of 306d9f8c1: the Lead compared it and the mail, request-log and migration files are unchanged; the builder's whole-package totals at that head are 735 to 765 native and 357 to 371 Workerd, not independently rerun.",
        "evidence": "index.html#DEL-18"
      }
    }
  }
});
