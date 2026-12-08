import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-02",
  "title": "Central on the second Mac, ready for sign-in",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-02"
  },
  "scope": {
    "rules": [
      "R5"
    ],
    "issues": [
      { "id": "record-what-must-not-be-touched", "title": "Record what must not be touched" },
      { "id": "check-the-service-definition-before-start", "title": "Check the service definition before starting" },
      { "id": "measure-websocket-through-private-https", "title": "Measure WebSocket access over private HTTPS" },
      { "id": "build-and-start-by-service-name", "title": "Build and start by service name" }
    ],
    "verificationChecks": [
      "V5"
    ]
  },
  // 2026-12-07, M0/M1 Lead baaccc59, from the Staging Lead's operations log (tmp/2026-12-02-staging-progress.md
  // lines 7-10, T1-T4 done 2 Dec), the a02-p1 Verifier report (tmp/2026-12-02-two-mac-proof-a02p1-report.md) and
  // the v0.1.180 run (v0.1.180-cutover-readiness.md, Verifier codex-local 01a24535). a02 Central was first built
  // from main at 5cfddffec; it was cut over to the v0.1.180 release at 6766fecb1. Both are on origin/main.
  "implementation": {
    "closedIssues": [
      "record-what-must-not-be-touched",
      "check-the-service-definition-before-start",
      "measure-websocket-through-private-https",
      "build-and-start-by-service-name"
    ],
    "candidate": "5cfddffecea228d150280c443066a770c180cdc7",
    "evidence": [
      "v0.1.180-cutover-readiness.md"
    ]
  },
  "verification": {
    "build": "6766fecb1dd175a9979401e2e862b313edbb6122",
    "outcomes": {
      "V5": {
        "kind": "passed",
        "observation": "Case 1 (T2, 2 Dec): clean pre-state, free ports, a short socket path and absent service labels were verified before the isolated staging folders were created. Case 2: after T4 the listener and private socket were the staging ones; at v0.1.180 the a02 service was restarted by name (PID 48379 to 41299 to 47758), with TLS smoke 200/200/404. Case 3: T1 recorded the production Router's PIDs, listeners and jobs, and every later run (a02-p1 J0, B1, v0.1.180) found the production PIDs and start times unchanged. Case 4: T3 carried a WebSocket upgrade, echo and a 30-second hold over Tailscale Serve HTTPS from the first Mac. An unauthenticated WebSocket upgrade was refused with 403, and the IL-accepted staging/DEL-03 run carried two-Mac enrollment and delivery over it. Observed by the Staging Lead's operator and Verifiers; v0.1.180 Verifier codex-local 01a24535.",
        "evidence": "v0.1.180-cutover-readiness.md"
      }
    }
  },
  "kind": "core"
});
