import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-14",
  "title": "The re-check of one direct message's due mark reads that one message",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-14"
  },
  "scope": {
    "rules": [
      "R12"
    ],
    "issues": [
      { "id": "mark-recheck-seeks-the-message-by-id", "title": "Find the message by ID during recheck" },
      { "id": "parity-with-the-due-view-kept-by-tests", "title": "Test parity with the due view" }
    ],
    "verificationChecks": [
      "V12"
    ]
  },
  "implementation": {
    "closedIssues": [
      "mark-recheck-seeks-the-message-by-id",
      "parity-with-the-due-view-kept-by-tests"
    ],
    "candidate": "aa3bfb717afbe8b44889cad1c297c4602a756f26"
  },
  "kind": "core",
  "verification": {
    "build": "aa3bfb717afbe8b44889cad1c297c4602a756f26",
    "outcomes": {
      "V12": {
        "kind": "passed",
        "observation": "The Verifier's own runs at aa3bfb717 on Tokio and Workerd storage. Rows read by the statement: 20 and 10,000 on main at 20 and 10,000 marks, 1 and 1 on the change, by SQLite's scan status and the Workers runtime's cursor meter. A 29-case matrix of stored values on each engine gave the same answer from the old view query and the new statement, with no disagreement. With the old statement restored the growth tests fail on both hosts; with the milliseconds dropped a parity test fails on both. The compile-time check and the shipped statement are one declaration. Mail suites 124 to 126 on Tokio and 117 to 119 on Workerd.",
        "evidence": "index.html#DEL-14"
      }
    }
  }
});
