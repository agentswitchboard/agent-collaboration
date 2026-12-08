import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-04",
  "title": "Approvals on the machine link",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-04"
  },
  "scope": {
    "rules": [
      "R1",
      "R7",
      "R8",
      "R12",
      "R17"
    ],
    "issues": [
      { "id": "run-registration-and-fence", "title": "Register each run and enforce its fence" },
      { "id": "raise-and-stop-with-receipts", "title": "Raise and stop with receipts" },
      { "id": "ending-offer-report-and-acknowledgement", "title": "Report and acknowledge ending offers" },
      { "id": "both-hosts-dispatch-the-family", "title": "Dispatch the link family on both hosts" }
    ],
    "verificationChecks": [
      "V4"
    ]
  },
  "implementation": {
    "closedIssues": [
      "run-registration-and-fence",
      "raise-and-stop-with-receipts",
      "ending-offer-report-and-acknowledgement",
      "both-hosts-dispatch-the-family"
    ],
    "candidate": "cd0659f220316dc1373e07f8cbeb9d8cf53343c5",
    "evidence": [
      "../../work-logs/2026-11-30-prod-cutover-and-m2-kickoff.html#receipt-approvals-del-04"
    ]
  },
  "kind": "core",
  "verification": {
    "build": "cd0659f220316dc1373e07f8cbeb9d8cf53343c5",
    "outcomes": {
      "V4": {
        "kind": "passed",
        "observation": "Independent Verifier 45b78b82 verified protocol 62/62 + Tokio 156/156 + Workerd 158/158 V4 on candidate cd0659f220316dc1373e07f8cbeb9d8cf53343c5; Lead acceptance recorded in work-trail row 01a22eab-6413-7240-8f31-c418e5d6c40b.",
        "evidence": "../../work-logs/2026-11-30-prod-cutover-and-m2-kickoff.html#receipt-approvals-del-04"
      }
    }
  },
  "verificationHistory": [
    {
      "build": "9f2969b60",
      "outcomes": {
        "V4": {
          "kind": "passed",
          "observation": "One independent Verifier's own runs on 23 November 2026 at pull request 384's head f170dd40f, which was squash-merged to main as 9f2969b60 on green checks against an unmoved main. Through the real socket on the native host (13 cases) and the Worker (11 socket cases and the ledger case): a Raise or a second RegisterRun naming a run other than the socket's own is refused and writes nothing, and Raise and Stop are refused before registration; ending a session settles exactly its waiting requests in the same transaction and a new ask is refused; token supersession, revoke and idle expiry each settle the old run with the sign-in write; a clock moved backwards cannot reopen a timed-out request, across an eviction on the Worker; at one hour plus one second a Stop sees the timeout before any alarm; one corrupt item fails alone; a token renewed mid-call does not drop the ending; DeliverEnding cannot be sent by a raw caller in a production build. One deliberate break per host failed its intended assertion and passed when restored. Migration 0012's checksums match on both hosts. Not observed by fault injection: a failure spanning the session or sign-in write and the approval settlement (they share one transaction by source; a test for it was added in the parent-side unit, pull request 393). The whole stock host suites were run by CI, not by the Verifier.",
          "evidence": "index.html#DEL-04"
        }
      }
    }
  ]
});
