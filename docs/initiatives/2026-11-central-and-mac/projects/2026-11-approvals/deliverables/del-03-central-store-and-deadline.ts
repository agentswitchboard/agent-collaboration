import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-03",
  "title": "Central's store, its only writer and the one-hour limit",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-03"
  },
  "scope": {
    "rules": [
      "R1",
      "R2",
      "R3",
      "R4",
      "R16",
      "R19",
      "R21"
    ],
    "issues": [
      { "id": "guard-and-write-set-map-for-every-change", "title": "Guard and write set map for every change" },
      { "id": "request-and-destination-tables", "title": "Request and destination tables" },
      { "id": "checked-statements-shared-by-both-hosts", "title": "Checked statements shared by both hosts" },
      { "id": "deadline-through-the-engine-due-table", "title": "Use the engine due table for deadlines" },
      { "id": "erasure-at-sixty-days", "title": "Erase records after sixty days" }
    ],
    "verificationChecks": [
      "V3"
    ]
  },
  "implementation": {
    "closedIssues": [
      "guard-and-write-set-map-for-every-change",
      "request-and-destination-tables",
      "checked-statements-shared-by-both-hosts",
      "deadline-through-the-engine-due-table",
      "erasure-at-sixty-days"
    ],
    "candidate": "959fac3cd3fdefa19b5017887bc2b5e238193a24",
    "evidence": [
      "evidence/2026-11-26-approvals-chain-against-code.md",
      "evidence/2026-11-27-central-approval-guard-map.md",
      "../../work-logs/2026-12-02-m2-worklog.html#item-merged-prs",
      "../../work-logs/2026-12-06-initiative-worklog.html#ver-row-m2-r1a"
    ]
  },
  "verification": {
    "build": "959fac3cd3fdefa19b5017887bc2b5e238193a24",
    "outcomes": {
      "V3": {
        "kind": "passed",
        "observation": "Verified on PR #526 (959fac3cd, after PR #493 df9862014): Sol Verifier R6 and Fresh Sol Reviewer 01a248f9 R4 APPROVED with full V3 store, deadline, and 60-day erasure proofs on both hosts.",
        "evidence": "../../work-logs/2026-12-06-initiative-worklog.html#ver-row-m2-r1a"
      }
    }
  },
  "kind": "core"
});
