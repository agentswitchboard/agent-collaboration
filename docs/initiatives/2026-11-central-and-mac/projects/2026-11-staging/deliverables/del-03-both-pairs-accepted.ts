import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-03",
  "title": "Both pairs accepted together, through the real sign-in",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-03"
  },
  "scope": {
    "rules": [
      "R1",
      "R3",
      "R9"
    ],
    "issues": [
      { "id": "cloudflare-pair-accepted", "title": "Accept the Cloudflare pair" },
      { "id": "second-mac-pair-accepted", "title": "Accept the second Mac pair" }
    ],
    "verificationChecks": [
      "V2",
      "V4",
      "V8"
    ]
  },
  // 2026-12-07, M0/M1 Lead baaccc59: the Initiative Lead accepted both pairs on 3 Dec at switchboard 57897750
  // (PR #45 merge): ../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a23b17-dd62-7680-bc89-d0ad60cedd7e
  // and ../../work-logs/2026-12-04-initiative-worklog.html#ver-staging-del03. V4 and V8 still have unobserved cases,
  // so no typed acceptance is recorded.
  "implementation": {
    "closedIssues": [
      "cloudflare-pair-accepted",
      "second-mac-pair-accepted"
    ],
    "candidate": "578977504dc12c84deff5982542509facf4e8ff9",
    "evidence": [
      "../../work-logs/2026-12-04-initiative-worklog.html#ver-staging-del03"
    ]
  },
  "verification": {
    "build": "578977504dc12c84deff5982542509facf4e8ff9",
    "outcomes": {
      "V2": {
        "kind": "passed",
        "observation": "On a03-p1, the new storage Worker, private link Worker and sign-in database were read back after creation, and the listings differ only by the attempt's own items. One organization was created through the staging verification entry and reached ready (Central provisioned). Two Macs were admitted on the link, and a board post written on one Mac was read back on the other with matching id and body hash (A2 to A6, all supported; Verifier report tmp/2026-12-02-two-mac-proof-a03p1-report.md). Fresh 0001-0027 stores passed on a03 again at v0.1.180. Not directly queried: the a03 DO internal migration ledger.",
        "evidence": "index.html#receipt-a03-p1"
      },
      "V4": {
        "kind": "blocked",
        "reason": "Case 2 recorded on both pairs: machines approved and admitted with their tokens (a02 B2-B7; a03-p1 A3/A4). Case 3 is evidenced by the D11 owner match and owner-session calls. Open: case 1 (a03 U4 read back sign-in's configuration, but no receipt compares Central's running trust settings with the record) and case 4 (machine audience, owner audience and public origin each wrong by one character on a throwaway target). evidence/2026-11-24-stood-up-against-design.md records V4.4 as NOT DONE, and no later receipt shows it."
      },
      "V8": {
        "kind": "blocked",
        "reason": "a02 (D17): an agent signed in through the staging verification entry under the tailnet name as rpID, with passkey registration and WebAuthn login in real Chrome, and approved two-Mac enrollment with refresh generation 1 to 2. a03 (D16): agent-only sign-in through the entry and two Macs enrolled. Open: V8 case 3 on a03. No receipt records a first machine-token refresh on the Cloudflare pair."
      }
    }
  },
  "kind": "core"
});
