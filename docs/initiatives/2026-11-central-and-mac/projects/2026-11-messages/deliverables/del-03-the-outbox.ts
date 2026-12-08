import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-03",
  "title": "K2 · Sending: the outbox on the minute mark",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-03"
  },
  "scope": {
    "rules": [
      "R5",
      "R6",
      "R7",
      "R8",
      "R9",
      "R10",
      "R11",
      "R12",
      "R13",
      "R14"
    ],
    "issues": [
      { "id": "outbox-accepts-at-once-with-a-receipt", "title": "Outbox accepts at once with a receipt" },
      { "id": "flush-on-the-minute-mark", "title": "Flush on the minute mark" },
      { "id": "everything-else-goes-at-once", "title": "Everything else goes at once" },
      { "id": "fifteen-minute-endings", "title": "Fifteen minute endings" },
      { "id": "status-of-own-writes", "title": "Status of own writes" },
      { "id": "own-unsent-writes-in-reads", "title": "Own unsent writes in reads" },
      { "id": "one-outcome-entry-a-minute", "title": "One outcome entry a minute" },
      { "id": "same-mac-through-central", "title": "Same Mac through Central" }
    ],
    "verificationChecks": [
      "V3"
    ]
  },
  "implementation": {
    // 2026-12-07, M0/M1 Lead baaccc59: closed only where the Lead opened the code on main.
    //  - outbox receipt: CentralSubmission::InOutbox, switchboard-message-system/src/central_tool_port.rs:137-151
    //  - immediate route: custody_link.rs:211-241
    //  - minute marks: custody_link.rs:562-583 with flush_marks
    //  - own-write status: central_tool_port.rs:51-76
    //  - own unsent writes in reads: link_tool_own_posts.rs, added in #480
    // Candidate moved from 5835d9a86 (#425, enrollment-store worker) to 28d8344ea (#480), where the last
    // closed issue's code landed. one-outcome-entry-a-minute (R13) stays open until its test is mapped.
    "closedIssues": [
      "fifteen-minute-endings",
      "same-mac-through-central",
      "outbox-accepts-at-once-with-a-receipt",
      "flush-on-the-minute-mark",
      "everything-else-goes-at-once",
      "status-of-own-writes",
      "own-unsent-writes-in-reads"
    ],
    "candidate": "28d8344ea77d61638a60dd89974d55b47d39f7ec"
  },
  "verification": {
    "build": "959fac3cd3fdefa19b5017887bc2b5e238193a24",
    "outcomes": {
      "V3": {
        "kind": "blocked",
        "reason": "No V3 observation yet. Each V3 case still needs a named test, including the hour-long R6 minute-mark property and R13's ten sends making one outcome entry. R10 (Central cancels at 15 minutes) has not been checked on the Central side."
      }
    }
  },
  "kind": "core"
});
