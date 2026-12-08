import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-12",
  "title": "The approval core on the Mac",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-12"
  },
  "scope": {
    "rules": [
      "R44"
    ],
    "issues": [
      { "id": "the-two-state-machines-run-gate-and-one-waiting-request", "title": "The two state machines run gate and one waiting request" },
      { "id": "approval-ports-as-types-the-one-declaration-of-ask-reply-and-ended", "title": "Typed approval ports cover asks, replies, and endings" },
      { "id": "custody-service-against-a-scripted-link-and-harness", "title": "Custody service against a scripted link and harness" },
      { "id": "acp-harness-translation-hand-over-point-ended-events-and-renumbering", "title": "ACP harness translation hand over point ended events and renumbering" },
      { "id": "host-connects-custody-to-the-real-link-and-session-record", "title": "Host connects custody to the real link and session record" },
      { "id": "real-session-against-staging-then-the-parent-path", "title": "Real session against staging then the parent path" }
    ],
    "verificationChecks": [
      "V11"
    ]
  },
  "implementation": {
    "closedIssues": [
      "the-two-state-machines-run-gate-and-one-waiting-request",
      "approval-ports-as-types-the-one-declaration-of-ask-reply-and-ended",
      "custody-service-against-a-scripted-link-and-harness",
      "acp-harness-translation-hand-over-point-ended-events-and-renumbering",
      "host-connects-custody-to-the-real-link-and-session-record"
    ],
    "candidate": "9f175b6f68f11e6858dcd8c597ce120c2a4b8fd5",
    "evidence": [
      "../2026-11-staging/v0.1.180-cutover-readiness.md"
    ]
  },
  "kind": "core"
});
