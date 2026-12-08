import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-04",
  "title": "Sign-in staging, Tokio pair: the Node sign-in service on the second Mac",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-04"
  },
  "scope": {
    "rules": [
      "R9",
      "central-foundation/R16"
    ],
    "issues": [
      { "id": "supervised-node-sign-in-service", "title": "Supervise the Node sign-in service" },
      { "id": "tailscale-serve-https", "title": "Serve HTTPS through Tailscale" },
      { "id": "central-socket-same-os-user", "title": "Run the Central socket as the same OS user" },
      { "id": "pin-machine-name-rpid", "title": "Pin the machine name and RP ID" },
      { "id": "tokio-pair-person-proof", "title": "Prove the person path on a real Node host and Tokio Central pair" },
      { "id": "tokio-pair-device-approval-proof", "title": "Prove device approval against a real Tokio Central" }
    ],
    "verificationChecks": [
      "central-foundation/V15",
      "V8"
    ]
  },
  "implementation": {
    // 2026-12-07, M0/M1 Lead baaccc59: tailscale-serve-https closed by T3 (tmp/2026-12-02-staging-progress.md:9)
    // and the a02 D17 run behind Tailscale Serve that the Initiative Lead accepted 3 Dec. Candidate 6abce3b6 is
    // switchboard PR #36's head; #36 merged as d46a7bc37, an ancestor of the deployed 57897750 (gh compare: ahead 7, behind 0).
    "closedIssues": [
      "supervised-node-sign-in-service",
      "tailscale-serve-https",
      "central-socket-same-os-user",
      "pin-machine-name-rpid",
      "tokio-pair-person-proof",
      "tokio-pair-device-approval-proof"
    ],
    "candidate": "6abce3b6f8ffb168e7636a457bdbe26832559e22",
    "evidence": [
      "plans/2026-12-01-del-04-tokio-pair.html#receipt-del-04-loopback"
    ]
  },
  "verification": {
    "build": "6abce3b6f8ffb168e7636a457bdbe26832559e22",
    "outcomes": {
      "central-foundation/V15": {
        "kind": "passed",
        "observation": "On the Tokio host over loopback: a real approval through signin.sock yields a machine token that refreshes; a repeat with changed bound fields gets 409 requestConflict with Central's rows unchanged; with Central's socket gone, approval answers 503, the page state stays recovering, and the device-code poll returns authorization_pending with no token. The machine side is the HTTP device-grant driver; the real codex-router enroll over HTTPS belongs to V8.",
        "evidence": "plans/2026-12-01-del-04-tokio-pair.html#receipt-del-04-loopback"
      },
      "V8": {
        "kind": "passed",
        "observation": "DEL-04 owns V8's Tokio half (case 2 and a02's part of case 3). On a02 at deployed switchboard 57897750, which contains this candidate through PR #36's merge d46a7bc37, the Node sign-in host sat behind Tailscale Serve. The staging verification entry answered 200/401/403 (D17). An agent registered a passkey and signed in with WebAuthn in real Chrome under the tailnet name as rpID, with no owner present. Two Macs (Sunbook and Sunclaw) enrolled through device approval, and a refresh moved generation 1 to 2. A pre-enrollment negative was refused, and Central restart kept data and delivery. Accepted by the Initiative Lead on 3 Dec. Google sign-in is out of V8 per D17. a03's half is on staging/DEL-03 and DEL-06.",
        "evidence": "../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a23b17-dd62-7680-bc89-d0ad60cedd7e"
      }
    }
  },
  "kind": "core"
});
