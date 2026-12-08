import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-02",
  "title": "One transaction per write and the checked alarm",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-02"
  },
  "scope": {
    "rules": [
      "R1",
      "R3"
    ],
    "issues": [
      { "id": "host-lent-transaction", "title": "Have the host lend its transaction" },
      { "id": "due-time-view-per-job", "title": "Create a due-time view for each job" },
      { "id": "partial-indexes-over-unfinished-rows", "title": "Index unfinished rows with partial indexes" },
      { "id": "one-checked-engine-statement", "title": "Use one checked engine statement" }
    ],
    "verificationChecks": [
      "V1",
      "V3"
    ]
  },
  "implementation": {
    "closedIssues": [
      "host-lent-transaction",
      "due-time-view-per-job",
      "partial-indexes-over-unfinished-rows",
      "one-checked-engine-statement"
    ],
    "candidate": "0d5ca72145eaddecb17d39f23dd0ab38cda4d728"
  },
  "kind": "core",
  "verification": {
    "build": "0d5ca72145eaddecb17d39f23dd0ab38cda4d728",
    "outcomes": {
      "V1": {
        "kind": "passed",
        "observation": "The prepared-query check exits 0; a renamed view column fails each list's own compile-time check; pointing one list's executed text at a missing table fails the build. Observed by the Verifier and the independent reviewer on the final commit.",
        "evidence": "index.html#DEL-02"
      },
      "V3": {
        "kind": "passed",
        "observation": "On the Workers runtime the alarm statement read 318 rows with 50 unfinished among 10,000 per table (ceiling 330), 319 with a job held, 12 with everything finished, and wrote none; removing any partial index or view filter fails a permanent test. Measured by the Verifier on the final commit.",
        "evidence": "index.html#DEL-02"
      }
    }
  }
});
