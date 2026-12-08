import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-13",
  "title": "The Mac's connection to central",
  "destination": {
    "page": "moved-records.html",
    "fragment": "DEL-13"
  },
  "scope": {
    "rules": [
      "R45"
    ],
    "issues": [
      { "id": "the-mac-holds-its-enrollment-credential", "title": "The Mac holds its enrollment credential" },
      { "id": "link-driver-in-the-host-dial-welcome-heartbeat-reconnect-and-typed-refusal", "title": "Host the link driver for dialing, reconnects, and typed refusals" },
      { "id": "typed-calls-to-central-with-not-reached-and-answer-lost", "title": "Typed calls to Central with not reached and answer lost" },
      { "id": "typed-calls-from-central-answered-once", "title": "Typed calls from Central answered once" },
      { "id": "run-registered-after-each-welcome", "title": "Run registered after each welcome" },
      { "id": "work-waits-until-the-run-is-registered", "title": "Work waits until the run is registered" },
      { "id": "link-state-and-its-reason-shown-in-status", "title": "Link state and its reason shown in status" },
      { "id": "nothing-but-housekeeping-written-before-the-run-is-registered", "title": "Nothing but housekeeping written before the run is registered" },
      { "id": "journey-on-one-real-mac-against-staging", "title": "Journey on one real Mac against staging" }
    ],
    "verificationChecks": [
      "V13"
    ]
  },
  "implementation": {
    "closedIssues": [
      "the-mac-holds-its-enrollment-credential",
      "link-driver-in-the-host-dial-welcome-heartbeat-reconnect-and-typed-refusal",
      "typed-calls-to-central-with-not-reached-and-answer-lost",
      "typed-calls-from-central-answered-once",
      "run-registered-after-each-welcome",
      "work-waits-until-the-run-is-registered",
      "link-state-and-its-reason-shown-in-status",
      "nothing-but-housekeeping-written-before-the-run-is-registered",
      "journey-on-one-real-mac-against-staging"
    ],
    // Piece 2 (nothing-but-housekeeping-written-before-the-run-is-registered) landed in PR #444 (295dc6f10).
    // Piece 4 Shape B (typed-calls-from-central-answered-once / CallMac) merged to origin/main in PR #487 (08b523bb5).
    // Cross-Mac CreateSession over CallMac + dedicated chmod 0600 credentials.sqlite proved in PR #522 (6766fecb1, v0.1.180).
    "candidate": "6766fecb1dd175a9979401e2e862b313edbb6122",
    "evidence": [
      "../../evidence/2026-11-25-reading-and-checks/review-link-piece-1-code.md",
      "../../evidence/2026-11-25-reading-and-checks/review-link-piece-1-code-2.md",
      "plans/2026-11-25-piece-1-run-registers.md",
      "../../evidence/2026-11-25-reading-and-checks/review-link-piece-2-code.md",
      "plans/2026-11-25-piece-2-work-waits-for-registration.md",
      "../../evidence/2026-11-25-reading-and-checks/review-link-piece-3-code.md",
      "../../evidence/2026-11-25-reading-and-checks/review-link-piece-3-code-recheck.md",
      "plans/2026-11-25-piece-3-calls-reach-central.md",
      "../../work-logs/2026-11-30-prod-cutover-and-m2-kickoff.html#receipt-pr487",
      "../2026-11-staging/v0.1.180-cutover-readiness.md"
    ]
  },
  "verification": {
    "build": "6766fecb1dd175a9979401e2e862b313edbb6122",
    "outcomes": {
      "V13": {
        "kind": "passed",
        "observation": "Verified on PR #522 (6766fecb1, v0.1.180) and PR #487: real Mac enrollment in chmod 0600 credentials.sqlite, run registration, bidirectional typed calls including cross-Mac CreateSession over CallMac, and failure-mode handling pass.",
        "evidence": "../2026-11-staging/v0.1.180-cutover-readiness.md"
      }
    }
  },
  "kind": "core"
});
