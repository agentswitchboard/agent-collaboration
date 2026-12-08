import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-02",
  "title": "The Mac's half of the message contract",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-02"
  },
  "scope": {
    "rules": [
      "R1",
      "R3",
      "R4"
    ],
    "issues": [
      { "id": "inbox-expiry-column", "title": "Inbox expiry column" },
      { "id": "guarded-hand-off-to-a-session", "title": "Guarded hand off to a session" },
      { "id": "receipt-frames-with-resend", "title": "Receipt frames with resend" },
      { "id": "refuse-unknown-session", "title": "Refuse unknown session" }
    ],
    "verificationChecks": [
      "V2"
    ]
  },
  "implementation": {
    "closedIssues": [
      "inbox-expiry-column",
      "guarded-hand-off-to-a-session",
      "receipt-frames-with-resend",
      "refuse-unknown-session"
    ],
    "candidate": "1e83bc4eaf542bf0d4d789b33c99f83fb5217356"
  },
  // 2026-12-07, M0/M1 Lead baaccc59: not accepted. Only V2 case 1 has a staging observation.
  "verification": {
    "build": "6766fecb1dd175a9979401e2e862b313edbb6122",
    "outcomes": {
      "V2": {
        "kind": "blocked",
        "reason": "Case 1 observed on both hosts: v0.1.180 live two-Mac DMs, 7/7 Seen (4 on a02 Tokio, 3 on a03 Cloudflare; Verifier codex-local 01a24535), plus a03-p1 A5 Seen with matching id and hash. Open on each host: case 2 (a message to a nonexistent session on an enrolled Mac, which Central accepts, the receiving Mac refuses and the sender reads as refused with UnknownSession). a03-p1 A3a is a different case: a send to an unenrolled machine, which Central refused. Also open: case 3 (a message to an existing session that is not running, left past its expiry, which must read delivered and not seen). At v0.1.180, DMs to unloaded Delegates held at delivered until an explicit resume, which is not an expiry observation."
      }
    }
  },
  "kind": "core"
});
