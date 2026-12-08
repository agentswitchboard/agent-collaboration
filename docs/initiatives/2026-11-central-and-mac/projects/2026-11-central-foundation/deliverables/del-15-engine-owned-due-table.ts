import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-15",
  "title": "Central finds what is due from one engine-owned table",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-15"
  },
  "scope": {
    "rules": [
      "R13"
    ],
    "issues": [
      { "id": "engine-owned-due-table-with-the-raw-time", "title": "Store raw time in the engine-owned due table" },
      { "id": "every-writer-that-moves-a-due-time-calls-the-engine", "title": "Route every due-time writer through the engine" },
      { "id": "comparison-check-against-the-computed-view", "title": "Compare against the computed view" }
    ],
    "verificationChecks": [
      "V13"
    ]
  },
  "implementation": {
    "closedIssues": [
      "engine-owned-due-table-with-the-raw-time",
      "every-writer-that-moves-a-due-time-calls-the-engine",
      "comparison-check-against-the-computed-view"
    ],
    "candidate": "bec53e4da3b6fd4012e4bf450a2e6c487af61f8e"
  },
  "kind": "core",
  "verification": {
    "build": "bec53e4da3b6fd4012e4bf450a2e6c487af61f8e",
    "outcomes": {
      "V13": {
        "kind": "passed",
        "observation": "One review found five real defects (cancelling one notice did work in proportion to the whole queued mailbox; the comparison missed seven kinds of bad row; the system-expiry failure writer had no test behind it; the loss of one legacy alarm contributor went unnoticed; integration with machine login's migration), four corrected in one pass and the fifth deferred until machine login lands. The Verifier then observed ccf3680a2 on Tokio and Workerd storage from frozen archives: at the production fetch limit of 251, each due list read 251 rows at 10,000 pending where main read about 20,000, and the alarm read 11 where main read 60,016, with the same items in the same order as main; cancelling one notice read one row at 20 and at 10,000; all seven planted bad rows were named by the comparison; the expiry-failure branch and each legacy seek's loss were witnessed; the primary key is never assigned by an update and only the engine has SQL naming the table; migration 0009 applies on an empty store; whole suites 565 to 583 native and 378 to 379 Workerd. Of three writes it removed itself, two were caught and one was not (failure recording for the wake source); that gap was closed test-only at bec53e4da for all six kinds, twelve expected failures shown, and the Lead read that diff (two test files).",
        "evidence": "index.html#DEL-15"
      }
    }
  }
});
