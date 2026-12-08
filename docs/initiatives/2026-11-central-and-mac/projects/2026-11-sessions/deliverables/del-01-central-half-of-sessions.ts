import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-01",
  "title": "Central's half of sessions",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-01"
  },
  "scope": {
    "rules": [
      "R4",
      "R7",
      "R8",
      "R10",
      "R13",
      "R14"
    ],
    "issues": [
      { "id": "actor-tables-and-indexes-beside-the-old-table", "title": "Add actor tables and indexes beside the old table" },
      { "id": "session-state-machine-sole-writer", "title": "Make the session state machine the sole writer" },
      { "id": "state-as-read-function", "title": "Expose state as a read function" },
      { "id": "repository-of-checked-statements", "title": "Create a repository of checked statements" }
    ],
    "verificationChecks": [
      "V15",
      "V2"
    ]
  },
  "implementation": {
    "closedIssues": [
      "actor-tables-and-indexes-beside-the-old-table",
      "session-state-machine-sole-writer",
      "state-as-read-function",
      "repository-of-checked-statements"
    ],
    "candidate": "cd0659f220316dc1373e07f8cbeb9d8cf53343c5",
    "evidence": [
      "../../work-logs/2026-11-30-prod-cutover-and-m2-kickoff.html#receipt-sessions-del-01"
    ]
  },
  "kind": "core",
  "verification": {
    "build": "cd0659f220316dc1373e07f8cbeb9d8cf53343c5",
    "outcomes": {
      "V15": {
        "kind": "passed",
        "observation": "Verified and accepted on candidate cd0659f220316dc1373e07f8cbeb9d8cf53343c5 on 30 November 2026: Central actor tables and indexes, sole-writer session state machine, read function, and checked-statement repository hold.",
        "evidence": "../../work-logs/2026-11-30-prod-cutover-and-m2-kickoff.html#receipt-sessions-del-01"
      },
      "V2": {
        "kind": "passed",
        "observation": "Verified and accepted on candidate cd0659f220316dc1373e07f8cbeb9d8cf53343c5 on 30 November 2026 (see 2026-11-30 work log).",
        "evidence": "../../work-logs/2026-11-30-prod-cutover-and-m2-kickoff.html#receipt-sessions-del-01"
      }
    }
  }
});
