import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-01",
  "title": "Central on the Cloudflare pair, ready for sign-in",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-01"
  },
  "scope": {
    "rules": [
      "R2",
      "R4",
      "R6",
      "R7",
      "R8"
    ],
    "issues": [
      { "id": "open-the-attempt-and-agree-settings", "title": "Open the attempt and agree on settings" },
      { "id": "account-identity-and-the-two-lists", "title": "Check account identity and both lists" },
      { "id": "declarations-and-build-from-the-named-commit", "title": "Build declarations from the named commit" },
      { "id": "create-public-worker-with-trust-and-read-back", "title": "Create the public Worker and read back its trust settings" },
      { "id": "create-private-worker-and-read-back", "title": "Create the private Worker and read it back" },
      { "id": "take-down-of-a-rehearsal", "title": "Tear down the rehearsal" }
    ],
    "verificationChecks": [
      "V1",
      "V3",
      "V6",
      "V7"
    ]
  },
  "implementation": {
    "closedIssues": [
      "open-the-attempt-and-agree-settings",
      "account-identity-and-the-two-lists",
      "declarations-and-build-from-the-named-commit",
      "create-public-worker-with-trust-and-read-back",
      "create-private-worker-and-read-back"
    ],
    "candidate": "0fcdd3abbc6e9c8d26395248699af5141e072928"
  },
  // 2026-12-07, M0/M1 Lead baaccc59: outcomes read from the a03-p1 receipt (index.html#receipt-a03-p1,
  // tmp/2026-12-02-two-mac-proof-a03p1-report.md) and the v0.1.180 run (v0.1.180-cutover-readiness.md, Verifier
  // codex-local 01a24535). The v0.1.180 teardown (section 5) removed that run's ephemeral LaunchAgents; it is not
  // a rehearsal take-down, so take-down-of-a-rehearsal and V7 stay open.
  "verification": {
    "build": "6766fecb1dd175a9979401e2e862b313edbb6122",
    "outcomes": {
      "V1": {
        "kind": "blocked",
        "reason": "Recorded on a03: the account matched (accountCount 1); the guard refused an existing name and a never-touch name before any change; the before/after listings differ only by the attempt's own items; and sibling Workers, D1 databases and DO namespaces were unchanged at v0.1.180. Open: case 4, a listing that comes back incomplete stopping the procedure. No receipt records it."
      },
      "V3": {
        "kind": "blocked",
        "reason": "Recorded on a03: the private link Worker has no address (workers_dev false), Central refuses a token-less WebSocket, and Macs reach Central through sign-in's address (a03-p1 A3 to A6). The storage Worker answers on workers.dev, as D15 allows. Open: case 3, the second Mac's Central refusing a private path on its link port. No receipt records it."
      },
      "V6": {
        "kind": "blocked",
        "reason": "Recorded: the served Worker versions equal the uploads at 100% (a03-p1; v0.1.180 versions 23840108 and f7f903ef); the Central bundles match the build with conformance controls absent (32/32); and the a02 release binary has zero test-support matches. Open: case 4. index.html#DEL-01 records the real sign-in address still in the Sign-in Lead's two handover files, and no record-wide leak check is kept."
      },
      "V7": {
        "kind": "blocked",
        "reason": "No rehearsal was taken down. The 29-30 November rehearsal's take-down is not covered (index.html#receipt-a03-p1), and evidence/2026-11-24-stood-up-against-design.md records V7.1-V7.3 as NOT DONE."
      }
    }
  },
  "kind": "core"
});
